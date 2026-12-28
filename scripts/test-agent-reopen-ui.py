#!/usr/bin/env python3
"""Reopen the exact saved chat, reconnect retained work, and respect New chat."""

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
        assert not any(
            call.get("method") in ("turn/start", "session/prompt") for call in calls()
        ), "Reopening sent an inference request"
        print(
            f"{provider}: exact history restore, live reconnect, startup preference and New chat passed.",
            flush=True,
        )


for provider, executable in [
    ("Codex", "agent-codex-executable"),
    ("Claude", "agent-claude-executable"),
]:
    run(provider, executable)
