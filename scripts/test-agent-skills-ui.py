#!/usr/bin/env python3
"""Exercise backend skill discovery and draft insertion without model inference."""

import hashlib
import json
import os
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/agent-skills-ui")
from ui_fixture import native_session, project_args
from ui_harness import (
    fixture_directory,
    fixture_environment,
    key,
    read_json_lines,
    screenshot,
    text,
)

remote = os.environ.get("RODE_AGENT_SKILLS_UI_REMOTE") == "1"


def draft(ui, value):
    ui.control("agent-composer-value:" + hashlib.sha256(value.encode()).hexdigest())


def prompts(calls):
    return [
        call
        for call in read_json_lines(calls)
        if call.get("method") in ("turn/start", "session/prompt")
    ]


def menu_layout(ui, prefix, codex):
    controls = {control["name"]: control["rect"] for control in ui.layout()["buttons"]}
    search = controls["agent-skills-search"]
    header = controls["agent-skills-header"]
    footer = controls["agent-skills-footer"]
    assert abs(header[0] - search[0]) <= 1, "The menu heading is not aligned with Search"
    assert abs(footer[0] - search[0]) <= 1, "The menu footer is not aligned with Search"
    if codex:
        refresh = controls["agent-skills-refresh"]
        assert abs(refresh[2] - search[2]) <= 1, "Refresh is not aligned to the trailing edge"
        assert abs((refresh[3] - refresh[1]) - (search[3] - search[1])) <= 2
    scope_edges = []
    for name in ("speckit-clarify", "review", "long-" + "skill-" * 30):
        invocation = prefix + name
        row = controls["agent-skill:" + invocation]
        title = controls["agent-skill-title:" + invocation]
        description = controls["agent-skill-description:" + invocation]
        assert abs(title[0] - description[0]) <= 1, "Skill titles and descriptions are not aligned"
        assert title[3] <= description[1], "A skill title overlaps its description"
        for content in (title, description):
            assert row[0] <= content[0] <= content[2] <= row[2] + 1
            assert row[1] <= content[1] <= content[3] <= row[3] + 1
        if codex:
            scope = controls["agent-skill-scope:" + invocation]
            assert title[2] <= scope[0], "A long skill name overlaps its scope"
            assert scope[2] <= row[2], "A skill scope extends outside its row"
            scope_edges.append(scope[2])
    if scope_edges:
        assert max(scope_edges) - min(scope_edges) <= 1, "Skill scopes are not right-aligned"


for provider, executable in [
    ("Codex", "agent-codex-executable"),
    ("Local", "agent-codex-executable"),
    ("Claude", "agent-claude-executable"),
    ("Acp", "agent-acp-executable"),
]:
    with fixture_directory(prefix="rode-skills-ui-") as base:
        project = base / "project"
        project.mkdir()
        shutil.copy2(ROOT / "tests/fixtures/agent.py", project / "agent.py")
        (project / "agent.py").chmod(0o700)
        codex = provider in ("Codex", "Local")
        catalog = project / ("skills-catalog.json" if codex else "commands-catalog.json")
        catalog.write_text(
            json.dumps(
                [
                    {
                        "name": "speckit-clarify",
                        "description": "Resolve questions in the active specification.",
                        "scope": "repo",
                        "enabled": True,
                        "input": {"hint": "optional focus"},
                    },
                    {
                        "name": "review",
                        "description": "Review the current changes.",
                        "scope": "user",
                        "enabled": True,
                    },
                    {
                        "name": "long-" + "skill-" * 30,
                        "description": "A long description that must stay inside its row. " * 12,
                        "scope": "repo",
                        "enabled": True,
                    },
                    *[
                        {
                            "name": f"extra-skill-{number}",
                            "description": "Additional skills remain available in the scrollable list.",
                            "scope": "user",
                            "enabled": True,
                        }
                        for number in range(8)
                    ],
                ]
            )
        )
        calls = project / "agent-rpc.jsonl"
        with native_session(
            project_args(project, remote=remote),
            fixture_environment(base),
            project,
            provider.lower() + ("-ssh" if remote else ""),
        ) as ui:
            ui.command("Agent: Chat")
            if provider != "Codex":
                ui.click("agent-provider-menu")
                ui.click("agent-provider-" + provider)
            if provider != "Acp":
                ui.click("agent-settings")
            ui.edit(executable, "./agent.py")
            if provider == "Local":
                ui.scroll_to_control("agent-local-model", over=executable)
                ui.edit("agent-local-model", "fixture-local-model")
            ui.click("agent-settings")
            ui.absent(executable)
            ui.click("agent-skills")
            if not codex:
                ui.control("agent-skills-unavailable")
                assert not prompts(calls), "Browsing skills started an ACP conversation"
                ui.press("agent-skills-search", "Escape")
                ui.edit("agent-composer", "hello")
                ui.press("agent-composer", "Return")
                ui.control("agent-idle")
                ui.click("agent-skills")
            prefix = "$" if codex else "/"
            choice = "agent-skill:" + prefix + "speckit-clarify"
            ui.control(choice)
            ui.control("agent-skill:" + prefix + "review")
            count = len(prompts(calls))
            for width in (1380, 640):
                ui.resize(width, 900)
                ui.control(choice)
                ui.control("agent-skill:" + prefix + "long-" + "skill-" * 30)
                menu_layout(ui, prefix, codex)
                screenshot(ui.window, provider.lower() + f"-skills-{width}.png")
            ui.scroll_to_control(
                "agent-skill:" + prefix + "extra-skill-7",
                over="agent-skills-list",
                also_absent=(choice,),
            )
            ui.edit("agent-skills-search", "specification")
            ui.control(choice)
            ui.absent("agent-skill:" + prefix + "review")
            ui.click(choice)
            expected = prefix + "speckit-clarify "
            draft(ui, expected)
            ui.control("agent-composer", focused=True)
            assert len(prompts(calls)) == count, "Choosing a skill sent a prompt"
            ui.edit("agent-composer", "Keep this prompt. ")
            ui.click("agent-skills")
            ui.click(choice)
            draft(ui, "Keep this prompt. " + expected)
            assert len(prompts(calls)) == count, "Inserting into a draft sent a prompt"
            # A pasted marker remains ordinary text; reopening Skills replaces it.
            subprocess.run(
                ["xclip", "-selection", "clipboard"],
                input=prefix,
                text=True,
                check=True,
                timeout=5,
            )
            ui.wait(lambda: ui.clipboard() == prefix, "The paste fixture was not ready")
            ui.click("agent-composer")
            key("a", ("Control_L",))
            key("v", ("Control_L",))
            draft(ui, prefix)
            ui.absent("agent-skills-search")
            ui.control("agent-composer", focused=True)
            ui.click("agent-skills")
            ui.click(choice)
            draft(ui, expected)
            # Typing a prefix opens the same searchable picker, with no doubled marker.
            ui.click("agent-composer")
            key("a", ("Control_L",))
            text(prefix)
            ui.control("agent-skills-search")
            ui.edit("agent-skills-search", "speckit")
            ui.press("agent-skills-search", "Return")
            draft(ui, expected)
            assert len(prompts(calls)) == count, "Enter in the picker sent a prompt"
            if codex:
                # Refresh replaces the backend snapshot without changing the draft.
                catalog.write_text("[]")
                ui.click("agent-skills")
                ui.click("agent-skills-refresh")
                ui.control("agent-skills-empty")
                ui.absent(choice)
                draft(ui, expected)
                options = project / "history-fixture.json"
                options.write_text(json.dumps({"skills_error": -32601}))
                ui.click("agent-skills-refresh")
                ui.control("agent-skills-unsupported")
                options.write_text(json.dumps({"skills_error": -32603}))
                ui.click("agent-skills-refresh")
                ui.control("agent-skills-error")
                ui.absent("agent-skills-unsupported")
                options.write_text("{}")
                catalog.write_text(json.dumps([{"name": "reloaded", "enabled": True}]))
                ui.click("agent-skills-refresh")
                ui.control("agent-skill:$reloaded")
                ui.absent("agent-skills-error")
                assert len(prompts(calls)) == count, "Refreshing skills sent a prompt"
                assert not any(
                    call.get("method") == "thread/start" for call in read_json_lines(calls)
                ), "Codex skill discovery created a conversation"
            key("Escape")
            ui.absent("agent-skills-search")
        print(
            f"{provider}: skills are discoverable and edit drafts without submitting.", flush=True
        )
