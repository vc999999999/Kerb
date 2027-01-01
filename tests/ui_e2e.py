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
    for cli in ("OPENCODE", "CLAUDE", "CODEX", "CURSOR", "PI"):
        env[f"KERB_{cli}_BIN"] = str(tmp / "missing-cli")
    backend = subprocess.Popen([str(BRIDGE), mode], stdin=subprocess.PIPE,
                               stdout=subprocess.PIPE, text=True, env=env, cwd=tmp)
    page = browser.new_page(viewport={"width": 1440, "height": 900}, locale="en-US")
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
        # Zero sidebar, zero transcript list; Demo starts in warm paper console theme
        expect(page.locator(".sidebar")).to_have_count(0)
        expect(page.locator(".transcript")).to_have_count(0)
        expect(page.locator("html")).to_have_attribute("data-theme", "paper")
        expect(page.locator(".fleet-workbench")).to_be_visible()

        # Minimal toolbar invariants: no redundant counters, no theme icon, no horizontal ws strip
        expect(page.locator(".ambient-counters")).to_have_count(0)
        expect(page.locator(".ambient-theme-icon")).to_have_count(0)
        expect(page.locator(".ambient-ws-chip")).to_have_count(0)
        expect(page.locator(".ambient-repo-btn")).to_be_visible()
        expect(page.locator(".ambient-new-icon")).to_be_visible()

        # Three-state group badges: 2 Decision, 1 Ready, 1 Running
        expect(page.locator('.actor-group[data-group="decision"] .group-count-badge')).to_have_text("2")
        expect(page.locator('.actor-group[data-group="ready"] .group-count-badge')).to_have_text("1")
        expect(page.locator('.actor-group[data-group="running"] .group-count-badge')).to_have_text("1")

        # All task capsules start unselected; right inspector shows calm empty state
        expect(page.locator(".actor-pill")).to_have_count(4)
        expect(page.locator(".inspector-empty")).to_be_visible()
        expect(page.locator(".inspector-active")).to_have_count(0)
        expect(page.locator(".slot-tile.occupied")).to_have_count(1)
        expect(page.locator(".slot-tile")).to_have_count(4)

        # Verify left console & right inspector sit horizontally with zero overflow
        console_box = page.locator(".fleet-console").bounding_box()
        insp_box = page.locator(".fleet-inspector").bounding_box()
        assert console_box["x"] < insp_box["x"]
        assert abs(console_box["y"] - insp_box["y"]) < 2
        assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth")

        # Single-open inspector: click Decision, then Running -> replaces cleanly, shows route chip
        page.locator('.actor-group[data-group="decision"] .actor-pill').first.click()
        expect(page.locator(".inspector-active")).to_have_count(1)
        expect(page.locator(".inspector-sheet .focus-card.decision")).to_be_visible()
        expect(page.locator(".inspector-timeline .milestone-row")).to_have_count(2)

        page.locator('.actor-group[data-group="running"] .actor-pill').first.click()
        expect(page.locator(".inspector-active")).to_have_count(1)
        expect(page.locator(".inspector-sheet .focus-card.running-card")).to_be_visible()
        expect(page.locator(".fleet-route-chip")).to_contain_text("S01")

        # Esc closes inspector back to empty state
        page.keyboard.press("Escape")
        expect(page.locator(".inspector-empty")).to_be_visible()

        # Resolve both Decision capsules via click -> Y (each auto-closes on state move)
        page.locator('.actor-group[data-group="decision"] .actor-pill').first.click()
        expect(page.locator(".inspector-sheet .focus-card.decision")).to_be_visible()
        page.keyboard.press("y")
        expect(page.locator('.actor-group[data-group="decision"] .group-count-badge')).to_have_text("1")
        expect(page.locator('.actor-group[data-group="running"] .group-count-badge')).to_have_text("2")
        expect(page.locator(".slot-tile.occupied")).to_have_count(2)
        expect(page.locator(".inspector-empty")).to_be_visible()

        page.locator('.actor-group[data-group="decision"] .actor-pill').first.click()
        expect(page.locator(".inspector-sheet .focus-card.decision")).to_be_visible()
        page.keyboard.press("y")
        expect(page.locator('.actor-group[data-group="decision"]')).to_have_count(0)
        expect(page.locator('.actor-group[data-group="running"] .group-count-badge')).to_have_text("3")
        expect(page.locator(".slot-tile.occupied")).to_have_count(3)
        expect(page.locator(".inspector-empty")).to_be_visible()

        # Inspect Ready capsule -> diff preview -> D opens DiffDrawer -> M merges
        page.locator('.actor-group[data-group="ready"] .actor-pill').first.click()
        expect(page.locator(".inspector-sheet .focus-card.acceptance")).to_be_visible()
        expect(page.locator(".focus-diff-preview")).to_be_visible()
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
        expect(page.locator('.actor-group[data-group="ready"]')).to_have_count(0)
        expect(page.locator(".inspector-empty")).to_be_visible()

        # Quick Dispatch Modal -> Plan capsule in Decision -> Y launches into slots
        page.keyboard.press("Control+n")
        expect(page.locator(".quick-dispatch-modal")).to_be_visible()
        expect(page.locator(".dispatch-ws-chip")).to_contain_text("acme-api")
        page.locator(".quick-dispatch-modal .ai-composer-chip", has_text="Plan").click()
        dispatch_input = page.locator("#quickDispatchInput")
        dispatch_input.fill("修复登录竞态，顺便补齐限流单元测试")
        dispatch_input.press("Enter")

        expect(page.locator(".quick-dispatch-modal")).to_have_count(0)
        expect(page.locator(".actor-pill.plan")).to_be_visible()
        expect(page.locator(".inspector-empty")).to_be_visible()
        expect(page.locator('.actor-group[data-group="decision"] .group-count-badge')).to_have_text("1")

        page.locator(".actor-pill.plan").click()
        expect(page.locator(".inspector-sheet .focus-card.plan")).to_be_visible()
        page.keyboard.press("y")
        expect(page.locator(".actor-pill.plan")).to_have_count(0)
        expect(page.locator('.actor-group[data-group="running"] .group-count-badge')).to_have_text("5")
        expect(page.locator(".slot-tile.occupied")).to_have_count(5)

        # Theme toggle via T: paper -> carbon -> paper
        page.keyboard.press("t")
        expect(page.locator("html")).to_have_attribute("data-theme", "carbon")
        page.keyboard.press("t")
        expect(page.locator("html")).to_have_attribute("data-theme", "paper")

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
        print("Demo: Fleet Console, slot deck, inspector, route bar, Esc/Y/D/M loop, Plan Gate and IPC restrictions passed")

    with application(browser, url, "live", tmp) as (page, invoke):
        expect(page.locator(".sidebar")).to_have_count(0)
        expect(page.get_by_text("Welcome to Kerb")).to_be_visible()
        expect(page.locator(".demo-trigger")).to_have_count(0)

        page.get_by_role("button", name="Quick Start").click()
        expect(page.locator(".ambient-repo-btn", has_text="默认工作区")).to_be_visible()
        expect(page.locator(".quick-dispatch-modal")).to_be_visible()
        page.keyboard.press("Escape")
        expect(page.locator(".quick-dispatch-modal")).to_have_count(0)

        page.locator(".ambient-repo-btn").click()
        page.locator(".repo-popover").get_by_role("button", name="Manage Folders…").click()
        expect(page.locator(".modal-title")).to_contain_text("Workspaces")
        plain = tmp / "plain data dir"
        plain.mkdir()
        path = page.get_by_placeholder(re.compile("Local folder or Git repo"))
        path.fill(str(plain))
        path.press("Enter")
        expect(page.locator(".modal")).to_contain_text("plain data dir")
        remove = page.locator(".modal .project-list-row", has_text="plain data dir").get_by_role("button", name="Remove")
        # Removing a workspace deletes all of its tasks, so one click only arms the button.
        remove.click()
        expect(page.locator(".modal")).to_contain_text("plain data dir")
        page.locator(".modal .project-list-row", has_text="plain data dir").get_by_role("button", name="Confirm Remove").click()
        expect(page.locator(".modal")).not_to_contain_text("plain data dir")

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
        page.locator(".modal .project-list-row", has_text="默认工作区").get_by_role("button", name="Confirm Remove").click()
        page.keyboard.press("Escape")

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

        def wait_actor(group, title_text):
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                page.evaluate("window.__TAURI_INTERNALS__.invoke('get_bootstrap_state')")
                loc = page.locator(f'.actor-group[data-group="{group}"] .actor-pill', has_text=title_text)
                if loc.count():
                    return loc.first
                time.sleep(0.05)
            raise AssertionError(f"Expected actor '{title_text}' in group '{group}'")

        pill = wait_actor("decision", "修复登录竞态")
        pill.click()
        expect(page.locator(".inspector-sheet .focus-card.decision")).to_contain_text("sessionId")
        (tmp / "ready").touch()
        page.locator(".focus-card.decision").get_by_role("button", name=re.compile("Retry")).click()

        pill = wait_actor("ready", "修复登录竞态")
        assert not (repo / "change.txt").exists()
        pill.click()
        expect(page.locator(".inspector-sheet .focus-card.acceptance")).to_contain_text("change.txt")

        page.locator(".focus-file-row", has_text="change.txt").click()
        expect(page.locator(".drawer")).to_contain_text("verified")
        page.keyboard.press("Escape")
        expect(page.locator(".drawer")).to_have_count(0)

        page.keyboard.press("m")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and not (repo / "change.txt").exists():
            time.sleep(0.05)
        assert (repo / "change.txt").read_text() == "verified"
        assert not list((tmp / "worktrees").glob("*/*"))
        expect(page.locator(".queue-zero")).to_be_visible()
        print("Live: ACP failure, retry, Fleet Console inspector, DiffDrawer and M merge passed")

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
        pill = wait_actor("ready", "制造合并冲突")
        pill.click()
        expect(page.locator(".inspector-sheet .focus-card.acceptance")).to_be_visible()

        (repo / "change.txt").write_text("main-v2")
        subprocess.run(["git", "-C", repo, "add", "change.txt"], check=True)
        subprocess.run(["git", "-C", repo, "-c", "user.name=Test", "-c",
                        "user.email=test@example.org", "commit", "-qm", "main-v2"], check=True)

        page.keyboard.press("m")
        pill = wait_actor("decision", "制造合并冲突")
        pill.click()
        expect(page.locator(".inspector-sheet .focus-card.decision")).to_contain_text("change.txt")
        assert (repo / "change.txt").read_text() == "main-v2"
        page.locator(".focus-card.decision").get_by_role("button", name=re.compile("Keep Branch")).click()
        pill = wait_actor("ready", "制造合并冲突")
        worktrees = list((tmp / "worktrees").glob("*/*"))
        assert worktrees
        print("Live: merge conflict abort and keep_manual passed")

        # Conflict abort commits the task branch, so dirty the leftover worktree again.
        (worktrees[0] / "wip.txt").write_text("uncommitted\n")
        pill.click()
        expect(page.locator(".inspector-sheet .focus-card.acceptance")).to_be_visible()

        # Dirty worktrees refuse the first discard; the dialog stays open and asks again.
        page.keyboard.press("x")
        expect(page.locator(".modal-title")).to_contain_text("Discard Task?")
        page.keyboard.press("x")
        expect(page.locator(".modal-title")).to_contain_text("Discard Uncommitted Work?")
        expect(page.locator(".modal")).to_contain_text("uncommitted or untracked")
        page.keyboard.press("Escape")
        expect(page.locator(".modal")).to_have_count(0)
        wait_actor("ready", "制造合并冲突")
        assert list((tmp / "worktrees").glob("*/*"))

        page.keyboard.press("x")
        page.keyboard.press("x")
        expect(page.locator(".modal-title")).to_contain_text("Discard Uncommitted Work?")
        page.get_by_role("button", name=re.compile("Discard Anyway")).click()
        expect(page.locator(".modal")).to_have_count(0)
        expect(page.locator('.actor-pill', has_text="制造合并冲突")).to_have_count(0)
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and list((tmp / "worktrees").glob("*/*")):
            time.sleep(0.05)
        assert not list((tmp / "worktrees").glob("*/*"))
        print("Live: dirty worktree discard requires a second confirm and then cleans up")

        # A task branch that adds a credential-looking file must refuse the first merge,
        # arm the acceptance card, and only go through on the second confirm.
        worker.write_text("""#!/usr/bin/env node
const fs = require("node:fs");
require("node:readline").createInterface({input: process.stdin}).on("line", line => {
  const {id, method} = JSON.parse(line);
  let result = {};
  if (method === "initialize") result = {protocolVersion: 1};
  if (method === "session/new") result = {sessionId: "ui-e2e-secret"};
  if (method === "session/prompt") {
    fs.writeFileSync("feature.txt", "shipped");
    fs.writeFileSync(".env", "OPENAI_API_KEY=sk-live\\n");
    result = {stopReason: "end_turn"};
  }
  console.log(JSON.stringify({id, jsonrpc: "2.0", result}));
});
""")
        worker.chmod(0o700)
        page.keyboard.press("Control+n")
        dispatch_input.fill("带凭证合并")
        dispatch_input.press("Enter")
        expect(page.locator(".quick-dispatch-modal")).to_have_count(0)
        pill = wait_actor("ready", "带凭证合并")
        pill.click()
        expect(page.locator(".inspector-sheet .focus-card.acceptance")).to_be_visible()

        page.keyboard.press("m")
        card = page.locator(".inspector-sheet .focus-card.acceptance")
        expect(card).to_contain_text("credential-looking")
        expect(card).to_contain_text(".env")
        expect(card).to_contain_text("Merge Anyway")
        assert not (repo / ".env").exists(), "a refused merge must not reach the target branch"
        assert not (repo / "feature.txt").exists()

        page.keyboard.press("m")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and not (repo / ".env").exists():
            time.sleep(0.05)
        assert (repo / "feature.txt").read_text() == "shipped"
        assert (repo / ".env").read_text() == "OPENAI_API_KEY=sk-live\n"
        print("Live: merge carrying a credential path requires a second confirm")


if __name__ == "__main__":
    main()
