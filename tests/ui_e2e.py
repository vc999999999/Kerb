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
               KERB_DISABLE_BRAIN="1",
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
            expect(page.locator(".brand")).to_contain_text("Demo")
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
        # Zero sidebar, zero transcript list
        expect(page.locator(".sidebar")).to_have_count(0)
        expect(page.locator(".transcript")).to_have_count(0)
        expect(page.locator(".ambient-pill")).to_be_visible()

        # Three-state counters: 2 Decision, 1 Ready, 1 Running
        expect(page.locator(".pill-counter.decision")).to_contain_text("2")
        expect(page.locator(".pill-counter.ready")).to_contain_text("1")
        expect(page.locator(".pill-counter.running")).to_contain_text("1")

        # All task capsules start collapsed by default across 3 horizontal lanes
        expect(page.locator(".task-capsule")).to_have_count(4)
        expect(page.locator(".capsule-body")).to_have_count(0)
        expect(page.locator('.capsule-group[data-group="decision"] .task-capsule')).to_have_count(2)
        expect(page.locator('.capsule-group[data-group="ready"] .task-capsule')).to_have_count(1)
        expect(page.locator('.capsule-group[data-group="running"] .task-capsule')).to_have_count(1)

        # Verify horizontal 3-column layout and zero horizontal overflow
        dec_box = page.locator('.capsule-group[data-group="decision"]').bounding_box()
        rdy_box = page.locator('.capsule-group[data-group="ready"]').bounding_box()
        run_box = page.locator('.capsule-group[data-group="running"]').bounding_box()
        assert dec_box["x"] < rdy_box["x"] < run_box["x"], (dec_box, rdy_box, run_box)
        assert abs(dec_box["y"] - rdy_box["y"]) < 2 and abs(rdy_box["y"] - run_box["y"]) < 2
        assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth")

        # Single-open accordion: expand first Decision, then Running -> Decision collapses
        page.locator('.capsule-group[data-group="decision"] .capsule-row').first.click()
        expect(page.locator(".capsule-body")).to_have_count(1)
        expect(page.locator(".capsule-body .focus-card.decision")).to_be_visible()

        page.locator('.capsule-group[data-group="running"] .capsule-row').first.click()
        expect(page.locator(".capsule-body")).to_have_count(1)
        expect(page.locator(".capsule-body .focus-card.running-card")).to_be_visible()
        expect(page.locator(".transcript")).to_have_count(0)

        # Esc collapses back to 0 open
        page.keyboard.press("Escape")
        expect(page.locator(".capsule-body")).to_have_count(0)

        # Resolve both Decision capsules via click -> expand -> Y (each auto-collapses on move)
        page.locator('.capsule-group[data-group="decision"] .capsule-row').first.click()
        expect(page.locator(".capsule-body .focus-card.decision")).to_be_visible()
        page.keyboard.press("y")
        expect(page.locator(".pill-counter.decision")).to_contain_text("1")
        expect(page.locator(".pill-counter.running")).to_contain_text("2")
        expect(page.locator(".capsule-body")).to_have_count(0)

        page.locator('.capsule-group[data-group="decision"] .capsule-row').first.click()
        expect(page.locator(".capsule-body .focus-card.decision")).to_be_visible()
        page.keyboard.press("y")
        expect(page.locator(".pill-counter.decision")).to_contain_text("0")
        expect(page.locator(".pill-counter.running")).to_contain_text("3")
        expect(page.locator(".capsule-body")).to_have_count(0)

        # Expand Ready capsule -> lane widens cleanly with zero horizontal overflow
        page.locator('.capsule-group[data-group="ready"] .capsule-row').first.click()
        expect(page.locator(".capsule-body .focus-card.acceptance")).to_be_visible()
        expect(page.locator(".focus-diff-preview")).to_be_visible()
        page.wait_for_timeout(260)
        rdy_exp_box = page.locator('.capsule-group[data-group="ready"]').bounding_box()
        run_shrunk_box = page.locator('.capsule-group[data-group="running"]').bounding_box()
        assert rdy_exp_box["width"] >= 520 and rdy_exp_box["width"] > run_shrunk_box["width"] * 1.6, (rdy_exp_box, run_shrunk_box)
        assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth")
        page.keyboard.press("d")
        expect(page.locator(".drawer")).to_be_visible()
        expect(page.locator(".drawer")).not_to_contain_text("Refresh")
        expect(page.locator(".drawer")).to_contain_text("redactHeader")
        page.locator(".drawer-tab", has_text="src/logging/error_format.ts").click()
        expect(page.locator(".drawer")).to_contain_text("formatCompactError")
        page.keyboard.press("Escape")
        expect(page.locator(".drawer")).to_have_count(0)

        page.keyboard.press("m")
        expect(page.locator(".pill-counter.ready")).to_contain_text("0")
        expect(page.locator('.capsule-group[data-group="ready"] .task-capsule')).to_have_count(0)
        expect(page.locator('.capsule-group[data-group="ready"] .lane-empty')).to_be_visible()
        expect(page.locator(".capsule-body")).to_have_count(0)

        # Quick Dispatch Modal shows workspace chip & creates collapsed Plan capsule in Decision
        page.keyboard.press("Control+n")
        expect(page.locator(".quick-dispatch-modal")).to_be_visible()
        expect(page.locator(".dispatch-ws-chip")).to_contain_text("acme-api")
        page.locator(".quick-dispatch-modal .ai-composer-chip", has_text="Plan").click()
        dispatch_input = page.locator("#quickDispatchInput")
        dispatch_input.fill("修复登录竞态，顺便补齐限流单元测试")
        dispatch_input.press("Enter")

        expect(page.locator(".quick-dispatch-modal")).to_have_count(0)
        expect(page.locator('.capsule-group[data-group="decision"] .task-capsule.plan')).to_be_visible()
        expect(page.locator(".capsule-body")).to_have_count(0)
        expect(page.locator(".pill-counter.decision")).to_contain_text("1")

        # Expand Plan capsule and launch with Y -> Plan gone, Running=5
        page.locator(".task-capsule.plan .capsule-row").click()
        expect(page.locator(".capsule-body .focus-card.plan")).to_be_visible()
        page.keyboard.press("y")
        expect(page.locator(".task-capsule.plan")).to_have_count(0)
        expect(page.locator(".pill-counter.running")).to_contain_text("5")
        expect(page.locator(".capsule-body")).to_have_count(0)

        # Theme toggle via T
        page.keyboard.press("t")
        expect(page.locator("html")).to_have_attribute("data-theme", "paper")
        page.keyboard.press("t")
        expect(page.locator("html")).to_have_attribute("data-theme", "carbon")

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
        print("Demo: three-state capsules, accordion, Esc/Y/D/M loop, workspace chip, Plan Gate and IPC restrictions passed")

    with application(browser, url, "live", tmp) as (page, invoke):
        expect(page.locator(".sidebar")).to_have_count(0)
        expect(page.get_by_text("Welcome to Kerb")).to_be_visible()
        expect(page.locator(".demo-trigger")).to_have_count(0)

        # Quick init creates default workspace directly on the Ambient Pill strip
        page.get_by_role("button", name="Quick Start").click()
        expect(page.locator(".ambient-ws-chip", has_text="默认工作区")).to_be_visible()
        expect(page.locator(".quick-dispatch-modal")).to_be_visible()
        page.keyboard.press("Escape")
        expect(page.locator(".quick-dispatch-modal")).to_have_count(0)

        # Open refreshed Workspaces modal directly via '+ Folder' button
        page.locator(".ambient-ws-add-pill", has_text="+ Folder").click()
        expect(page.locator(".modal-title")).to_contain_text("Workspaces")
        plain = tmp / "plain data dir"
        plain.mkdir()
        path = page.get_by_placeholder(re.compile("Local folder or Git repo"))
        path.fill(str(plain))
        path.press("Enter")
        expect(page.locator(".modal")).to_contain_text("plain data dir")
        page.locator(".modal .project-list-row", has_text="plain data dir").get_by_role("button", name="Remove").click()
        expect(page.locator(".modal")).not_to_contain_text("plain data dir")

        # Replace default workspace with a real Git repo
        repo = tmp / "test repo"
        subprocess.run(["git", "init", "-q", "-b", "main", repo], check=True)
        subprocess.run(["git", "-C", repo, "-c", "user.name=Test", "-c",
                        "user.email=test@example.org", "commit", "--allow-empty",
                        "-qm", "init"], check=True)
        path = page.get_by_placeholder(re.compile("Local folder or Git repo"))
        path.fill(str(repo))
        path.press("Enter")
        expect(page.locator(".modal")).to_contain_text("Not Ready")
        page.locator(".modal .project-list-row", has_text="默认工作区").get_by_role("button", name="Remove").click()
        page.keyboard.press("Escape")

        # Quick Dispatch without CLI keeps modal open and shows inline error
        page.keyboard.press("Control+n")
        expect(page.locator(".dispatch-ws-chip")).to_contain_text("test repo")
        dispatch_input = page.locator("#quickDispatchInput")
        dispatch_input.fill("修复登录竞态")
        dispatch_input.press("Enter")
        expect(page.locator(".composer-inline-error")).to_contain_text("CLI")
        expect(dispatch_input).to_have_value("修复登录竞态")
        assert "Live" in invoke({"cmd": "simulate_event", "args": {"kind": "error"}})["error"]
        assert not (tmp / "worktrees").exists()
        print("Live: clean start, inline workspace strip, directory modal, CLI error and simulation rejection passed")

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
        dispatch_input.press("Enter")
        expect(page.locator(".quick-dispatch-modal")).to_have_count(0)

        def wait_group_capsule(group, title_text):
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                page.evaluate("window.__TAURI_INTERNALS__.invoke('get_bootstrap_state')")
                loc = page.locator(f'.capsule-group[data-group="{group}"] .task-capsule', has_text=title_text)
                if loc.count():
                    return loc.first
                time.sleep(0.05)
            raise AssertionError(f"Expected capsule '{title_text}' in group '{group}'")

        cap = wait_group_capsule("decision", "修复登录竞态")
        cap.locator(".capsule-row").click()
        expect(page.locator(".capsule-body .focus-card.decision")).to_contain_text("sessionId")
        (tmp / "ready").touch()
        page.locator(".focus-card.decision").get_by_role("button", name=re.compile("Retry")).click()

        cap = wait_group_capsule("ready", "修复登录竞态")
        assert not (repo / "change.txt").exists()
        cap.locator(".capsule-row").click()
        expect(page.locator(".capsule-body .focus-card.acceptance")).to_contain_text("change.txt")

        # Open DiffDrawer via clicking changed file row
        page.locator(".focus-file-row", has_text="change.txt").click()
        expect(page.locator(".drawer")).to_contain_text("verified")
        page.keyboard.press("Escape")
        expect(page.locator(".drawer")).to_have_count(0)

        # Merge with M -> Queue Zero and file lands on main
        page.keyboard.press("m")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and not (repo / "change.txt").exists():
            time.sleep(0.05)
        assert (repo / "change.txt").read_text() == "verified"
        assert not list((tmp / "worktrees").glob("*/*"))
        expect(page.locator(".queue-zero")).to_be_visible()
        print("Live: ACP failure, retry, expandable Ready capsule, DiffDrawer and M merge passed")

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
        page.keyboard.press("Control+n")
        dispatch_input = page.locator("#quickDispatchInput")
        dispatch_input.fill("制造合并冲突")
        dispatch_input.press("Enter")
        expect(page.locator(".quick-dispatch-modal")).to_have_count(0)
        cap = wait_group_capsule("ready", "制造合并冲突")
        cap.locator(".capsule-row").click()
        expect(page.locator(".capsule-body .focus-card.acceptance")).to_be_visible()

        (repo / "change.txt").write_text("main-v2")
        subprocess.run(["git", "-C", repo, "add", "change.txt"], check=True)
        subprocess.run(["git", "-C", repo, "-c", "user.name=Test", "-c",
                        "user.email=test@example.org", "commit", "-qm", "main-v2"], check=True)

        page.keyboard.press("m")
        cap = wait_group_capsule("decision", "制造合并冲突")
        cap.locator(".capsule-row").click()
        expect(page.locator(".capsule-body .focus-card.decision")).to_contain_text("change.txt")
        assert (repo / "change.txt").read_text() == "main-v2"
        page.locator(".focus-card.decision").get_by_role("button", name=re.compile("Keep Branch")).click()
        wait_group_capsule("ready", "制造合并冲突")
        assert list((tmp / "worktrees").glob("*/*"))
        print("Live: merge conflict abort and keep_manual passed")


if __name__ == "__main__":
    main()
