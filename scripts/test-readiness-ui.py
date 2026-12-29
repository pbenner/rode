#!/usr/bin/env python3
"""Exercise native input acknowledgements while GUI frames are deliberately delayed."""

import ctypes as c
import os
import signal
import subprocess
import threading
from pathlib import Path
from unittest.mock import patch

os.environ["RODE_UI_ARTIFACTS"] = str(
    Path(__file__).resolve().parent.parent / "target/readiness-ui"
)
import ui_harness
from ui_harness import (
    ARTIFACTS,
    BINARY,
    NativeUI,
    close_window,
    fixture_directory,
    fixture_environment,
    focus_request,
    focus_window,
    key,
    screenshot,
    stop_process,
    text,
    wait_for_project,
    wait_for_window,
)


def palette_focus_loss(ui, *, phase):
    """Lose native focus during query entry, hover acknowledgement or submission."""
    assert phase in ("query", "hover", "submit"), phase
    observe = ui_harness.wait_for_button
    move = ui_harness.move_pointer
    lost_focus = False
    blocker = None
    boundary = "command-match:Save file" if phase == "submit" else "command-palette-input"

    def lose_focus():
        nonlocal lost_focus, blocker
        lost_focus = True
        root = ui_harness.x11.XDefaultRootWindow(ui_harness.display)
        target = root
        if phase == "hover":
            # Another mapped window takes both focus and pointer delivery.
            # Root focus alone can leave mouse hover working underneath it.
            x11 = ui_harness.x11
            x11.XCreateSimpleWindow.argtypes = [
                c.c_void_p,
                c.c_ulong,
                c.c_int,
                c.c_int,
                c.c_uint,
                c.c_uint,
                c.c_uint,
                c.c_ulong,
                c.c_ulong,
            ]
            x11.XCreateSimpleWindow.restype = c.c_ulong
            x11.XMapWindow.argtypes = [c.c_void_p, c.c_ulong]
            x11.XDestroyWindow.argtypes = [c.c_void_p, c.c_ulong]
            x, y, width, height = ui_harness.window_geometry(ui.window)
            blocker = x11.XCreateSimpleWindow(
                ui_harness.display, root, x, y, width, height, 0, 0, 0
            )
            assert blocker, "Could not create the native focus blocker"
            x11.XMapWindow(ui_harness.display, blocker)
            target = blocker
        assert focus_request(target), "Could not take native focus away from the fixture"
        ui.layout(
            lambda state: (
                state.get("focused") is False and (phase != "hover" or state.get("pointer") is None)
            ),
            "Fixture did not acknowledge losing native focus",
        )

    def control(*args, **kwargs):
        point = observe(*args, **kwargs)
        if phase != "hover" and args[4] == boundary and not lost_focus:
            lose_focus()
        return point

    def motion(*args):
        move(*args)
        if phase == "hover" and not lost_focus:
            lose_focus()

    try:
        with (
            patch("ui_harness.wait_for_button", side_effect=control),
            patch("ui_harness.move_pointer", side_effect=motion),
        ):
            ui.command("Save file", keyboard=phase == "submit")
    finally:
        if blocker:
            ui_harness.x11.XDestroyWindow(ui_harness.display, blocker)
            ui_harness.x11.XSync(ui_harness.display, 0)
    assert lost_focus, "The palette focus-loss regression was not exercised"
    ui.control("source-editor-saved")


def run(*, theme=None):
    with fixture_directory(prefix="rode-readiness-ui-") as directory:
        base = Path(directory)
        project = base / "project"
        project.mkdir()
        first = project / "first.txt"
        first.write_text("initial\n")
        (project / "second.txt").write_text("other\n")
        state = ARTIFACTS / "state.json"
        environment = fixture_environment(
            base,
            XDG_CONFIG_HOME=str(base / "config"),
            XDG_DATA_HOME=str(base / "data"),
            RODE_UI_TEST_STATE=str(state),
        )
        label = theme or "default"
        log_path = ARTIFACTS / (label + ".log")
        with log_path.open("w") as log:
            process = subprocess.Popen(
                [str(BINARY), str(project), *(["--theme", theme] if theme else [])],
                env=environment,
                stdout=log,
                stderr=log,
            )
            # pidfds ensure a terminated fixture's PID can never target another process.
            try:
                pidfd = os.pidfd_open(process.pid)
            except OSError:
                stop_process(process)
                raise
            stopping = threading.Event()
            pauses = []
            controller_errors = []

            def send(kind):
                try:
                    signal.pidfd_send_signal(pidfd, kind)
                    return True
                except ProcessLookupError:
                    return False

            def delay_frames():
                try:
                    while not stopping.wait(0.15):
                        if not send(signal.SIGSTOP):
                            break
                        pauses.append(True)
                        stopping.wait(0.25)
                        send(signal.SIGCONT)
                except BaseException as error:
                    controller_errors.append(error)
                finally:
                    send(signal.SIGCONT)

            controller = threading.Thread(target=delay_frames)
            window = None
            try:
                window = wait_for_window(process, log_path)
                wait_for_project(window, process, log_path, project)
                focus_window(window)
                ui = NativeUI(window, process, log_path, state, project)
                # Exercise the real translucent defaults as well as an explicit
                # light/opaque appearance; neither should change input semantics.
                if theme:
                    ui.restore_opaque_backgrounds()
                controller.start()
                ui.open_file("first.txt")
                ui.control("source-editor", focused=True)
                before = ui.layout()["pass"]
                key("End", ("Control_L",))
                text("first line\nsecond line\n")
                ui.source("initial\nfirst line\nsecond line\n", changed_after=before)
                text("paced input\n", per_key=True)
                expected = "initial\nfirst line\nsecond line\npaced input\n"
                ui.source(expected, changed_after=before)
                # The final Enter above belongs to the editor, never the new palette.
                ui.open_file("second.txt")
                ui.source("other\n")
                ui.open_file("first.txt")
                ui.source(expected)
                key("s", ("Control_L",))
                ui.control("source-editor-saved")
                assert first.read_text() == expected
                stopping.set()
                controller.join(timeout=2)
                assert not controller.is_alive(), "Frame-delay controller did not stop"
                assert not controller_errors, controller_errors
                assert pauses, "No delayed frames were exercised"
                for phase in ("query", "hover", "submit"):
                    ui.focus_control("source-editor")
                    key("End", ("Control_L",))
                    text("focus handoff\n")
                    expected += "focus handoff\n"
                    ui.source(expected)
                    palette_focus_loss(ui, phase=phase)
                    assert first.read_text() == expected
                close_window(window, process)
                print(
                    f"{len(pauses)} controlled GUI pauses preserve complete paths, multiline edits and modal input order; palette query, hover and keyboard submission recover native focus."
                )
            except Exception:
                if window is not None and process.poll() is None:
                    screenshot(window, label + "-failure.png")
                raise
            finally:
                stopping.set()
                if controller.ident is not None:
                    controller.join(timeout=2)
                send(signal.SIGCONT)
                stop_process(process)
                os.close(pidfd)


if __name__ == "__main__":
    run()
    run(theme="atelier-light")
