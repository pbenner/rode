#!/usr/bin/env python3
"""Exercise saved opacity and native ARGB surfaces without requiring a compositor."""

import ctypes as c
import hashlib
import os
import subprocess
from pathlib import Path

os.environ["RODE_UI_ARTIFACTS"] = str(
    Path(__file__).resolve().parent.parent / "target/transparency-ui"
)
from ui_fixture import capture_failure, native_session
from ui_harness import (
    BINARY,
    display,
    fixture_directory,
    fixture_environment,
    focus_window,
    key,
    read_preferences,
    screenshot,
    theme,
    x11,
)

x11.XGetImage.argtypes = [
    c.c_void_p,
    c.c_ulong,
    c.c_int,
    c.c_int,
    c.c_uint,
    c.c_uint,
    c.c_ulong,
    c.c_int,
]
x11.XGetImage.restype = c.c_void_p
x11.XGetPixel.argtypes = [c.c_void_p, c.c_int, c.c_int]
x11.XGetPixel.restype = c.c_ulong
x11.XDestroyImage.argtypes = [c.c_void_p]


def alpha(ui, pane, *, content=False):
    state = ui.layout()
    rect = next(button["rect"] for button in state["buttons"] if button["name"] == pane)
    scale = state["pixels_per_point"]
    # The shared pane's left padding lies outside widget clips and inside its
    # focus trim. Form fields can legitimately cover the entire content width.
    x = rect[2] - 16 if content else rect[0] - 6
    x, y = round(x * scale), round((rect[1] + rect[3]) / 2 * scale)
    image = x11.XGetImage(display, ui.window, x, y, 1, 1, c.c_ulong(-1), 2)
    assert image, "Cannot read the fixture window's native ARGB buffer"
    try:
        return (x11.XGetPixel(image, 0, 0) >> 24) & 255
    finally:
        x11.XDestroyImage(image)


def expect_alpha(ui, pane, expected):
    # XGetImage cannot reliably read pixels hidden beneath another native
    # window when the server is running without a compositing manager.
    focus_window(ui.window)
    observed = None

    def matches():
        nonlocal observed
        observed = alpha(ui, pane)
        return abs(observed - expected) <= 2

    try:
        ui.wait(matches, f"{pane} did not render native alpha {expected}")
    except AssertionError as error:
        capture_failure(
            pane + "-alpha",
            ui.process,
            ui.window,
            files=((ui.state_path, ".json"), (ui.log_path, ".log")),
            observations=(("native-alpha", lambda: observed),),
        )
        raise AssertionError(f"{pane}: expected alpha {expected}, observed {observed}") from error


def transparency_menu(ui):
    ui.click("appearance-menu")
    ui.click("submenu:Window transparency")
    ui.control("background-opacity")


def set_opacity(ui, preferences, percent):
    previous = round(float(read_preferences(preferences).get("background_opacity", "1")) * 100)
    transparency_menu(ui)
    ui.hint("Background opacity")
    for _ in range(abs(previous - percent)):
        key("Left" if percent < previous else "Right")
    ui.wait(
        lambda: (
            float(read_preferences(preferences).get("background_opacity", "nan")) == percent / 100
        ),
        f"Opacity {percent}% was not saved while the application was running",
    )
    key("Escape")
    key("Escape")
    ui.absent("background-opacity")


with fixture_directory(prefix="rode-transparency-") as base:
    root = base / "project"
    root.mkdir()
    source = root / "main.txt"
    source.write_text("original\n")
    environment = fixture_environment(base)
    subprocess.run(["git", "init", "-q", str(root)], env=environment, check=True, timeout=10)
    preferences = Path(environment["XDG_DATA_HOME"]) / "rode/app.ron"
    args = [str(BINARY), "--theme", "carbon", str(source)]
    with native_session(args, environment, root, "opacity") as ui:
        ui.document(source)
        expect_alpha(ui, "pane-Editor", 255)
        set_opacity(ui, preferences, 85)
        expect_alpha(ui, "pane-Editor", 217)
        theme("Atelier Light", ui=ui)
        expect_alpha(ui, "pane-Editor", 217)
        theme("carbon", ui=ui)
        tab = "editor-tab:" + hashlib.sha256(str(source).encode()).hexdigest()
        ui.click(tab, mouse_button=3)
        ui.click("editor-tab-detach")
        child = ui.child_window("RODE · Editor 1")
        child.document(source)
        expect_alpha(child, "pane-Editor", 217)
        child.click("editor-window-reattach")
        ui.document(source)
        ui.click("workspace-tab:Git")
        ui.click("workspace-detach-tab:Git")
        child = ui.child_window("RODE · Git")
        expect_alpha(child, "pane-Tools", 217)
        # Existing windows must repaint without being closed or reconstructed.
        set_opacity(ui, preferences, 60)
        expect_alpha(child, "pane-Tools", 153)
        set_opacity(ui, preferences, 85)
        expect_alpha(child, "pane-Tools", 217)
        child.hint("Reattach")
        key("Return")
        ui.control("workspace-tab:Git")
        ui.click("workspace-tab:Terminal")
        terminal = ui.terminal_input(focused=False)
        ui.wait(
            lambda: 217 <= alpha(ui, terminal, content=True) < 255,
            "The default terminal background stayed opaque",
        )
        ui.command("Navigation: Focus editor")
        screenshot(ui.window, "translucent.png")
        assert source.read_text() == "original\n"
    with native_session(args, environment, root, "restored") as ui:
        ui.document(source)
        expect_alpha(ui, "pane-Editor", 217)
        transparency_menu(ui)
        ui.click("background-opacity-reset")
        key("Escape")
        ui.absent("background-opacity")
        expect_alpha(ui, "pane-Editor", 255)
        ui.wait(
            lambda: read_preferences(preferences).get("background_opacity") == "1",
            "Opaque reset was not saved",
        )
        print(
            "Opacity: native alpha, theme changes, live detached windows, terminal, restart and reset passed."
        )
