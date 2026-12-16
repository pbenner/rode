#!/usr/bin/env python3
"""Observe automatic SSH prompts with hidden tools, Enter submission and cancellation."""

import hashlib
import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/ssh-auth-ui")
from fixture_support import write_python_launcher
from ui_fixture import capture_failure
from ui_harness import (
    ARTIFACTS,
    BINARY,
    NativeUI,
    close_window,
    fixture_directory,
    fixture_environment,
    focus_window,
    screenshot,
    stop_process,
    text,
    wait_for_window,
)

with fixture_directory(prefix="rode-ssh-auth-ui-") as base:
    project = base / "project"
    project.mkdir()
    secret = "private-ssh-ui-response"
    accepted = base / "accepted"
    program = base / "ssh-client"
    # Real broker/askpass IPC, with no external host or reusable login credential.
    write_python_launcher(
        program,
        f"""import hashlib, pathlib, subprocess, sys
assert sys.argv[1] == '--ssh-client-master'
answer = subprocess.check_output([{str(BINARY)!r}, '--ssh-askpass', 'Password for fixture host: '])
assert hashlib.sha256(answer).hexdigest() == {hashlib.sha256(secret.encode()).hexdigest()!r}
pathlib.Path({str(accepted)!r}).touch()
subprocess.run([{str(BINARY)!r}, '--ssh-askpass', 'One-time code: '], capture_output=True)
""",
    )
    environment = fixture_environment(base, RODE_TEST_SSH_CLIENT=str(program))
    state = Path(environment["RODE_UI_TEST_STATE"])
    log_path = ARTIFACTS / "password.log"
    window = None
    with log_path.open("w") as log:
        process = subprocess.Popen(
            [str(BINARY), "--ssh", "password.example.invalid", "--remote-path", str(project)],
            cwd=project,
            env=environment,
            stdout=log,
            stderr=log,
        )
        try:
            window = wait_for_window(process, log_path)
            focus_window(window)
            ui = NativeUI(window, process, log_path, state, project)
            ui.control("ssh-auth-response", focused=True)
            ui.absent("pane-Terminal")
            screenshot(window, "password-dialog.png")
            before = ui.layout()["pass"]
            text(secret)
            ui.control("ssh-auth-response", focused=True, changed_after=before)
            ui.press("ssh-auth-response", "Return")
            ui.wait(accepted.exists, "SSH did not receive the complete response")
            ui.control("ssh-auth-response", focused=True)
            ui.click("ssh-auth-cancel")
            ui.absent("ssh-auth-form")
            ui.value("status-connection-value", "LOCAL")
            close_window(window, process)
        except BaseException:
            capture_failure(
                "password", process, window, files=((state, ".json"), (log_path, ".log"))
            )
            raise
        finally:
            stop_process(process)
    for path in [state, log_path, base / "data/rode/app.ron"]:
        if path.exists():
            assert secret not in path.read_text(), f"SSH response leaked into {path.name}"

print(
    "SSH: automatic masked prompt, hidden tools, complete Enter submission and cancellation passed."
)
