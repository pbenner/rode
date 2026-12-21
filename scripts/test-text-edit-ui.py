#!/usr/bin/env python3
"""Native text menus share clipboard, selection, focus and undo across application fields."""

import json
import os
import shutil
import subprocess
from pathlib import Path

os.environ["RODE_UI_ARTIFACTS"] = str(
    Path(__file__).resolve().parent.parent / "target/text-edit-ui"
)
from ui_fixture import native_session
from ui_harness import (
    BINARY,
    ROOT,
    fixture_directory,
    fixture_environment,
    key,
    read_json_lines,
    screenshot,
    stop_fixture_agents,
)


def menu(ui, field, action, *, keyboard=False):
    ui.control(field, focused=True)
    if keyboard:
        key("F10", ("Shift_L",))
    else:
        ui.click(field, mouse_button=3)
    ui.control("text-menu-paste")
    if keyboard:
        ui.hint({"select-all": "Select all"}.get(action, action.capitalize()))
        key("Return")
    else:
        ui.click("text-menu-" + action)
    ui.absent("text-menu-paste")
    ui.control(field, focused=True)


with fixture_directory(prefix="rode-text-menu-") as base:
    root = base / "project"
    root.mkdir()
    source = root / "main.txt"
    value = "draft 日本語 🦀\n"
    source.write_text(value)
    environment = fixture_environment(base)
    agent = root / "agent.py"
    shutil.copy2(ROOT / "tests/fixtures/persistent_agent.py", agent)
    agent.chmod(0o755)
    (root / "record-inputs").touch()
    (root / "continue").touch()
    config = base / "data/rode"
    config.mkdir(parents=True)
    profile = json.dumps(["LOCAL", str(root), ""], separators=(",", ":"))
    (config / "app.ron").write_text(
        json.dumps({"agent_preferences": json.dumps({profile: {"codex": "./agent.py"}})})
    )
    subprocess.run(["git", "init", "-q", str(root)], env=environment, check=True, timeout=10)
    try:
        with native_session([str(BINARY), str(source)], environment, root, "menus") as ui:
            ui.document(source)
            ui.copy("source-editor", value)
            ui.click("workspace-tab:Chat")
            ui.click("agent-composer")
            ui.control("agent-composer", focused=True)
            for field in ["agent-composer", "git-commit-message"]:
                if field == "git-commit-message":
                    ui.click("workspace-tab:Git")
                    ui.control(field)
                    # The Git panel can reflow after its first accepted layout.
                    # Focus its observed widget by identity before testing mouse
                    # menus, so an initial field click cannot hit the editor below.
                    ui.hint("Commit message")
                else:
                    ui.click(field)
                menu(ui, field, "paste")
                ui.value(field + "-value", value)
                key("z", ("Control_L",))
                ui.value(field + "-value", "")
                key("z", ("Control_L", "Shift_L"))
                ui.value(field + "-value", value)
                key("a", ("Control_L",))
                menu(ui, field, "copy", keyboard=True)
                ui.wait(lambda: ui.clipboard() == value, "Menu Copy lost the selection")
                menu(ui, field, "cut")
                ui.value(field + "-value", "")
                menu(ui, field, "paste")
                ui.value(field + "-value", value)
                menu(ui, field, "select-all")
                menu(ui, field, "copy")
                ui.wait(lambda: ui.clipboard() == value, "Select all did not select the field")
                ui.click(field, mouse_button=3)
                ui.control("text-menu-paste")
                screenshot(ui.window, field + "-menu.png")
                key("Escape")
                ui.absent("text-menu-paste")
                ui.control(field, focused=True)
            ui.command("Navigation: Focus editor")
            ui.source(value)
            key("a", ("Control_L",))
            menu(ui, "source-editor", "cut")
            ui.source("")
            key("z", ("Control_L",))
            ui.source(value)
            key("z", ("Control_L", "Shift_L"))
            ui.source("")
            key("z", ("Control_L",))
            ui.source(value)
            assert source.read_text() == value
            # Exercise the configured backend once to prove that earlier menu
            # activation did not submit an unnoticed prompt.
            ui.click("workspace-tab:Chat")
            ui.fill("agent-composer", "Verify text-menu activation")
            key("Return")
            ui.control("agent-composer-empty")
            ui.control("agent-idle")
            ui.wait(
                lambda: (root / "work-done").exists(),
                "The text-menu fixture backend did not finish",
            )
            turns = read_json_lines(root / "recorded-inputs.jsonl")
            assert len(turns) == 1, f"Menu activation submitted a prompt: {turns}"
            assert turns[0][0]["text"] == "Verify text-menu activation"
            print(
                "Text menus: prompt/commit copy, cut, paste, undo/redo, selection, keyboard opening and source preservation passed."
            )
    finally:
        stop_fixture_agents(environment, root)
