"""Production Solid build -> Chromium -> Tauri mock runtime -> real commands + SQLite."""
import json
import os
import re
import subprocess
import tempfile
import threading
import time
from contextlib import contextmanager
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

ROOT = Path(__file__).resolve().parents[1]
BRIDGE = ROOT / "src-tauri/target/debug/examples/ui_bridge"

# Only replace the native transport. Rust supplies the responses and event envelopes.
INIT = """
window.pendingIpc = 0;
const callbacks = new Map(), listeners = new Map();
window.__TAURI_INTERNALS__ = {
  transformCallback(handler) {
    const id = callbacks.size + 1;
    callbacks.set(id, handler);
    return id;
  },
  async invoke(cmd, args = {}) {
    if (cmd === "plugin:event|listen") {
      listeners.set(args.event, callbacks.get(args.handler));
      return args.handler;
    }
    window.pendingIpc++;
    const result = await window.testInvoke({cmd, args}).finally(() => window.pendingIpc--);
    for (const payload of result.events) listeners.get("kerb://harness-event")?.({payload});
    if ("error" in result) throw new Error(result.error);
    return result.data;
  }
};
"""


@contextmanager
def application(browser, url, mode, tmp):
    env = dict(os.environ, KERB_DISABLE_LLM_PLANNER="1",
               KERB_WORKTREE_ROOT=str(tmp / "worktrees"),
               KERB_BLOBS_DIR=str(tmp / "blobs"),
               HOME=str(tmp))
    for cli in ("OPENCODE", "CLAUDE", "CODEX"):
        env[f"KERB_{cli}_BIN"] = str(tmp / "missing-cli")
    backend = subprocess.Popen([str(BRIDGE), mode], stdin=subprocess.PIPE,
                               stdout=subprocess.PIPE, text=True, env=env, cwd=tmp)
    page = browser.new_page(viewport={"width": 1440, "height": 900})
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def invoke(request):
        backend.stdin.write(json.dumps(request) + "\n")
        backend.stdin.flush()
        line = backend.stdout.readline()
        if not line:
            raise RuntimeError("Rust bridge stopped")
        return json.loads(line)

    try:
        page.expose_function("testInvoke", invoke)
        page.add_init_script(INIT)
        page.goto(url, wait_until="networkidle")
        if mode == "demo":
            expect(page.locator(".brand")).to_contain_text("演示")
        else:
            expect(page.locator(".brand")).to_have_text("Kerb")
        yield page, invoke
        page.wait_for_function("window.pendingIpc === 0")
        assert not errors, errors
    except Exception:
        print("Browser errors", errors)
        print(page.locator("body").inner_text()[:1600])
        raise
    finally:
        page.close()
        backend.stdin.close()
        backend.wait(timeout=5)
        assert backend.returncode == 0


class StaticHandler(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def main():
    handler = partial(StaticHandler, directory=str(ROOT / "dist"))
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server, sync_playwright() as pw:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{server.server_port}"
        browser = pw.chromium.launch(executable_path=os.getenv("KERB_TEST_CHROMIUM"), headless=True)
        try:
            with tempfile.TemporaryDirectory() as directory:
                run_flows(browser, url, Path(directory))
        finally:
            browser.close()
            server.shutdown()


def run_flows(browser, url, tmp):
    with application(browser, url, "demo", tmp) as (page, invoke):
        expect(page.get_by_text("+ 仓库", exact=True)).to_have_count(0)
        # Running tasks stay visibly alive at low contrast: 2 blocked + 1 done + 1 running = 4
        expect(page.locator(".task-item-compact")).to_have_count(4)

        # Home opens on Agent Ask Deck when >=2 blockers exist
        expect(page.locator(".ask-deck")).to_be_visible()
        expect(page.locator(".ask-card-peek").first).to_be_visible()
        page.locator(".ask-card-peek").first.click()

        page.keyboard.press("Control+k")
        expect(page.locator(".palette")).to_contain_text("模拟一条")
        expect(page.locator(".palette")).not_to_contain_text("管理本地")
        page.keyboard.press("Escape")

        # Resolve quota decision on webhook thread
        page.locator(".task-item-compact", has_text="webhook").click()
        expect(page.locator(".card.decision .card-banner")).to_contain_text("配额超限")
        page.get_by_role("button", name=re.compile("批准")).click()
        expect(page.locator(".canvas-title")).to_contain_text("运行中")
        page.get_by_role("button", name="模拟完成").click()
        expect(page.locator(".canvas-title")).to_contain_text("待验收")

        # Inline File Diff Chips -> slide-out DiffDrawer -> one-click merge
        page.locator(".task-item-compact", has_text="拆分日志").click()
        page.locator(".file-chip", has_text="src/logging/error_format.ts").click()
        expect(page.locator(".drawer")).to_be_visible()
        expect(page.locator(".drawer")).not_to_contain_text("刷新实时改动")
        expect(page.locator(".drawer")).to_contain_text("formatCompactError")
        page.keyboard.press("Escape")
        expect(page.locator(".drawer")).to_have_count(0)
        page.get_by_role("button", name=re.compile("模拟合并")).click()
        expect(page.locator(".task-item-compact", has_text="拆分日志")).to_have_count(0)

        # New conversation -> in-place morphing Task Plan card
        page.get_by_role("button", name=re.compile("新会话")).click()
        page.locator(".ai-composer-chip", has_text="先拆解").click()
        composer = page.locator("#agentComposer")
        composer.fill("修复登录竞态，顺便补齐限流单元测试")
        composer.press("Enter")
        expect(page.locator(".plan-card")).to_be_visible()
        page.get_by_role("button", name=re.compile("开始执行 2 个任务")).click()
        expect(page.locator(".plan-card.running")).to_be_visible()

        boot = invoke({"cmd": "get_bootstrap_state", "args": {}})["data"]
        assert len(boot["tasks"]) == 6
        assert all(task["worktree_path"].startswith("demo://") for task in boot["tasks"])
        for cmd, args in (
            ("add_project", {"repoPath": str(tmp)}),
            ("scan_orphan_worktrees", {}),
            ("update_global_settings", {"settings": boot["global_settings"]}),
            ("open_task_workspace", {"taskId": boot["tasks"][0]["id"], "target": "finder"}),
        ):
            assert "Demo" in invoke({"cmd": cmd, "args": args})["error"]
        assert not (tmp / "worktrees").exists()
        print("Demo: Ask Deck, transcript chips, drawer diff, merge, morphing plan and IPC restrictions passed")

    with application(browser, url, "live", tmp) as (page, invoke):
        expect(page.locator(".task-item-compact")).to_have_count(0)
        expect(page.get_by_text("欢迎使用 Kerb")).to_be_visible()
        expect(page.get_by_text("模拟告警")).to_have_count(0)
        composer = page.locator("#agentComposer")
        expect(composer).to_be_disabled()

        page.keyboard.press("Control+k")
        expect(page.locator(".palette")).to_contain_text("管理本地")
        expect(page.locator(".palette")).not_to_contain_text("模拟一条")
        page.keyboard.press("Escape")

        repo = tmp / "test repo"
        subprocess.run(["git", "init", "-q", "-b", "main", repo], check=True)
        subprocess.run(["git", "-C", repo, "-c", "user.name=Test", "-c",
                        "user.email=test@example.org", "commit", "--allow-empty",
                        "-qm", "init"], check=True)
        page.get_by_role("button", name="+ 添加本地 Git 仓库").click()
        path = page.get_by_placeholder(re.compile("输入本地 Git"))
        path.fill(str(repo))
        path.press("Enter")
        expect(page.locator(".modal")).to_contain_text("未就绪")
        page.keyboard.press("Escape")

        expect(composer).to_be_enabled()
        composer.fill("修复登录竞态")
        composer.press("Enter")
        expect(page.locator(".composer-inline-error")).to_contain_text("CLI")
        expect(composer).to_have_value("修复登录竞态")
        expect(page.locator(".task-item-compact")).to_have_count(0)
        assert "Live" in invoke({"cmd": "simulate_event", "args": {"kind": "error"}})["error"]
        assert not (tmp / "worktrees").exists()
        print("Live: clean start, add Git repo, inline CLI error and simulation rejection passed")

        # Deterministic ACP worker: first turn fails missing sessionId, retry writes change.txt
        worker = tmp / "missing-cli"
        worker.write_text("""#!/usr/bin/env node
const fs = require("node:fs");
require("node:readline").createInterface({input: process.stdin}).on("line", line => {
  const {id, method} = JSON.parse(line);
  let result = {};
  if (method === "initialize") result = {protocolVersion: 1};
  if (method === "session/new" && fs.existsSync(process.env.HOME + "/ready"))
    result = {sessionId: "ui-e2e"};
  if (method === "session/prompt") {
    fs.writeFileSync("change.txt", "verified");
    result = {stopReason: "end_turn"};
  }
  console.log(JSON.stringify({id, jsonrpc: "2.0", result}));
});
""")
        worker.chmod(0o700)
        composer.press("Enter")

        def wait_state_badge(text):
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                page.evaluate("window.__TAURI_INTERNALS__.invoke('get_bootstrap_state')")
                if page.locator(".canvas-title .pill", has_text=text).count():
                    return
                time.sleep(0.05)
            raise AssertionError(f"Expected active task state badge '{text}'")

        wait_state_badge("执行失败")
        expect(page.locator(".card.decision .card-summary").first).to_contain_text("sessionId")
        (tmp / "ready").touch()
        page.get_by_role("button", name="重试").click()
        wait_state_badge("待验收")
        assert not (repo / "change.txt").exists()
        page.locator(".file-chip", has_text="change.txt").click()
        expect(page.locator(".drawer")).to_contain_text("verified")
        page.keyboard.press("Escape")
        page.get_by_role("button", name=re.compile("合并回 main")).click()
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and not (repo / "change.txt").exists():
            time.sleep(0.05)
        assert (repo / "change.txt").read_text() == "verified"
        assert not list((tmp / "worktrees").glob("*/*"))
        print("Live: ACP failure, retry, file chip drawer and one-click merge passed")

        # Merge conflict recovery
        worker.write_text("""#!/usr/bin/env node
const fs = require("node:fs");
require("node:readline").createInterface({input: process.stdin}).on("line", line => {
  const {id, method} = JSON.parse(line);
  let result = {};
  if (method === "initialize") result = {protocolVersion: 1};
  if (method === "session/new") result = {sessionId: "ui-e2e-conflict"};
  if (method === "session/prompt") {
    fs.writeFileSync("change.txt", "branch-v2");
    result = {stopReason: "end_turn"};
  }
  console.log(JSON.stringify({id, jsonrpc: "2.0", result}));
});
""")
        worker.chmod(0o700)
        page.get_by_role("button", name=re.compile("新会话")).click()
        composer.fill("制造合并冲突")
        composer.press("Enter")
        wait_state_badge("待验收")

        (repo / "change.txt").write_text("main-v2")
        subprocess.run(["git", "-C", repo, "add", "change.txt"], check=True)
        subprocess.run(["git", "-C", repo, "-c", "user.name=Test", "-c",
                        "user.email=test@example.org", "commit", "-qm", "main-v2"], check=True)

        page.get_by_role("button", name=re.compile("合并回 main")).click()
        wait_state_badge("需要你")
        expect(page.locator(".card.decision").first).to_contain_text("change.txt")
        assert (repo / "change.txt").read_text() == "main-v2"
        page.get_by_role("button", name=re.compile("暂不合并")).click()
        wait_state_badge("待验收")
        assert list((tmp / "worktrees").glob("*/*"))
        print("Live: merge conflict abort and keep_manual passed")


if __name__ == "__main__":
    main()
