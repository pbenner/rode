#!/usr/bin/env python3
"""Select file-only access through native controls; exercise its host-owned tools."""

import json
import os
import re
import shutil
import subprocess
import time
from pathlib import Path

os.environ["RODE_UI_ARTIFACTS"] = str(
    Path(__file__).resolve().parent.parent / "target/agent-file-only-ui"
)
from ui_harness import (
    ARTIFACTS,
    BINARY,
    ROOT,
    NativeUI,
    close_window,
    decode_ron_string,
    fixture_directory,
    fixture_environment,
    focus_window,
    key,
    read_json_lines,
    screenshot,
    text,
    wait_for_project,
    wait_for_window,
)


def wait(check, message):
    until = time.monotonic() + 15
    while time.monotonic() < until:
        if check():
            return
        time.sleep(0.05)
    raise AssertionError(message)


def preferences(path):
    if not path.exists():
        return {}
    match = re.search(r'"agent_preferences"\s*:\s*("(?:\\.|[^"\\])*")', path.read_text())
    if not match:
        return {}
    saved = json.loads(decode_ron_string(match[1]))
    return next(iter(saved.values()), {})


with fixture_directory(prefix="rode-agent-files-ui-") as base:
    root = base / "project"
    root.mkdir()
    shutil.copy2(ROOT / "tests/fixtures/file_only_agent.py", root / "agent.py")
    (root / "agent.py").chmod(0o755)
    (root / "file-tool-steps.json").write_text(
        json.dumps(
            [
                {
                    "params": {
                        "tool": "rode_write_file",
                        "arguments": {
                            "path": "ui-created.txt",
                            "text": "Native file-only edit.\n",
                            "revision": None,
                        },
                    }
                },
                {"params": {"tool": "exec_command", "arguments": {"cmd": "touch forbidden"}}},
            ]
        )
    )
    environment = fixture_environment(
        base,
        XDG_CONFIG_HOME=str(base / "config"),
        XDG_DATA_HOME=str(base / "data"),
        RODE_SESSION_DIR=str(base / "runtime"),
        RODE_UI_TEST_STATE=str(base / "ui-state.json"),
    )
    saved = base / "data/rode/app.ron"
    log_path = ARTIFACTS / "file-only.log"
    with log_path.open("w") as log:
        process = subprocess.Popen(
            [str(BINARY), "--sandbox", "--theme", "carbon", str(root)],
            env=environment,
            stdout=log,
            stderr=log,
        )
        window = None
        try:
            window = wait_for_window(process, log_path)
            wait_for_project(window, process, log_path, root)
            focus_window(window)
            ui = NativeUI(window, process, log_path, base / "ui-state.json", root)
            key("a", ("Control_L", "Shift_L"))

            def control(name):
                ui.click(name)

            control("agent-settings")
            control("agent-codex-executable")
            key("a", ("Control_L",))
            text("./agent.py")
            wait(
                lambda: preferences(saved).get("codex") == "./agent.py",
                "Agent executable was not saved",
            )
            control("agent-settings")
            sandboxed = "[Sandbox]" in subprocess.check_output(
                ["xwininfo", "-id", hex(window)], text=True
            )
            control("Access: Project sandbox" if sandboxed else "Access: Project access")
            control("agent-access-Edit project files only")
            wait(
                lambda: preferences(saved).get("access") == "files_only",
                "File-only mode was not saved",
            )
            control("Access: Edit project files only")
            screenshot(window, "file-only-permissions.png")
            key("Escape")
            assert all(
                call.get("method") in ("initialize", "initialized", "account/read", "model/list")
                for call in read_json_lines(root / "file-agent-rpc.jsonl")
            ), "Selecting access started a conversation"
            ui.click("agent-composer")
            ui.fill("agent-composer", "Edit project files without commands.")
            key("Return")
            wait(
                (root / "ui-created.txt").exists, "Native file tool did not create the project file"
            )

            def declined():
                path = root / "file-agent-rpc.jsonl"
                if not path.exists():
                    return False
                return any(
                    call.get("id") == 101 and call.get("result", {}).get("success") is False
                    for call in read_json_lines(path)
                )

            wait(declined, "The execution tool request was not declined")
            assert not (root / "forbidden").exists()
            assert (root / "ui-created.txt").read_text() == "Native file-only edit.\n"
            screenshot(window, "file-only-complete.png")
            ui.resize(760, 900)
            screenshot(window, "file-only-compact.png")
            close_window(window, process)
        except Exception:
            if window and process.poll() is None:
                screenshot(window, "failure.png")
            raise
        finally:
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
print("Native file-only selection, saved access, project edits and command denial passed.")
