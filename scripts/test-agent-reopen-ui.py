#!/usr/bin/env python3
"""Restore saved chats and reattach idle/active work without restarting its backend."""

import json
import os
import shutil
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/agent-reopen-ui")
from ui_fixture import native_session, project_args
from ui_harness import (
    ARTIFACTS,
    fixture_directory,
    fixture_environment,
    read_json_lines,
    read_preferences,
)

REMOTE = os.environ.get("RODE_AGENT_REOPEN_UI_REMOTE") == "1"


def run(provider, executable):
    with fixture_directory(prefix="rode-agent-reopen-") as base:
        project = base / "project"
        project.mkdir()
        shutil.copy2(ROOT / "tests/fixtures/agent.py", project / "agent.py")
        (project / "agent.py").chmod(0o700)
        env = fixture_environment(base)
        prefs = base / "data/rode/app.ron"
        calls_path = project / "agent-rpc.jsonl"
        codex = provider == "Codex"
        method = "thread/resume" if codex else "session/load"
        identity = "threadId" if codex else "sessionId"

        def calls():
            return read_json_lines(calls_path)

        def resumes():
            return [call["params"][identity] for call in calls() if call.get("method") == method]

        def prompts():
            return [
                call for call in calls() if call.get("method") in ("turn/start", "session/prompt")
            ]

        def references():
            return json.loads(read_preferences(prefs).get("agent_last_conversations", "{}"))

        @contextmanager
        def session(phase):
            label = provider.lower() + "-" + phase
            try:
                with native_session(
                    project_args(project, remote=REMOTE), env, project, label
                ) as ui:
                    yield ui
            finally:
                (ARTIFACTS / (label + "-preferences.json")).write_text(
                    json.dumps(read_preferences(prefs), indent=2)
                )
                if calls_path.exists():
                    shutil.copy2(calls_path, ARTIFACTS / (label + "-rpc.jsonl"))

        def restore(ui, previous_native=None):
            ui.wait(
                lambda: resumes()[-1:] == ["saved-2"], "The exact remembered chat was not resumed"
            )
            ui.control("agent-idle")
            ui.value("agent-conversation-id", "saved-2")
            ui.absent("agent-history-filter")
            ui.wait(
                lambda: any(
                    saved["conversation"] == "saved-2" and saved["native"] != previous_native
                    for saved in references().values()
                ),
                "The displayed conversation reference was not persisted",
            )

        with session("setup") as ui:
            ui.command("Agent: Chat")
            if provider != "Codex":
                ui.click("agent-provider-menu")
                ui.click("agent-provider-" + provider)
            ui.click("agent-settings")
            ui.edit(executable, "./agent.py")
            ui.control("agent-reopen-last-conversation")
            ui.click("agent-settings")
            ui.click("agent-history")
            ui.control("agent-history-ready")
            ui.click("agent-history-more")
            ui.click("agent-history-restore:saved-2")
            restore(ui)
        previous_native = next(iter(references().values()))["native"]
        before = len(resumes())
        with session("history") as ui:
            ui.command("Agent: Chat")
            ui.wait(
                lambda: len(resumes()) == before + 1, "Opening Chat did not restore saved history"
            )
            restore(ui, previous_native)
            ui.click("agent-persistence")
            ui.click("agent-persist-on")
            ui.control("agent-persistence:on")
            # The reopened host controller owns the transcript; native attachment
            # must reuse its ID rather than resume the backend a second time.
            retained = next(
                saved["native"]
                for saved in references().values()
                if saved["conversation"] == "saved-2"
            )
        before = len(resumes())
        with session("live") as ui:
            ui.command("Agent: Chat")
            ui.value("agent-native-id", retained)
            ui.value("agent-conversation-id", "saved-2")
            ui.control("agent-idle")
            ui.wait(
                lambda: any(saved["native"] == retained for saved in references().values()),
                "The retained controller reference changed",
            )
            ui.control("agent-composer", focused=True)
            assert len(resumes()) == before, "Reconnecting persistent work resumed a second backend"
            ui.click("agent-persistence")
            ui.click("agent-persist-auto")
            ui.control("agent-persistence:auto")
            ui.edit("agent-composer", "approve")
            ui.click("agent-send")
            ui.control("agent-permission-choice-0")
            ui.wait(lambda: len(prompts()) == 1, "The fixture did not start its held turn")
            ui.click("close-project")
            ui.control("welcome-screen")
            ui.click("open-project")
            ui.control("project-dialog-ready")
            ui.edit("project-dialog-path", str(project))
            ui.click("project-dialog-browse")
            ui.control("project-dialog-ready")
            ui.click("project-dialog-open")
            ui.absent("project-dialog-path")
            ui.layout(
                lambda state: (
                    (state.get("project") or {}).get("ready")
                    and state["project"]["root"] == str(project)
                ),
                "The project did not reopen",
            )
            ui.command("Agent: Chat")
            ui.value("agent-native-id", retained)
            ui.control("agent-permission-choice-0")
            assert len(resumes()) == before, "Project reopen resumed a second backend during a turn"
        # A retained backend keeps running even if its executable is unavailable
        # to a new process. Reattachment must not depend on a startup probe.
        (project / "agent.py").chmod(0o600)
        with session("busy") as ui:
            ui.command("Agent: Chat")
            ui.value("agent-native-id", retained)
            ui.value("agent-conversation-id", "saved-2")
            ui.control("agent-permission-choice-1")
            assert len(resumes()) == before, "Reopening active work resumed a second backend"
            assert len(prompts()) == 1, "Reopening active work sent another prompt"
            ui.click("agent-permission-choice-1")
            ui.control("agent-idle")
            (project / "agent.py").chmod(0o700)
            ui.click("agent-persistence")
            ui.click("agent-persist-off")
            ui.control("agent-persistence:off")
            ui.click("agent-new-chat")
            ui.wait(lambda: not references(), "New chat did not clear the old reference")
        before = len(resumes())
        with session("new") as ui:
            ui.command("Agent: Chat")
            ui.control("agent-composer")
            ui.click("agent-settings")
            ui.control("agent-reopen-last-conversation")
            assert len(resumes()) == before, "New chat unexpectedly reopened the old conversation"
        assert len(prompts()) == 1, "Reopening sent an inference request"
        print(
            f"{provider}: history restore, idle/active reconnect, unavailable executable and New chat passed.",
            flush=True,
        )


for provider, executable in [
    ("Codex", "agent-codex-executable"),
    ("Claude", "agent-claude-executable"),
]:
    run(provider, executable)
