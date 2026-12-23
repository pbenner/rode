#!/usr/bin/env python3
"""Check shared ACP account notices using native controls, without inference."""

import json
import os
import shutil
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/agent-account-ui")
from ui_fixture import native_session, project_args
from ui_harness import fixture_directory, fixture_environment, read_json_lines, screenshot

for provider, executable in [
    ("Claude", "agent-claude-executable"),
    ("Acp", "agent-acp-executable"),
]:
    with fixture_directory(prefix="rode-account-ui-") as base:
        project = base / "project"
        project.mkdir()
        shutil.copy2(ROOT / "tests/fixtures/agent.py", project / "agent.py")
        (project / "agent.py").chmod(0o700)
        options = project / "history-fixture.json"
        options.write_text(json.dumps({"auth_state": "unauthenticated"}))
        calls = project / "agent-rpc.jsonl"
        with native_session(
            project_args(project), fixture_environment(base), project, provider.lower()
        ) as ui:
            ui.command("Agent: Chat")
            ui.click("agent-provider-menu")
            ui.click("agent-provider-" + provider)
            if provider == "Claude":
                ui.click("agent-settings")
            ui.edit(executable, "./agent.py")
            ui.click("agent-settings")
            ui.control("agent-sign-in-required")
            assert all(
                call.get("method") in ("initialize", "auth/status")
                for call in read_json_lines(calls)
            ), "Account discovery created a conversation"
            ui.resize(640, 700)
            screenshot(ui.window, provider.lower() + "-signed-out.png")
            ui.click("agent-account-settings")
            ui.control(executable)
            if provider == "Claude":
                ui.scroll_to_control("agent-sign-in", over="agent-settings-panel")
                ui.control("agent-sign-in")
            for value, expected in [
                ({"auth_state": "authenticated"}, "SignedIn"),
                ({"auth_state": "not_required"}, "NotRequired"),
                ({"auth_status_supported": False}, "Unknown"),
                ({"auth_status_error": -32603}, "Unknown"),
                ({"auth_state": "authenticated"}, "SignedIn"),
            ]:
                options.write_text(json.dumps(value))
                before = sum(call.get("method") == "initialize" for call in read_json_lines(calls))
                ui.scroll_to_control("agent-account-check", over="agent-settings-panel")
                ui.click("agent-account-check")
                ui.wait(
                    lambda: (
                        sum(call.get("method") == "initialize" for call in read_json_lines(calls))
                        > before
                    ),
                    "Account check was not requested",
                )
                ui.control("agent-account-status-" + expected)
                ui.click("agent-settings")
                ui.absent("agent-settings-panel")
                ui.absent("agent-sign-in-required")
                if expected == "Unknown":
                    ui.control("agent-account-unknown")
                    screenshot(ui.window, provider.lower() + "-unknown.png")
                    ui.click("agent-account-settings")
                else:
                    ui.absent("agent-account-unknown")
                    ui.click("agent-settings")
                ui.control("agent-settings-panel")
            ui.click("agent-settings")
            # A credential rejected by a live worker must override an earlier
            # successful metadata check, including the host-owned chat view.
            options.write_text(json.dumps({"auth_state": "unauthenticated"}))
            ui.edit("agent-composer", "check login failure")
            ui.press("agent-composer", "Return")
            ui.wait(
                lambda: (
                    sum(call.get("method") == "session/prompt" for call in read_json_lines(calls))
                    == 1
                ),
                "No live authentication failure was exercised",
            )
            ui.control("agent-sign-in-required")
            assert (
                sum(call.get("method") == "session/prompt" for call in read_json_lines(calls)) == 1
            ), "Authentication failure replayed the prompt"
            if provider == "Claude":
                # Returning from login must check again even when the last live
                # worker reported missing credentials. No prompt is replayed.
                ui.click("agent-account-settings")
                ui.scroll_to_control("agent-sign-in", over="agent-settings-panel")
                ui.click("agent-sign-in")
                ui.control("agent-login-close")
                options.write_text(json.dumps({"auth_state": "authenticated"}))
                checks_before = sum(
                    call.get("method") == "auth/status" for call in read_json_lines(calls)
                )
                ui.click("agent-login-close")
                ui.click("agent-settings")
                ui.absent("agent-settings-panel")
                ui.wait(
                    lambda: (
                        sum(call.get("method") == "auth/status" for call in read_json_lines(calls))
                        > checks_before
                    ),
                    "Returning from login kept the failed worker's stale account status",
                )
                ui.click("agent-settings")
                ui.scroll_to_control("agent-account-status-SignedIn", over="agent-settings-panel")
                ui.control("agent-account-status-SignedIn")
                assert (
                    sum(call.get("method") == "session/prompt" for call in read_json_lines(calls))
                    == 1
                ), "Returning from login replayed the failed prompt"
        print(
            f"{provider}: account notices, settings, unknown states and live authentication errors passed."
        )
