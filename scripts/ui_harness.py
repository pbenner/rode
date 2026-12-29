#!/usr/bin/env python3
"""Native UI smoke test. Run on a headless X display of at least 1380x900,
e.g. python3 scripts/ui_display.py -- python3 scripts/test-ui.py.

Never use the user's desktop or a visible Xephyr fallback for automated input.

Requires Linux, libX11, libXtst, `xwininfo` (x11-utils), and ImageMagick's `import`.
Uses only Python's standard library. Keyboard events and screenshots target this test's window.
"""

import contextlib
import ctypes as c
import hashlib
import json
import math
import os
import re
import signal
import statistics
import subprocess
import sys
import time
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path

from fixture_events import FileChanges
from fixture_support import (
    decode_ron_string as decode_ron_string,
)
from fixture_support import fixture_artifacts
from fixture_support import (
    fixture_directory as fixture_directory,
)
from fixture_support import (
    fixture_environment as fixture_environment,
)
from fixture_support import (
    read_preferences as read_preferences,
)
from fixture_support import (
    write_python_launcher as write_python_launcher,
)

ROOT = Path(__file__).resolve().parent.parent
BINARY = Path(os.environ.get("RODE_TEST_BINARY", ROOT / "target/debug/rode"))
ARTIFACTS = fixture_artifacts(
    ROOT,
    os.environ.get("RODE_UI_ARTIFACTS", ROOT / "target/ui-smoke"),
    os.environ.get("RODE_CI_RESULTS_DIR"),
)
ARTIFACTS.mkdir(parents=True, exist_ok=True)
os.environ.setdefault("RODE_SESSION_DIR", str(ARTIFACTS / "session-runtime"))

x11 = c.CDLL("libX11.so.6")
xtest = c.CDLL("libXtst.so.6")
x11.XOpenDisplay.restype = c.c_void_p
x11.XOpenDisplay.argtypes = [c.c_char_p]
x11.XStringToKeysym.restype = c.c_ulong
x11.XStringToKeysym.argtypes = [c.c_char_p]
x11.XKeysymToKeycode.restype = c.c_uint
x11.XKeysymToKeycode.argtypes = [c.c_void_p, c.c_ulong]
x11.XSetInputFocus.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_ulong]
x11.XRaiseWindow.argtypes = [c.c_void_p, c.c_ulong]
x11.XFlush.argtypes = [c.c_void_p]
xtest.XTestFakeKeyEvent.argtypes = [c.c_void_p, c.c_uint, c.c_int, c.c_ulong]
xtest.XTestFakeMotionEvent.argtypes = [c.c_void_p, c.c_int, c.c_int, c.c_int, c.c_ulong]
xtest.XTestFakeButtonEvent.argtypes = [c.c_void_p, c.c_uint, c.c_int, c.c_ulong]
display = x11.XOpenDisplay(None)
assert display, (
    'No X display. Use xvfb-run -a -s "-screen 0 1600x1100x24" python3 scripts/test-ui.py'
)


@dataclass
class InputTarget:
    """Read native delivery receipts; effects still require the scenario's assertions.

    Every viewport keeps its own monotonic counters. Retain the latest counters
    from closed children and sum them once, so a focus handoff cannot lose the
    release which completes an input. No key names, text or commands are stored.
    """

    process: object
    log_path: object
    path: Path
    viewports: dict = field(default_factory=dict)
    pending: dict = field(default_factory=dict)

    def counts(self):
        for path in [self.path, *self.path.parent.glob(self.path.name + ".*.json")]:
            try:
                state = json.loads(path.read_text())
            except (FileNotFoundError, json.JSONDecodeError):
                continue
            if state.get("pid") != self.process.pid or not isinstance(state.get("input"), dict):
                continue
            receipt = state["input"]
            if not all(
                type(receipt.get(key)) is int and receipt[key] >= 0
                for key in ("keys", "buttons", "wheels", "presses")
            ):
                raise AssertionError(f"Invalid native input receipt: {path}")
            viewport = state["viewport"]
            previous = self.viewports.get(viewport, dict.fromkeys(receipt, 0))
            self.viewports[viewport] = {
                key: max(previous.get(key, 0), receipt[key])
                for key in ("keys", "buttons", "wheels", "presses")
            }
        return {
            key: sum(view[key] for view in self.viewports.values())
            for key in ("keys", "buttons", "wheels", "presses")
        }

    def wait(self, expected, timeout=20):
        deadline = time.monotonic() + timeout
        with FileChanges(self.path, self.process) as changes:
            while True:
                actual = self.counts()
                if all(actual[key] >= value for key, value in expected.items()):
                    return
                assert_running(self.process, self.log_path)
                if time.monotonic() >= deadline:
                    raise AssertionError(
                        f"Native input was not delivered within {timeout}s: expected {expected}, observed {actual}. Log: {self.log_path}"
                    )
                changes.wait(deadline - time.monotonic())


_input_targets = {}
_window_owners = {}
_delayed_inputs = {}
_FOCUSED_INPUT = object()


def observe_input_target(process, log_path, path, state, window=None):
    """Bind receipts only after observing this process's opt-in native snapshot."""
    if state.get("pid") != process.pid or "input" not in state:
        return
    path = Path(path)
    viewport = state["viewport"]
    suffix = f".{viewport}.json"
    if viewport != "ffffffffffffffff" and path.name.endswith(suffix):
        path = path.with_name(path.name.removesuffix(suffix))
    current = _input_targets.get(process.pid)
    if current is None or current.process is not process:
        _input_targets[process.pid] = InputTarget(process, log_path, path)
    if window is not None:
        _window_owners[window] = process.pid


def input_target(window=None):
    """Resolve an observed window, never an arbitrary process or a stale child."""
    if not _input_targets:
        return None
    if window is None:
        focused, revert = c.c_ulong(), c.c_int()
        x11.XGetInputFocus(display, c.byref(focused), c.byref(revert))
        window = focused.value
    target = _input_targets.get(_window_owners.get(window))
    if target is not None and target.process.poll() is None:
        return target
    return None


def pointer_input_target():
    """Resolve the native window below the pointer after the queued motion."""
    if not _input_targets:
        return None
    root, child = c.c_ulong(), c.c_ulong()
    rx, ry, wx, wy = c.c_int(), c.c_int(), c.c_int(), c.c_int()
    mask = c.c_uint()
    if x11.XQueryPointer(
        display,
        x11.XDefaultRootWindow(display),
        c.byref(root),
        c.byref(child),
        c.byref(rx),
        c.byref(ry),
        c.byref(wx),
        c.byref(wy),
        c.byref(mask),
    ):
        return input_target(child.value)
    return None


@contextlib.contextmanager
def delivered_input(kind, count=1, *, target=_FOCUSED_INPUT):
    """Send once, then await the actual release; an unrelated repaint is insufficient.

    External clients without receipts still require effect acknowledgements in
    their scenarios. Controlled GUI pauses defer receipts until resume.
    """
    if target is _FOCUSED_INPUT:
        target = input_target()
    if target is None:
        yield
        return
    before = target.counts()[kind]
    goal = max(before, target.pending.get(kind, 0)) + count
    yield
    if _delayed_inputs.get(target.process.pid):
        target.pending[kind] = goal
    else:
        target.wait({kind: goal})


def event(name, pressed):
    """Queue one XTest key transition on the explicitly selected isolated display."""
    code = x11.XKeysymToKeycode(display, x11.XStringToKeysym(name.encode()))
    assert code, name
    xtest.XTestFakeKeyEvent(display, code, pressed, 0)


def _key_events(name, modifiers=()):
    """Queue physical transitions without introducing a timing-dependent boundary."""
    for modifier in modifiers:
        event(modifier, 1)
    event(name, 1)
    event(name, 0)
    for modifier in reversed(modifiers):
        event(modifier, 0)


def key(name, modifiers=()):
    """Send one shortcut and await native delivery; callers acknowledge effects."""
    with delivered_input("keys"):
        _key_events(name, modifiers)
        x11.XFlush(display)


def text(value, *, per_key=False):
    """Deliver real key events in order, flushing the whole text as one batch.

    Callers still acknowledge the complete field/buffer value before dependent
    actions. ``per_key`` flushes and acknowledges each character separately;
    neither mode adds a fixed delay.
    """
    specials = {
        " ": ("space", False),
        "\n": ("Return", False),
        "_": ("minus", True),
        ":": ("semicolon", True),
        "'": ("apostrophe", False),
        '"': ("apostrophe", True),
        "(": ("9", True),
        ")": ("0", True),
        "{": ("bracketleft", True),
        "}": ("bracketright", True),
        "+": ("equal", True),
        ".": ("period", False),
        "-": ("minus", False),
        "/": ("slash", False),
        ">": ("period", True),
        "=": ("equal", False),
        "$": ("4", True),
        "#": ("3", True),
        "!": ("1", True),
        "@": ("2", True),
        "[": ("bracketleft", False),
        "]": ("bracketright", False),
        "\\": ("backslash", False),
        "|": ("backslash", True),
        "&": ("7", True),
        ";": ("semicolon", False),
        ",": ("comma", False),
        "%": ("5", True),
        "*": ("8", True),
        "?": ("slash", True),
    }
    if not value:
        return
    if per_key:
        for char in value:
            name, shift = specials.get(char, (char.lower(), char.isupper()))
            key(name, ("Shift_L",) if shift else ())
        return
    with delivered_input("keys", len(value)):
        for char in value:
            name, shift = specials.get(char, (char.lower(), char.isupper()))
            _key_events(name, ("Shift_L",) if shift else ())
        x11.XFlush(display)


def move_pointer(x, y):
    """Move without activating anything, allowing the native hit test to acknowledge the target."""
    xtest.XTestFakeMotionEvent(display, -1, x, y, 0)
    x11.XFlush(display)


def click(x, y, *, button=1, count=1):
    """Send native clicks/wheel gestures as one batch and acknowledge delivery."""
    move_pointer(x, y)
    # A click can focus a different application window. Resolve its actual
    # destination below the pointer rather than borrowing keyboard focus.
    target = pointer_input_target()
    with delivered_input("wheels" if button in (4, 5, 6, 7) else "buttons", count, target=target):
        for _ in range(count):
            xtest.XTestFakeButtonEvent(display, button, 1, 0)
            xtest.XTestFakeButtonEvent(display, button, 0, 0)
        x11.XFlush(display)


def mouse_button(x, y, button, pressed):
    """Observe each end of a held native gesture before sending dependent motion."""
    if button not in (1, 2, 3):
        raise ValueError("Use click() for wheel gestures")
    move_pointer(x, y)
    with delivered_input("presses" if pressed else "buttons", target=pointer_input_target()):
        xtest.XTestFakeButtonEvent(display, button, int(pressed), 0)
        x11.XFlush(display)


def read_json_lines(path):
    """Read complete fixture acknowledgements while a peer may still be appending.

    Ignore only the unterminated final record, including a partial UTF-8 code
    point. Malformed completed records remain errors rather than disappearing.
    """
    try:
        data = Path(path).read_bytes()
    except FileNotFoundError:
        return []
    complete = data[: data.rfind(b"\n") + 1]
    return [json.loads(line) for line in complete.splitlines()]


def window_geometry(window):
    """Return client origin and physical size, including windows moved by a window manager."""
    info = subprocess.check_output(
        ["xwininfo", "-id", hex(window)],
        text=True,
        env=dict(os.environ, LC_ALL="C.UTF-8"),
        timeout=3,
    )
    return tuple(
        int(re.search(rf"{label}:\s*(-?\d+)", info)[1])
        for label in ("Absolute upper-left X", "Absolute upper-left Y", "Width", "Height")
    )


def viewport_state_path(process, log_path, state_path, title, timeout=12):
    """Find this process's snapshot for a named native child window.

    Child viewports publish sibling files so controls from equal-sized windows
    cannot be mistaken for one another. Input remains routed through XTest.
    """
    state_path = Path(state_path)
    deadline = time.monotonic() + timeout
    observed = []
    while time.monotonic() < deadline:
        assert_running(process, log_path)
        observed = []
        for path in sorted(state_path.parent.glob(state_path.name + ".*.json")):
            try:
                state = json.loads(path.read_text())
            except (FileNotFoundError, json.JSONDecodeError):
                continue
            if state.get("pid") == process.pid:
                observed.append(state.get("title"))
                if state.get("title") == title:
                    return path
        time.sleep(0.05)
    raise AssertionError(
        f"No UI snapshot for {title!r} within {timeout}s. Observed: {observed}. Log: {log_path}"
    )


def wait_for_button(
    window,
    process,
    log_path,
    state_path,
    name,
    timeout=20,
    *,
    focused=False,
    native_focused=False,
    changed_after=None,
    after_pass=None,
    hovered=False,
    enabled=True,
    missing_ok=False,
):
    """Wait for a registered control and resolve a usable point in its current bounds.

    RODE_UI_TEST_STATE opts the application into atomic, read-only layout snapshots.
    Input still goes through XTest; metadata cannot activate a control or start work.
    Optional focus/edit revision guards wait for dependent input to be processed,
    including when one busy native frame outlasts several keyboard shortcuts.
    focused observes widget focus even in inactive views. Keyboard delivery can
    also require native_focused so an inactive window cannot acknowledge input.
    after_pass also waits for cursor/selection changes that do not edit the buffer.
    hovered probes bounded interior points and requires the native pointer and hit
    test to acknowledge one before returning. This handles a notification covering
    an input's centre without dismissing it or clicking through an overlay. Follow
    moving controls without retrying any activating input. An observed native focus
    loss restores the window and retires the old pointer acknowledgement.
    enabled=False resolves an explicitly disabled placeholder for negative-input tests.
    missing_ok returns None if a current layout no longer contains the control,
    allowing a scroller to reveal it again after resize reflow.
    """
    if hovered and not enabled:
        raise ValueError("Disabled controls cannot acknowledge hover")
    deadline = time.monotonic() + timeout
    last = "No layout snapshot received"
    pointer = None
    pointer_pass = None
    geometry = None
    candidate = 0
    refocusing = False
    for state in ui_snapshots(process, log_path, state_path, deadline):
        last = repr(state)
        observe_input_target(process, log_path, state_path, state, window)
        if state.get("pid") == process.pid and (after_pass is None or state["pass"] > after_pass):
            if missing_ok and not any(button["name"] == name for button in state["buttons"]):
                return None
            if hovered and state.get("focused") is False:
                if not refocusing:
                    focus_window(window, timeout=max(0.001, deadline - time.monotonic()))
                    refocusing = True
                    pointer = None
                    pointer_pass = None
                    candidate = 0
                continue
            refocusing = False
            if native_focused and state.get("focused") is not True:
                continue
            for button in state["buttons"]:
                if button["name"] != name or (button["enabled"] != enabled and not hovered):
                    continue
                if focused and not button.get("focused", False):
                    continue
                if changed_after is not None and (
                    button.get("changed_pass") is None or button["changed_pass"] <= changed_after
                ):
                    continue
                x, y, width, height = window_geometry(window)
                scale = state["pixels_per_point"]
                # Wait for the resize to be rendered before using its control bounds.
                if any(
                    abs(actual - logical * scale) > 2
                    for actual, logical in zip((width, height), state["size"])
                ):
                    break
                left, top, right, bottom = button["rect"]
                if right > left and bottom > top:
                    current_geometry = (x, y, scale, left, top, right, bottom)
                    if geometry != current_geometry:
                        geometry = current_geometry
                        candidate = 0
                        pointer = None
                    # Prefer the centre, then sample the exposed interior of a
                    # partially covered control. Deduplicate tiny physical targets.
                    points = list(
                        dict.fromkeys(
                            (
                                round(x + (left + (right - left) * horizontal) * scale),
                                round(y + (top + (bottom - top) * vertical) * scale),
                            )
                            for horizontal, vertical in (
                                (0.5, 0.5),
                                (0.25, 0.5),
                                (0.75, 0.5),
                                (0.5, 0.25),
                                (0.5, 0.75),
                                (0.25, 0.25),
                                (0.75, 0.25),
                                (0.25, 0.75),
                                (0.75, 0.75),
                            )
                        )
                    )
                    point = points[candidate]
                    if hovered:
                        if point != pointer:
                            move_pointer(*point)
                            pointer = point
                            pointer_pass = state["pass"]
                        if state["pass"] <= pointer_pass or not button["enabled"]:
                            break
                        # New snapshots acknowledge the actual native motion,
                        # rather than an unrelated repaint after the XTest request.
                        # Older supplied binaries retain the pass/hover guard.
                        pointer_matches = True
                        if "pointer" in state:
                            native = state["pointer"]
                            pointer_matches = native is not None and not any(
                                abs(actual - (origin + logical * scale)) > 1
                                for actual, origin, logical in zip(point, (x, y), native)
                            )
                            if not pointer_matches and state["pass"] <= pointer_pass + 1:
                                break
                        # A queued window-enter event can replace the first
                        # motion after raising a child/parent. Probe another
                        # interior point after a full frame of stale position;
                        # still require native position and hover before clicking.
                        if not pointer_matches or not button.get("hovered", False):
                            if candidate + 1 < len(points):
                                candidate += 1
                                pointer = points[candidate]
                                move_pointer(*pointer)
                                pointer_pass = state["pass"]
                            break
                    return point
    raise AssertionError(
        f"No {'enabled' if enabled else 'disabled'} {name!r} control within {timeout}s. "
        f"Last layout: {last}. Log: {log_path}"
    )


def click_button(window, process, log_path, state_path, name, timeout=20, *, mouse_button=1):
    """Click once after the real control acknowledges hover and input readiness."""
    focus_window(window)
    point = wait_for_button(window, process, log_path, state_path, name, timeout, hovered=True)
    click(*point, button=mouse_button)


def ui_snapshots(process, log_path, state_path, deadline):
    """Observe fresh native feedback, registering before the first snapshot read."""
    with FileChanges(state_path, process) as changes:
        while time.monotonic() < deadline:
            assert_running(process, log_path)
            try:
                state = json.loads(Path(state_path).read_text())
            except (FileNotFoundError, json.JSONDecodeError):
                state = None
            if state is not None:
                yield state
            changes.wait(deadline - time.monotonic())


def wait_for_ui_state(process, log_path, state_path, check, description, timeout=12):
    """Require this process's observable UI condition; wake on snapshot updates."""
    deadline = time.monotonic() + timeout
    last = "No layout snapshot received"
    for state in ui_snapshots(process, log_path, state_path, deadline):
        last = repr(state)
        observe_input_target(process, log_path, state_path, state)
        if state.get("pid") == process.pid and check(state):
            return state
    raise AssertionError(f"{description} within {timeout}s. Last layout: {last}. Log: {log_path}")


def wait_for_effect(check, message, *, timeout=20, process=None, log_path=None):
    """Observe an effect without resending input; allow expected post-exit cleanup checks."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if process is not None:
            assert_running(process, log_path)
        try:
            value = check()
        except FileNotFoundError:
            value = None
        if value:
            return value
        time.sleep(0.05)
    raise AssertionError(message)


class NativeUI:
    """Drive native controls using focus, complete input and document acknowledgements.

    Polling only observes the application; activating actions are sent once via
    XTest. Timeouts report the process log and last accepted layout.
    """

    def __init__(self, window, process, log_path, state_path, project=None):
        self.window = window
        self.process = process
        self.log_path = log_path
        self.state_path = state_path
        self.project_root = Path(project) if project is not None else None

    def layout(self, check=lambda state: True, description="No rendered layout", timeout=12):
        return wait_for_ui_state(
            self.process, self.log_path, self.state_path, check, description, timeout
        )

    def control(self, name, **guards):
        return wait_for_button(
            self.window, self.process, self.log_path, self.state_path, name, **guards
        )

    def focus_control(self, name, **guards):
        """Restore the owning window and require native and widget focus before keys."""
        focus_window(self.window)
        return self.control(name, focused=True, native_focused=True, **guards)

    def child_window(self, title):
        """Resolve one named child of this root driver, never a different process."""
        window = wait_for_window(self.process, self.log_path, title=title)
        state = viewport_state_path(self.process, self.log_path, self.state_path, title)
        return NativeUI(window, self.process, self.log_path, state, self.project_root)

    def click(self, name, *, mouse_button=1):
        # Open project navigation through its real toggle before selecting a
        # hidden tool tab. Actions are still sent once in this owning window.
        if name.startswith("workspace-tab:"):
            names = {button["name"] for button in self.layout()["buttons"]}
            if name not in names and "workspace-sidebar-closed" in names:
                click_button(
                    self.window, self.process, self.log_path, self.state_path, "workspace-sidebar"
                )
        click_button(
            self.window,
            self.process,
            self.log_path,
            self.state_path,
            name,
            mouse_button=mouse_button,
        )

    def project_editor(self):
        """Focus the project editor without changing the sidebar or remembered tool."""
        names = {button["name"] for button in self.layout()["buttons"]}
        if "pane-Editor" not in names:
            self.command("Navigation: Focus editor")
        return self.control("pane-Editor")

    def absent(self, name, after_pass=None):
        return self.layout(
            lambda state: (
                (after_pass is None or state["pass"] > after_pass)
                and all(button["name"] != name for button in state["buttons"])
            ),
            name + " did not close",
        )

    def command(self, value, *, keyboard=False):
        palette_command(
            self.window, self.process, self.log_path, self.state_path, value, keyboard=keyboard
        )

    def restore_opaque_backgrounds(self):
        """Set flat fills through the UI before calibrated color/edge checks.

        Preserve the selected theme and wallpaper. Close only an observed
        remaining parent menu, so Escape cannot leak into the document or PTY.
        """
        self.click("appearance-menu")
        self.click("submenu:Window transparency")
        self.click("background-opacity-reset")
        self.absent("background-opacity")
        if any(
            button["name"] == "submenu:Window transparency" and button["enabled"]
            for button in self.layout()["buttons"]
        ):
            key("Escape")
            self.absent("submenu:Window transparency")

    def pixels(self, filename, control=None, *, timeout=12):
        """Capture painted RGB in observed window/control bounds, including DPI.

        Retry observations during a resize, never input. Read the capture's own
        dimensions so a stale layout cannot silently reinterpret its pixels.
        This does not change the theme, opacity, wallpaper or application state.
        """
        deadline = time.monotonic() + timeout

        def remaining():
            return max(0.001, deadline - time.monotonic())

        def geometry(state):
            bounds = None
            if control is not None:
                bounds = next((b["rect"] for b in state["buttons"] if b["name"] == control), None)
            return state["size"], state["pixels_per_point"], bounds

        def capture():
            state = self.layout(
                lambda state: (
                    control is None or any(button["name"] == control for button in state["buttons"])
                ),
                f"No visible pixel region: {control}",
                timeout=remaining(),
            )
            signature = geometry(state)
            screenshot(self.window, filename, timeout=remaining())
            captured = PixelImage.read(ARTIFACTS / filename, timeout=remaining())
            if signature != geometry(self.layout(timeout=remaining())):
                return None
            scale = state["pixels_per_point"]
            if (captured.width, captured.height) != tuple(
                round(value * scale) for value in state["size"]
            ):
                return None
            if control is not None:
                rect = next(b["rect"] for b in state["buttons"] if b["name"] == control)
                captured = captured.crop([round(value * scale) for value in rect])
            return captured

        return self.wait(
            capture, f"Screenshot geometry disagrees with the layout: {filename}", timeout=timeout
        )

    def wait_pixels(self, filename, control, check, message, *, timeout=12):
        """Await expected painted content, not just layout or input acknowledgement.

        Native snapshots precede GPU presentation. Valid geometry can still
        contain the previous frame or a closing popup. Recapture observations
        until the pixel check passes; never repeat the action that triggered it.
        """
        deadline = time.monotonic() + timeout

        def painted():
            image = self.pixels(filename, control, timeout=max(0.001, deadline - time.monotonic()))
            return image if check(image) else None

        failure = f"{message}. Screenshot: {ARTIFACTS / filename}"
        try:
            return self.wait(painted, failure, timeout=timeout)
        except subprocess.TimeoutExpired as error:
            # Capture and decoding share the observation's remaining budget.
            # Its final attempt can run out mid-command; preserve the unmet UI
            # condition instead of reporting only a tiny subprocess timeout.
            raise AssertionError(
                f"{failure}. Capture timed out: {error}. "
                f"Log: {self.log_path}; layout: {self.state_path}"
            ) from error

    def hint(self, label):
        """Focus one uniquely named visible control using its observed hint code."""
        self.navigate("a")
        state = self.layout(
            lambda state: state.get("keyboard", {}).get("mode") == "hints",
            "Keyboard hints did not appear",
        )
        choices = [entry for entry in state["keyboard"]["hints"] if entry["label"] == label]
        assert len(choices) == 1, (label, choices, state["keyboard"])
        with delayed_input(self.process):
            text(choices[0]["code"])
        return self.layout(
            lambda current: (
                current["pass"] > state["pass"] and current["keyboard"]["mode"] == "idle"
            ),
            "Focus handoff stalled",
        )

    def dismiss(self, name, *, label, also_absent=()):
        """Activate Close once by keyboard and await all dismissed controls in one fresh frame.

        Floating output windows can resize while their first frames settle. A
        focused native widget retains its identity when its pixel position moves.
        Failure to close is an error; never retry input or click the covered UI.
        """
        self.hint(label)
        before = self.layout()["pass"]
        self.press(name, "Return")
        closed = {name, *also_absent}
        return self.layout(
            lambda state: (
                state["pass"] > before
                and all(button["name"] not in closed for button in state["buttons"])
            ),
            f"{label} did not dismiss {', '.join(sorted(closed))}",
        )

    def navigate(self, name, modifiers=(), *, leader="space", leader_modifiers=("Control_L",)):
        """Focus the owned native window, then acknowledge each chord half without clicking."""
        focus_window(self.window)
        before = self.layout()["pass"]
        with delayed_input(self.process):
            key(leader, leader_modifiers)
        self.control("navigation-leader", after_pass=before)
        before = self.layout()["pass"]
        with delayed_input(self.process):
            key(name, modifiers)
        self.absent("navigation-leader", after_pass=before)

    def document(self, path, *, focused=True):
        """Observe the active path and editor focus without changing either."""
        document = Path(path)
        if not document.is_absolute():
            if self.project_root is None:
                raise ValueError("Relative documents require a project path")
            document = self.project_root / document
        self.value("active-document", str(document))
        if focused:
            self.control("source-editor", focused=True)

    def notice(self, value, *, first_line=False):
        """Match the complete notice, or its exact first line when diagnostics follow."""
        self.value("notice-first-line" if first_line else "notice-value", value)

    def value(self, name, value, **guards):
        return self.control(name + ":" + hashlib.sha256(str(value).encode()).hexdigest(), **guards)

    def source(self, value, *, changed_after=None):
        """Wait for complete small-buffer text before the next modal can consume its keys."""
        if len(value.encode()) > 64 * 1024:
            raise ValueError("Source value acknowledgements are limited to 64 KiB")
        digest = hashlib.sha256(value.encode()).hexdigest()
        self.control("source-editor-value:" + digest, focused=True, changed_after=changed_after)

    def dismiss_notice(self):
        if any(button["name"] == "notice-dismiss" for button in self.layout()["buttons"]):
            before = self.layout()["pass"]
            self.click("notice-dismiss")
            self.absent("notice-dismiss", after_pass=before)

    def fill_path(self, value):
        self.fill("file-dialog-path", value)

    def fill(self, name, value):
        """Replace a probe-backed input and wait for its complete value and focus."""
        self.focus_control(name)
        before = self.layout()["pass"]
        key("a", ("Control_L",))
        self.focus_control(name, after_pass=before)
        with delayed_input(self.process):
            text(str(value))
        digest = hashlib.sha256(str(value).encode()).hexdigest()
        self.control(name + "-value:" + digest, focused=True)

    def open_file(self, path, *, expect_error=False):
        if expect_error:
            self.dismiss_notice()
        self.command("Open file by path")
        self.fill_path(path)
        before = self.layout()["pass"]
        key("Return")
        self.absent("file-dialog-path", after_pass=before)
        if expect_error:
            self.control("notice-dismiss")
        else:
            self.document(path, focused=False)

    def resize(self, width, height):
        x11.XResizeWindow.argtypes = [c.c_void_p, c.c_ulong, c.c_uint, c.c_uint]
        before = self.layout()["pass"]
        x11.XResizeWindow(display, self.window, width, height)
        x11.XFlush(display)
        return self.layout(
            lambda state: (
                state["pass"] > before
                and all(
                    abs(actual - logical * state["pixels_per_point"]) <= 2
                    for actual, logical in zip((width, height), state["size"])
                )
            ),
            f"Window did not render at {width} × {height}",
        )

    def move_pointer(self, x, y):
        """Wait for the native pointer at a physical position, including during drags."""
        move_pointer(x, y)

        def arrived(state):
            pointer = state.get("pointer")
            if pointer is None:
                return False
            origin = window_geometry(self.window)[:2]
            return all(
                abs(actual - (offset + logical * state["pixels_per_point"])) <= 1
                for actual, offset, logical in zip((x, y), origin, pointer)
            )

        return self.layout(arrived, f"Native pointer did not reach {(x, y)}")

    def scroll_to_control(self, name, *, over, direction="down", timeout=12, also_absent=()):
        """Reveal a control using directional wheel input over a visible list child.

        The initial anchor supplies a point inside the scroller even after that
        child scrolls away. Recheck the target after every acknowledged wheel
        event and require native hover before returning. If resize reflow hides
        it during that acknowledgement, resume scrolling. Never activate it or
        assume a row count, screen position or delay. also_absent can require
        an earlier row to leave the viewport before acknowledging completion.
        """
        if direction not in ("up", "down"):
            raise ValueError(f"Unknown scroll direction: {direction}")
        deadline = time.monotonic() + timeout

        def visible(state):
            return any(
                button["name"] == name and button["enabled"] for button in state["buttons"]
            ) and not any(button["name"] in also_absent for button in state["buttons"])

        state = self.layout(
            lambda state: not state.get("scrolling", False),
            "Previous scrolling did not settle",
            timeout=max(0.001, deadline - time.monotonic()),
        )
        point = None
        while time.monotonic() < deadline:
            if visible(state):
                focus_window(self.window)
                ready = wait_for_button(
                    self.window,
                    self.process,
                    self.log_path,
                    self.state_path,
                    name,
                    timeout=max(0.001, deadline - time.monotonic()),
                    hovered=True,
                    missing_ok=True,
                )
                if ready is not None:
                    return
                state = self.layout(
                    lambda state: not state.get("scrolling", False),
                    "Scrolling did not settle after the control moved",
                    timeout=max(0.001, deadline - time.monotonic()),
                )
                continue
            if point is None:
                point = self.control(over, timeout=max(0.001, deadline - time.monotonic()))
                focus_window(self.window)
            before = state["pass"]
            click(*point, button=4 if direction == "up" else 5)
            state = self.layout(
                lambda state: state["pass"] > before and not state.get("scrolling", False),
                f"List did not acknowledge scrolling toward {name!r}",
                timeout=max(0.001, deadline - time.monotonic()),
            )
        raise AssertionError(f"Could not scroll to {name!r}. Log: {self.log_path}")

    def button_fill(self, name, reference, artifact, *, filled, right_edge=None, timeout=12):
        """Check real button paint against an idle secondary button in the same frame.

        Theme colours come from the rendered reference, not duplicated RGB
        constants. Require two matching captures after pointer acknowledgement;
        reject captures spanning geometry changes. An idle layout need not
        repaint again. Polling never repeats clicks. Both image tools share the
        observation deadline, so a stalled capture cannot hang the scenario.
        """
        deadline = time.monotonic() + timeout
        before = self.layout()["pass"]
        x, y, _, _ = window_geometry(self.window)
        move_pointer(x + 4, y + 4)
        previous = None
        last = "No matching frame"

        def controls(state):
            buttons = {button["name"]: button for button in state["buttons"]}
            names = [name, reference] + ([right_edge] if right_edge else [])
            if any(key not in buttons for key in names):
                return None
            if any(
                not buttons[key]["enabled"] or buttons[key]["hovered"] for key in [name, reference]
            ):
                return None
            return tuple(tuple(buttons[key]["rect"]) for key in names)

        while time.monotonic() < deadline:
            state = self.layout(
                lambda state: state["pass"] > before and controls(state) is not None,
                f"No idle {name!r} and {reference!r} controls",
                timeout=max(0.001, deadline - time.monotonic()),
            )
            bounds = controls(state)
            scale = state["pixels_per_point"]
            geometry = window_geometry(self.window)
            _, _, width, height = geometry
            signature = (bounds, scale, tuple(state["size"]), geometry)
            if any(
                abs(actual - logical * scale) > 2
                for actual, logical in zip((width, height), state["size"])
            ):
                last = f"Window {geometry} disagrees with layout {state['size']} at scale {scale}"
                previous = None
                continue
            try:
                screenshot(self.window, artifact, timeout=max(0.001, deadline - time.monotonic()))
                raw = subprocess.check_output(
                    ["convert", str(ARTIFACTS / artifact), "-depth", "8", "rgb:-"],
                    timeout=max(0.001, deadline - time.monotonic()),
                )
            except subprocess.TimeoutExpired as error:
                raise AssertionError(
                    f"Button capture timed out: {artifact}. Log: {self.log_path}"
                ) from error
            after = self.layout(timeout=max(0.001, deadline - time.monotonic()))
            if signature != (
                controls(after),
                after["pixels_per_point"],
                tuple(after["size"]),
                window_geometry(self.window),
            ):
                last = "Control or window geometry changed during capture"
                previous = None
                continue
            if right_edge and abs(bounds[0][2] - bounds[2][2]) > 2:
                raise AssertionError(f"{name} is not aligned with {right_edge}: {bounds}")
            contrast = button_fill_contrast(raw, width, height, bounds[0], bounds[1], scale)
            last = f"contrast={contrast:.3f}, bounds={bounds}, scale={scale}, pass={state['pass']}"
            matches = contrast > 0.5 if filled else contrast < 0.35
            if matches and previous == signature:
                return contrast
            previous = signature if matches else None
        raise AssertionError(
            f"{name} did not render {'filled' if filled else 'unfilled'} within {timeout}s. "
            f"Last observation: {last}. Screenshot: {ARTIFACTS / artifact}. Log: {self.log_path}"
        )

    def wait(self, check, message, *, timeout=20):
        """Poll an effect; missing files are transient, other fixture errors remain failures."""
        return wait_for_effect(
            check,
            f"{message}. Log: {self.log_path}; layout: {self.state_path}",
            timeout=timeout,
            process=self.process,
            log_path=self.log_path,
        )

    def edit(self, name, value):
        self.click(name)
        self.focus_control(name)
        before = self.layout()["pass"]
        key("a", ("Control_L",))
        self.focus_control(name, after_pass=before)
        if value:
            text(value)
        else:
            key("BackSpace")
        self.control(name, focused=True, changed_after=before)
        self.copy(name, value)

    def clipboard(self):
        """An absent or not-yet-serving clipboard owner is a pending acknowledgement."""
        try:
            result = subprocess.run(
                ["xclip", "-selection", "clipboard", "-o"],
                capture_output=True,
                text=True,
                timeout=1,
            )
        except subprocess.TimeoutExpired:
            return None
        return result.stdout if result.returncode == 0 else None

    def copy(self, name, expected):
        """Verify the full native field value without publishing document text in metadata."""
        self.focus_control(name)
        before = self.layout()["pass"]
        key("a", ("Control_L",))
        self.focus_control(name, after_pass=before)
        key("c", ("Control_L",))
        self.wait(
            lambda: self.clipboard() == expected, name + " did not contain the complete value"
        )
        self.focus_control(name)
        before = self.layout()["pass"]
        key("End", ("Control_L",))
        self.control(name, focused=True, after_pass=before)

    def press(self, name, key_name, modifiers=()):
        """Send one key to a focused control; callers must acknowledge its actual effect."""
        self.focus_control(name)
        with delayed_input(self.process):
            key(key_name, modifiers)

    def terminal_input(self, *, focused=True):
        """Observe an attached terminal; keyboard-only tests must retain their focus evidence."""
        state = self.layout(
            lambda state: any(
                button["name"].startswith("terminal-input:")
                and button["enabled"]
                and (not focused or button["focused"])
                for button in state["buttons"]
            ),
            "Project terminal did not become ready",
        )
        name = next(
            button["name"]
            for button in state["buttons"]
            if button["name"].startswith("terminal-input:")
            and button["enabled"]
            and (not focused or button["focused"])
        )
        return name

    def paused_debugger(self, runtime_id=None, *, timeout=20):
        """Await healthy desktop replay, even when source navigation hides its panel."""

        def ready(state):
            debugger = state.get("debugger") or {}
            assert not debugger.get("error"), f"Debugger failed: {debugger}"
            return debugger.get("ready") and (
                runtime_id is None or debugger.get("id") == runtime_id
            )

        return self.layout(ready, "Debugger did not replay its paused state", timeout)["debugger"]

    def terminal(self):
        """Select the terminal surface and acknowledge its attached, focused input."""
        self.click("workspace-tab:Terminal")
        name = self.terminal_input(focused=False)
        self.click(name)
        self.control(name, focused=True)
        return name


@contextlib.contextmanager
def delayed_input(process):
    """Queue input while the owned GUI is paused; resume before waiting for its acknowledgement."""
    if os.environ.get("RODE_TEST_SLOW_UI") != "1":
        yield
        return
    descriptor = os.pidfd_open(process.pid)
    failed = True
    try:
        depth = _delayed_inputs.get(process.pid, 0)
        if not depth:
            signal.pidfd_send_signal(descriptor, signal.SIGSTOP)
        _delayed_inputs[process.pid] = depth + 1
        try:
            yield
            failed = False
        finally:
            _delayed_inputs[process.pid] -= 1
            if not _delayed_inputs[process.pid]:
                del _delayed_inputs[process.pid]
                try:
                    signal.pidfd_send_signal(descriptor, signal.SIGCONT)
                except ProcessLookupError:
                    pass
    finally:
        os.close(descriptor)
        if process.pid not in _delayed_inputs:
            target = _input_targets.get(process.pid)
            if target:
                expected, target.pending = target.pending, {}
                if not failed and expected:
                    target.wait(expected)


def palette_command(window, process, log_path, state_path, value, timeout=12, *, keyboard=False):
    """Submit once, after focus and the complete query reach the native palette.

    The exact-match control is registered only after all query characters were
    processed. A matching prefix or a new paint alone cannot acknowledge typing.
    """
    ui = NativeUI(window, process, log_path, state_path)
    focus_window(window)
    with delayed_input(process):
        key("p", ("Control_L", "Shift_L"))
    wait_for_button(window, process, log_path, state_path, "command-palette-input", timeout)
    # A native focus handoff can finish after the palette opens. Widget focus
    # survives that loss, so restore window focus before sending the query and
    # require the application to acknowledge both kinds of focus.
    ui.focus_control("command-palette-input", timeout=timeout)
    with delayed_input(process):
        text(value)
    if keyboard:
        wait_for_button(window, process, log_path, state_path, "command-match:" + value, timeout)
        ui.focus_control("command-palette-input", timeout=timeout)
        key("Return")
    else:
        click_button(window, process, log_path, state_path, "command-match:" + value, timeout)
    wait_for_ui_state(
        process,
        log_path,
        state_path,
        lambda state: all(button["name"] != "command-palette-input" for button in state["buttons"]),
        "Command palette did not close after submitting " + value,
        timeout,
    )


def assert_running(process, log_path):
    """Report early native startup failure with bounded stderr, rather than a bare assert."""
    code = process.poll()
    if code is None:
        return
    path = Path(log_path)
    with path.open("rb") as log:
        log.seek(0, os.SEEK_END)
        log.seek(max(0, log.tell() - 16 * 1024))
        output = log.read().decode("utf-8", errors="replace").strip()
    raise AssertionError(
        f"RODE exited while waiting for the UI (exit code {code}).\n"
        f"Startup log: {path}\n{output or '(no startup output)'}"
    )


def wait_for_window(process, log_path, timeout=20, *, title=None):
    """Wait for a viewable RODE window, not merely its creation in the X tree."""
    deadline = time.monotonic() + timeout
    environment = dict(os.environ, LC_ALL="C.UTF-8")
    states = {}
    while time.monotonic() < deadline:
        assert_running(process, log_path)
        tree = subprocess.check_output(
            ["xwininfo", "-root", "-tree"], text=True, env=environment, timeout=3
        )
        states = {}
        pattern = r'(0x[0-9a-f]+) "' + (re.escape(title) + '"' if title else "RODE")
        for window in re.findall(pattern, tree):
            owner = window_pid(int(window, 16))
            if owner != process.pid:
                states[window] = f"different process: {owner}"
                continue
            attributes = subprocess.run(
                ["xwininfo", "-id", window],
                capture_output=True,
                text=True,
                env=environment,
                timeout=3,
            )
            # A window may disappear between the tree and attribute queries.
            if attributes.returncode:
                states[window] = "disappeared"
                continue
            state = re.search(r"Map State:\s*(\w+)", attributes.stdout)
            states[window] = state[1] if state else "unknown"
            if states[window] == "IsViewable":
                _window_owners[int(window, 16)] = process.pid
                return int(window, 16)
        time.sleep(0.05)
    raise AssertionError(
        f"No viewable {title or 'RODE'} window within {timeout}s. "
        f"Map states: {states}. Startup log: {log_path}"
    )


def window_pid(window):
    """Resolve the native owner so another RODE process cannot satisfy readiness."""
    result = subprocess.run(
        ["xprop", "-id", hex(window), "_NET_WM_PID"],
        capture_output=True,
        text=True,
        env=dict(os.environ, LC_ALL="C.UTF-8"),
        timeout=3,
    )
    match = re.search(r"_NET_WM_PID\([^)]*\)\s*=\s*(\d+)", result.stdout)
    return int(match[1]) if result.returncode == 0 and match else None


def wait_for_project(window, process, log_path, project, timeout=20, *, state_path=None):
    """Observe the actual host guard when available; retain titles for legacy fixtures."""
    if state_path is not None:
        return wait_for_ui_state(
            process,
            log_path,
            state_path,
            lambda state: (
                (state.get("project") or {}).get("root") == str(project)
                and (state.get("project") or {}).get("ready")
            ),
            f"Project {project} was not prepared",
            timeout,
        )
    deadline = time.monotonic() + timeout
    environment = dict(os.environ, LC_ALL="C.UTF-8")
    expected = f"RODE · {Path(project).name}"
    title = ""
    while time.monotonic() < deadline:
        assert_running(process, log_path)
        attributes = subprocess.run(
            ["xwininfo", "-id", hex(window)],
            capture_output=True,
            text=True,
            env=environment,
            timeout=3,
        )
        match = re.search(r'^xwininfo: Window id: \S+ "(.*)"$', attributes.stdout, re.MULTILINE)
        title = match[1] if match and attributes.returncode == 0 else ""
        if title == expected or title.startswith(expected + " ["):
            # SSH names the candidate root before authentication/preparation.
            # Mapping that window is not an acknowledgement of a usable host.
            suffix = title[len(expected) :]
            if "[Opening project]" not in suffix and " · offline]" not in suffix:
                return
        time.sleep(0.05)
    raise AssertionError(
        f"Project {project} was not ready within {timeout}s. Title: {title!r}. Log: {log_path}"
    )


class XError(c.Structure):
    """Xlib error event used to catch windows disappearing between native requests."""

    _fields_ = [
        ("type", c.c_int),
        ("display", c.c_void_p),
        ("resourceid", c.c_ulong),
        ("serial", c.c_ulong),
        ("error_code", c.c_ubyte),
        ("request_code", c.c_ubyte),
        ("minor_code", c.c_ubyte),
    ]


x11.XSetErrorHandler.argtypes = [c.c_void_p]
x11.XSetErrorHandler.restype = c.c_void_p
x11.XSync.argtypes = [c.c_void_p, c.c_int]
x11.XGetInputFocus.argtypes = [c.c_void_p, c.POINTER(c.c_ulong), c.POINTER(c.c_int)]
x11.XDefaultRootWindow.argtypes = [c.c_void_p]
x11.XDefaultRootWindow.restype = c.c_ulong
x11.XQueryPointer.argtypes = [
    c.c_void_p,
    c.c_ulong,
    c.POINTER(c.c_ulong),
    c.POINTER(c.c_ulong),
    c.POINTER(c.c_int),
    c.POINTER(c.c_int),
    c.POINTER(c.c_int),
    c.POINTER(c.c_int),
    c.POINTER(c.c_uint),
]


def focus_request(window):
    """Trap only expected mapping races; Xlib's default handler otherwise exits Python."""
    errors = []

    @c.CFUNCTYPE(c.c_int, c.c_void_p, c.POINTER(XError))
    def on_error(_display, error):
        errors.append(error.contents.error_code)
        return 0

    previous = x11.XSetErrorHandler(c.cast(on_error, c.c_void_p))
    try:
        x11.XRaiseWindow(display, window)
        x11.XSetInputFocus(display, window, 1, 0)
        x11.XSync(display, 0)
        if any(code not in (3, 8) for code in errors):  # BadWindow, BadMatch
            raise AssertionError(f"Unexpected X11 errors focusing {hex(window)}: {errors}")
        if errors:
            return False
        focused, revert = c.c_ulong(), c.c_int()
        x11.XGetInputFocus(display, c.byref(focused), c.byref(revert))
        return focused.value == window
    finally:
        x11.XSetErrorHandler(previous)


def focus_window(window, timeout=20):
    """Raise and focus a mapped window so another fixture view cannot intercept mouse input."""
    deadline = time.monotonic() + timeout
    environment = dict(os.environ, LC_ALL="C.UTF-8")
    state = "unknown"
    while time.monotonic() < deadline:
        attributes = subprocess.run(
            ["xwininfo", "-id", hex(window)],
            capture_output=True,
            text=True,
            env=environment,
            timeout=3,
        )
        mapped = re.search(r"Map State:\s*(\w+)", attributes.stdout)
        state = mapped[1] if attributes.returncode == 0 and mapped else "disappeared"
        if state == "IsViewable" and focus_request(window):
            return
        time.sleep(0.05)
    raise AssertionError(f"Cannot focus RODE window {hex(window)} within {timeout}s: {state}")


def screenshot(window, name, *, timeout=10):
    """Bound lossless capture of the owning window; callers establish readiness."""
    subprocess.run(
        [
            "import",
            "-display",
            os.environ["DISPLAY"],
            "-window",
            hex(window),
            "-define",
            "png:compression-level=1",
            str(ARTIFACTS / name),
        ],
        check=True,
        timeout=timeout,
    )


@dataclass(frozen=True)
class PixelImage:
    """Validated, pixel-aligned RGB capture with its physical window origin."""

    width: int
    height: int
    rgb: bytes
    left: int = 0
    top: int = 0

    def __post_init__(self):
        if self.width <= 0 or self.height <= 0 or len(self.rgb) != self.width * self.height * 3:
            raise AssertionError("Screenshot dimensions disagree with its RGB data")

    @classmethod
    def read(cls, path, *, timeout=5):
        """Decode the actual dimensions and bytes in one bounded ImageMagick call."""
        output = subprocess.check_output(
            [
                "convert",
                str(path),
                "-format",
                "%w %h\n",
                "-write",
                "info:-",
                "-depth",
                "8",
                "rgb:-",
            ],
            timeout=timeout,
        )
        header, rgb = output.split(b"\n", 1)
        width, height = map(int, header.split())
        return cls(width, height, rgb)

    def crop(self, rect):
        """Crop physical bounds; invalid/off-screen regions cannot pass as empty images."""
        left, top, right, bottom = rect
        if not (0 <= left < right <= self.width and 0 <= top < bottom <= self.height):
            raise AssertionError(f"Pixel region is outside the screenshot: {rect}")
        rgb = b"".join(
            self.rgb[(y * self.width + left) * 3 : (y * self.width + right) * 3]
            for y in range(top, bottom)
        )
        return PixelImage(right - left, bottom - top, rgb, self.left + left, self.top + top)

    def at(self, horizontal=0.5, vertical=0.5):
        """Sample a relative position inside this region, independent of pane placement."""
        if not (0 <= horizontal < 1 and 0 <= vertical < 1):
            raise ValueError("Pixel sample fractions must be in [0, 1)")
        offset = (int(vertical * self.height) * self.width + int(horizontal * self.width)) * 3
        return tuple(self.rgb[offset : offset + 3])

    def colors(self):
        """Count aligned RGB pixels; byte-pattern counts can cross pixel boundaries."""
        return Counter(zip(self.rgb[::3], self.rgb[1::3], self.rgb[2::3]))


def theme_color(identity, role):
    """Read an expected asset color, following base assets without duplicating RGBs.

    Intrinsic Rust palette colors have no asset definition; targeted checks of
    those colors supply their explicit reference values instead.
    """
    visited = set()
    while identity not in visited:
        visited.add(identity)
        palette = json.loads((ROOT / "themes" / f"{identity}.json").read_text())
        if color := palette.get("colors", {}).get(role):
            return tuple(bytes.fromhex(color.removeprefix("#")))
        identity = palette["base"]
    raise AssertionError(f"No asset definition for {role} in {sorted(visited)}")


def pane_outline_coverage(raw, width, height, rect, scale):
    """Measure all four rendered edges on a flat panel, including fractional DPI.

    Use the visible top edge as the colour reference and ignore antialiasing
    fringes. Sampling the final image catches later separators and clipping
    hiding an outline that exists in the UI's shape list.
    """
    if width <= 0 or height <= 0 or len(raw) != width * height * 3:
        raise AssertionError("Invalid outline screenshot dimensions")
    if not math.isfinite(scale) or scale <= 0 or not all(math.isfinite(value) for value in rect):
        raise AssertionError("Invalid outline geometry or scale")

    def pixel(x, y):
        offset = (y * width + x) * 3
        return tuple(raw[offset : offset + 3])

    left, top, right, bottom = [value * scale for value in rect]
    if not (0 <= left < right <= width and 0 <= top < bottom <= height):
        raise AssertionError("Outline geometry is outside the screenshot")
    # Ignore only the antialiased corners, not the outer quarters of each edge.
    corner = math.ceil(scale) + 1
    xs = range(math.ceil(left + corner), math.floor(right - corner))
    ys = range(math.ceil(top + corner), math.floor(bottom - corner))
    if not xs or not ys:
        raise AssertionError("Outline is too small for a reliable pixel check")

    def band(start, end, limit):
        return range(max(0, math.floor(start)), min(limit, math.ceil(end)))

    edges = {
        "top": [[pixel(x, y) for y in band(top - 1, top + scale + 1, height)] for x in xs],
        "bottom": [[pixel(x, y) for y in band(bottom - scale - 1, bottom + 1, height)] for x in xs],
        "left": [[pixel(x, y) for x in band(left - 1, left + scale + 1, width)] for y in ys],
        "right": [[pixel(x, y) for x in band(right - scale - 1, right + 1, width)] for y in ys],
    }
    background = pixel(round((left + right) / 2), math.ceil(top + scale + 2))
    candidates = Counter(
        color
        for position in edges["top"]
        for color in position
        if max(abs(a - b) for a, b in zip(color, background)) > 4
    )
    reference = (
        max(
            candidates,
            key=lambda color: (
                max(abs(a - b) for a, b in zip(color, background)),
                candidates[color],
            ),
        )
        if candidates
        else None
    )
    return {
        edge: (
            # Count positions along the edge, so a thick stroke cannot hide a gap.
            sum(
                any(max(abs(a - b) for a, b in zip(color, reference)) <= 2 for color in position)
                for position in positions
            )
            / max(1, len(positions))
            if reference is not None
            else 0
        )
        for edge, positions in edges.items()
    }


def assert_pane_outline(ui, pane, filename):
    """Require a complete focus rectangle over an opaque, flat panel.

    Call restore_opaque_backgrounds before this calibrated pixel comparison.
    """
    last = {}

    def painted():
        name = "pane-outline-" + pane
        state = ui.layout(
            lambda state: any(button["name"] == name for button in state["buttons"]),
            f"{pane} focus outline was not registered",
        )
        rect = next(button["rect"] for button in state["buttons"] if button["name"] == name)
        scale = state["pixels_per_point"]
        image = ui.pixels(filename)
        last.update(pane_outline_coverage(image.rgb, image.width, image.height, rect, scale))
        return all(coverage >= 0.99 for coverage in last.values())

    try:
        wait_for_effect(
            painted, "Incomplete pane focus outline", process=ui.process, log_path=ui.log_path
        )
    except AssertionError as error:
        raise AssertionError(
            f"{pane} focus outline edge coverage: {last}. Screenshot: {filename}"
        ) from error


def button_fill_contrast(raw, width, height, rect, reference, scale):
    """Fraction of a button interior contrasting with an idle reference fill.

    Exclude strokes/focus rings and use the reference's median RGB to ignore
    glyphs and antialiasing. A 12-level per-channel tolerance absorbs minor
    raster differences; requiring most of the target to contrast rejects text
    and outlines masquerading as a selected fill. Invalid captures fail loudly.
    """
    if len(raw) != width * height * 3:
        raise AssertionError("Screenshot dimensions disagree with its RGB data")
    if not math.isfinite(scale) or scale <= 0:
        raise AssertionError(f"Invalid display scale: {scale}")

    def interior(bounds):
        left, top, right, bottom = bounds
        left, top = math.ceil((left + 2) * scale), math.ceil((top + 2) * scale)
        right, bottom = math.floor((right - 2) * scale), math.floor((bottom - 2) * scale)
        if not (0 <= left < right <= width and 0 <= top < bottom <= height):
            raise AssertionError(
                f"Button interior {bounds} at {scale} is outside {width} × {height}"
            )
        return [
            raw[(y * width + x) * 3 : (y * width + x) * 3 + 3]
            for y in range(top, bottom)
            for x in range(left, right)
        ]

    samples = interior(reference)
    background = tuple(
        statistics.median(pixel[channel] for pixel in samples) for channel in range(3)
    )

    def contrasts(pixel):
        return any(abs(actual - expected) > 12 for actual, expected in zip(pixel, background))

    if sum(not contrasts(pixel) for pixel in samples) / len(samples) <= 0.5:
        raise AssertionError("Reference button has no dominant background fill")
    pixels = interior(rect)
    return sum(contrasts(pixel) for pixel in pixels) / len(pixels)


def theme(name, *, ui):
    """Select an exact theme after the complete query is rendered; spelling is case-insensitive."""
    query = "Theme: " + name
    key("p", ("Control_L", "Shift_L"))
    ui.control("command-palette-input", focused=True)
    ui.fill("command-palette-input", query)
    target = "command-match:" + query
    state = ui.layout(
        lambda state: any(
            button["name"].casefold() == target.casefold() and button["enabled"]
            for button in state["buttons"]
        ),
        "Theme did not match the complete query: " + name,
    )
    actual = next(
        button["name"]
        for button in state["buttons"]
        if button["name"].casefold() == target.casefold()
    )
    ui.click(actual)
    ui.absent("command-palette-input")


def saved_theme(directory, expected):
    # Check the actual preference file while the app is still running, before
    # normal exit can invoke its save hook.
    """Wait for an immediate preference-file write while the application remains open."""
    preferences = Path(directory) / "data-home/rode/app.ron"
    deadline = time.monotonic() + 3.0
    while time.monotonic() < deadline:
        if preferences.exists():
            match = re.search(r'"color_theme"\s*:\s*"([^"]+)"', preferences.read_text())
            if match and match[1] == expected:
                return
        time.sleep(0.05)
    raise AssertionError(f"Theme {expected!r} was not saved immediately to {preferences}")


def background(ui, filename, expected, *, control="pane-Editor"):
    """Observe an opaque theme pixel without sleeping before one screenshot.

    Call restore_opaque_backgrounds first when comparing palette colors.
    """
    actual = None

    def matches():
        nonlocal actual
        actual = ui.pixels(filename, control).at(0.95, 0.5)
        return actual == expected

    try:
        ui.wait(matches, f"Theme background did not become {expected}", timeout=10)
    except AssertionError as error:
        raise AssertionError(f"{filename}: background {actual}, expected {expected}") from error


class ClientData(c.Union):
    """ctypes representation of XClientMessageEvent data with native Xlib alignment."""

    _fields_ = [("b", c.c_char * 20), ("s", c.c_short * 10), ("l", c.c_long * 5)]


class ClientMessage(c.Structure):
    """ctypes layout required for a correctly aligned WM_DELETE_WINDOW event."""

    _fields_ = [
        ("type", c.c_int),
        ("serial", c.c_ulong),
        ("send_event", c.c_int),
        ("display", c.c_void_p),
        ("window", c.c_ulong),
        ("message_type", c.c_ulong),
        ("format", c.c_int),
        ("data", ClientData),
    ]


class XEvent(c.Union):
    """Native-size Xlib event union for sending a window-manager close request."""

    _fields_ = [("client", ClientMessage), ("padding", c.c_long * 24)]


x11.XInternAtom.argtypes = [c.c_void_p, c.c_char_p, c.c_int]
x11.XInternAtom.restype = c.c_ulong
x11.XSendEvent.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_long, c.POINTER(XEvent)]


def request_close(window):
    """Ask this window to close through its normal WM protocol, preserving application guards."""
    event = XEvent()
    event.client.type = 33
    event.client.send_event = 1
    event.client.display = display
    event.client.window = window
    event.client.message_type = x11.XInternAtom(display, b"WM_PROTOCOLS", 0)
    event.client.format = 32
    event.client.data.l[0] = x11.XInternAtom(display, b"WM_DELETE_WINDOW", 0)
    x11.XSendEvent(display, window, 0, 0, c.byref(event))
    x11.XFlush(display)


def close_window(window, process):
    """Request normal close and verify successful exit; session persistence remains the app's decision."""
    request_close(window)
    # Each session's explicit Persist setting determines its lifetime. Tests
    # never answer a terminal-policy prompt; source-buffer guards still apply.
    assert process.wait(timeout=15) == 0


def stop_process(process, timeout=5):
    """Reap an owned fixture after failure without retrying UI actions or masking its error."""
    if process.poll() is not None:
        return True
    process.terminate()
    try:
        process.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        process.kill()
        try:
            process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            print(f"Fixture process {process.pid} did not exit after SIGKILL", file=sys.stderr)
            return False
    return True


def stop_fixture_agents(environment, project):
    """End agents owned by this project in an explicitly private fixture service."""
    runtime = environment.get("RODE_SESSION_DIR")
    if not runtime or not Path(runtime).resolve().is_relative_to(Path(project).parent.resolve()):
        raise ValueError("Agent cleanup requires a runtime under the temporary fixture root")
    if not Path(runtime).exists():
        return True

    def request(value):
        reply = subprocess.run(
            [str(BINARY), "--session-service", "request"],
            input=json.dumps(value).encode(),
            env=environment,
            capture_output=True,
            check=True,
            timeout=5,
        )
        return json.loads(reply.stdout)

    try:
        response = request({"action": "agents"})
        if response["kind"] != "agents":
            raise ValueError("Unexpected fixture service reply: " + response["kind"])
        for agent in response["data"]:
            if Path(agent["root"]).resolve() == Path(project).resolve():
                response = request(dict(action="end_agent", id=agent["id"], policy=agent["policy"]))
                if response["kind"] == "error":
                    raise ValueError("Fixture agent did not stop")
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError) as error:
        print(f"Could not end fixture agents: {error}", file=sys.stderr)
        return False
    return True
