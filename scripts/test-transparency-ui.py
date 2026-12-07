#!/usr/bin/env python3
"""Exercise saved opacity and native ARGB surfaces without requiring a compositor."""

import ctypes as c
import hashlib
import json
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


def pixel(ui, x, y):
    image = x11.XGetImage(display, ui.window, x, y, 1, 1, c.c_ulong(-1), 2)
    assert image, "Cannot read the fixture window's native ARGB buffer"
    try:
        return x11.XGetPixel(image, 0, 0)
    finally:
        x11.XDestroyImage(image)


def alpha(ui, pane, *, content=False):
    state = ui.layout()
    rect = next(button["rect"] for button in state["buttons"] if button["name"] == pane)
    scale = state["pixels_per_point"]
    # The shared pane's left padding lies outside widget clips and inside its
    # focus trim. Form fields can legitimately cover the entire content width.
    x = rect[2] - 16 if content else rect[0] - 6
    return (pixel(ui, round(x * scale), round((rect[1] + rect[3]) / 2 * scale)) >> 24) & 255


def menu_gray(ui):
    state = ui.layout()
    rows = [
        button["rect"]
        for button in state["buttons"]
        if button["name"].startswith("interface-theme:")
    ]
    # Sample the menu beside a visible row, independent of theme ordering.
    rect = rows[len(rows) // 2]
    scale = state["pixels_per_point"]
    value = pixel(ui, round((rect[0] - 4) * scale), round((rect[1] + rect[3]) / 2 * scale))
    return (value >> 16) & 255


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


def set_opacity(ui, preferences, percent, *, popup=False, close=True, open_menu=True):
    setting = "popup_opacity" if popup else "background_opacity"
    label = "Menus and popups" if popup else "Background opacity"
    previous = round(float(read_preferences(preferences).get(setting, "1")) * 100)
    if open_menu:
        transparency_menu(ui)
    ui.hint(label)
    for _ in range(abs(previous - percent)):
        key("Left" if percent < previous else "Right")
    ui.wait(
        lambda: float(read_preferences(preferences).get(setting, "nan")) == percent / 100,
        f"Opacity {percent}% was not saved while the application was running",
    )
    if close:
        key("Escape")
        key("Escape")
        ui.absent("background-opacity")


with fixture_directory(prefix="rode-transparency-") as base:
    root = base / "project"
    root.mkdir()
    source = root / "main.txt"
    source.write_text("original\n")
    environment = fixture_environment(base)
    theme_directory = Path(environment["XDG_CONFIG_HOME"]) / "rode/themes"
    theme_directory.mkdir(parents=True)
    (theme_directory / "opacity.json").write_text(
        json.dumps(
            {
                "name": "Opacity contrast",
                "base": "carbon",
                "colors": {"background": "#c0c0c0", "panel": "#202020"},
            }
        )
    )
    subprocess.run(["git", "init", "-q", str(root)], env=environment, check=True, timeout=10)
    preferences = Path(environment["XDG_DATA_HOME"]) / "rode/app.ron"
    # This scenario starts from explicit opaque preferences. Fresh-install
    # appearance defaults are checked separately from native alpha/reset behavior.
    preferences.parent.mkdir(parents=True, exist_ok=True)
    preferences.write_text(
        json.dumps(
            {
                "background_opacity": "1",
                "popup_opacity": "1",
                "background_image_enabled": "false",
            }
        )
    )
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
        # A menu must reveal editor content even when the native window itself
        # is opaque. Measure a stable open parent menu, avoiding opening fades.
        theme("Opacity contrast", ui=ui)
        transparency_menu(ui)
        ui.wait(lambda: menu_gray(ui) == 32, "The opaque menu was not painted")
        set_opacity(ui, preferences, 50, popup=True, close=False, open_menu=False)
        ui.wait(
            lambda: 52 < menu_gray(ui) < 190,
            "The menu did not reveal the light editor behind its dark background",
        )
        screenshot(ui.window, "translucent-menus.png")
        assert read_preferences(preferences)["background_opacity"] == "1"
        set_opacity(ui, preferences, 85, close=False, open_menu=False)
        ui.click("background-opacity-reset")
        key("Escape")
        ui.absent("background-opacity")
        expect_alpha(ui, "pane-Editor", 255)
        ui.wait(
            lambda: all(
                read_preferences(preferences).get(setting) == "1"
                for setting in ("background_opacity", "popup_opacity")
            ),
            "Opaque reset did not save both appearance settings",
        )
        transparency_menu(ui)
        ui.wait(lambda: menu_gray(ui) == 32, "Reset did not restore the opaque menu fill")
        key("Escape")
        key("Escape")
        ui.absent("background-opacity")
        print(
            "Opacity: native alpha, theme changes, live detached windows, terminal, restart/reset and translucent menus passed."
        )
