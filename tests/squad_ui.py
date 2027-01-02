"""npm run build && python3 tests/squad_ui.py — production UI, synthetic IPC envelopes."""
import os
import threading
from functools import partial
from http.server import ThreadingHTTPServer

from playwright.sync_api import expect, sync_playwright
from ui_e2e import INIT, ROOT, StaticHandler


def test_squad(page, url):
    project = {"id": "p", "name": "repo", "repo_path": "/repo"}
    lead = dict(id="lead", title="One request", project_id="p", state="running",
                adapter_kind="codex", squad_role="lead", squad_phase="scouting",
                branch_name="kerb/lead", stage="Investigating", updated_at="2026-01-01T00:00:00Z")
    child = dict(lead, id="engineer", parent_task_id="lead", squad_role="engineer",
                 squad_phase=None, title="Internal fix", adapter_kind="opencode",
                 branch_name="kerb/fix", base_ref="main", stage="Verifying", state="blocked")
    reviewer = dict(child, id="reviewer", title="Internal review", squad_role="reviewer", state="done")
    tasks = {task["id"]: task for task in (lead, child, reviewer)}
    calls, errors = [], []
    plan = {"plan_id": "lead", "original_prompt": lead["title"], "status": "pending",
            "items": [{"id": "a", "title": "Proposed fix", "prompt": "Fix it",
                       "scope_hint": "src", "disk_limit_mb": 100, "timeout_secs": 60, "max_errors": 2}]}
    boot = dict(mode="demo", projects=[project], tasks=[child, reviewer],
                coordinator_events=[], global_settings={"default_adapter": "codex"})

    def invoke(request):
        cmd, args = request["cmd"], request["args"]
        calls.append((cmd, args))
        data = None
        if cmd == "get_bootstrap_state":
            data = boot
        elif cmd == "list_harness_proposals":
            data = []
        elif cmd == "get_harness_dna":
            data = {"rules": []}
        elif cmd == "get_task_detail":
            data = dict(task=tasks[args["taskId"]], events=[], checkpoints=[], review_comments=[])
        elif cmd == "send_coordinator_message":
            data = {"kind": "tasks", "tasks": [lead]}
        elif cmd == "confirm_dispatch_plan":
            data = [dict(lead, squad_phase="executing")]
        return {"data": data, "events": [args] if cmd == "inject" else []}

    def emit(task, kind, payload, toast=False, snapshot=True):
        seq = len(calls) + 1
        event = dict(event_id=str(seq), seq=seq, project_id="p", task_id=task and task["id"],
                     kind=kind, payload=payload)
        alert = dict(id=str(seq), task_id=task["id"], title=task["title"],
                     kind="error", summary="Failure") if toast else None
        page.evaluate("args => window.__TAURI_INTERNALS__.invoke('inject', args)",
                      dict(event=event, task=task if snapshot else None, toast=alert))

    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.expose_function("testInvoke", invoke)
    page.add_init_script(INIT)
    page.goto(url)
    expect(page.locator(".attention-zero")).to_be_visible()
    emit(child, "decision_required", {}, toast=True)
    emit(dict(child, state="failed"), "error", {}, toast=True, snapshot=False)
    emit(reviewer, "acceptance_ready", {})
    for group in ("decision", "ready", "running"):
        expect(page.locator(f'[data-count="{group}"]')).to_contain_text("0")
    expect(page.locator(".toast, .inspector-active")).to_have_count(0)
    assert not any(cmd == "get_task_detail" for cmd, _ in calls)

    page.keyboard.press("Control+n")
    for name in ("OpenCode", "Claude"):
        page.locator(".squad-agent-pill", has_text=name).click()
    select = page.get_by_role("combobox", name="Lead & reviewer")
    expect(select).to_have_value("codex")
    select.select_option("claude_code")
    expect(page.locator(".squad-roles")).to_contain_text("Engineers · Codex, OpenCode")
    page.locator("#quickDispatchInput").fill("Fix; verify")
    page.locator("#quickDispatchInput").press("Enter")
    expect(page.locator(".quick-dispatch-modal")).to_have_count(0)
    assert ("send_coordinator_message", dict(projectId="p", message="Fix; verify",
            squadAdapters=["claude_code", "codex", "opencode"])) in calls
    emit(dict(lead, squad_phase="plan_pending"), "state_changed", {})
    emit(None, "plan_proposed", {"plan_id": "lead", "plan": plan})
    expect(page.locator(".focus-card.plan")).to_contain_text("Proposed fix")
    expect(page.locator('[data-count="decision"]')).to_contain_text("1")
    expect(page.locator('[data-count="running"]')).to_contain_text("0")
    page.keyboard.press("y")
    expect(page.locator(".attention-zero")).to_be_visible()
    assert ("confirm_dispatch_plan", dict(projectId="p", items=plan["items"], planId="lead")) in calls
    expect(page.locator('[data-count="running"]')).to_contain_text("1")

    page.keyboard.press("w")
    expect(page.locator(".actor-pill")).to_have_count(1)
    page.locator(".who-squad > summary").click()
    member = page.locator(".who-member", has_text="Internal fix")
    member.locator("summary").click()
    expect(member).to_contain_text("main → kerb/fix")
    expect(page.locator(".who-member button, .who-member [data-card-id]")).to_have_count(0)
    emit(dict(child, state="running", stage="Testing"), "state_changed", {})
    expect(member.get_by_text("Testing", exact=False)).to_be_visible()
    page.keyboard.press("Escape")
    expect(page.locator(".inspector-active")).to_have_count(0)

    solo = dict(lead, id="solo", title="Solo error", state="failed", squad_role=None, squad_phase=None)
    tasks["solo"] = solo
    emit(solo, "error", {}, toast=True)
    expect(page.locator(".toast")).to_contain_text("Solo error")
    expect(page.locator(".inspector-title")).to_have_text("Solo error")
    emit(dict(solo, state="archived"), "state_changed", {})
    expect(page.locator(".attention-zero")).to_be_visible()
    emit(dict(lead, state="done", squad_phase="ready"), "acceptance_ready", {})
    expect(page.locator(".inspector-title")).to_have_text("One request")
    expect(page.locator('[data-count="ready"]')).to_contain_text("1")

    # Recover a pending gate, never a child proposal. A second Lead may propose
    # while the first is being edited; cancelling it must preserve the first draft.
    boot["tasks"].append(dict(lead, squad_phase="plan_pending"))
    for seq, task_id in enumerate(("lead", "engineer"), start=1):
        boot["coordinator_events"].append(dict(
            seq=seq, event_id=str(seq), project_id="p", task_id=None, kind="plan_proposed",
            payload=dict(plan_id=task_id, plan=dict(plan, plan_id=task_id))))
    page.reload()
    expect(page.locator('[data-count="decision"]')).to_contain_text("1")
    expect(page.locator(".inspector-title")).to_have_text("One request")
    page.keyboard.press("e")
    page.locator(".plan-item-row .field-input").fill("Edited fix")
    page.locator(".focus-card.plan button", has_text="Done Editing").click()
    other = dict(lead, id="other", title="Another request", squad_phase="plan_pending")
    emit(other, "state_changed", {})
    emit(None, "plan_proposed", dict(plan_id="other", plan=dict(
        plan, plan_id="other", original_prompt=other["title"])))
    page.keyboard.press("Tab")
    expect(page.locator(".inspector-title")).to_have_text("Another request")
    page.keyboard.press("x")
    expect(page.locator(".focus-card.plan")).to_contain_text("Edited fix")
    assert ("cancel_dispatch_plan", dict(projectId="p", planId="other")) in calls
    emit(dict(other, squad_phase="stopped", state="failed"), "state_changed", {})
    expect(page.locator('[data-count="decision"]')).to_contain_text("1")
    assert not errors, errors


if __name__ == "__main__":
    handler = partial(StaticHandler, directory=str(ROOT / "dist"))
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server, sync_playwright() as pw:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        browser = pw.chromium.launch(executable_path=os.getenv("KERB_TEST_CHROMIUM"))
        try:
            test_squad(browser.new_page(locale="en-US"), f"http://127.0.0.1:{server.server_port}")
            print("Squad dispatch, plan, child filtering, Who and solo fallback passed")
        finally:
            browser.close()
            server.shutdown()
