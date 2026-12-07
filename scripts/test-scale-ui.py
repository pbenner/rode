#!/usr/bin/env python3
"""Native interface scaling at 1x/2x DPI, independent text size and safe restart.

Run with scripts/ui_display.py --screen 3200x2200x24. The 2x case needs
room for the doubled window; controls use acknowledged native geometry.
"""

import json
import os
from pathlib import Path

os.environ["RODE_UI_ARTIFACTS"] = str(Path(__file__).resolve().parent.parent / "target/scale-ui")
from ui_fixture import native_session
from ui_harness import (
    BINARY,
    assert_pane_outline,
    fixture_directory,
    fixture_environment,
    key,
    mouse_button,
    screenshot,
    text,
)
from ui_harness import (
    read_preferences as preferences,
)


def scale_menu(ui, scale):
    """Open the real View submenu at the current monitor/interface scale."""
    ui.click("menu-view")
    ui.click(f"submenu:Interface scale: {round(scale * 100)}%")


def header_height(ui, filename, dpi, expected=None):
    """Observe presented menu pixels; a layout probe can precede the first swap.

    Only capture is repeated. Scale changes are sent once, and the expected
    boundary still has to appear within a bounded deadline.
    """

    def painted():
        image = ui.pixels(filename)
        pixels = image.crop((3 * dpi, 0, 3 * dpi + 1, min(250, image.height))).rgb
        first = pixels[:3]
        for row in range(3 * dpi, len(pixels) // 3):
            if pixels[3 * row : 3 * row + 3] != first:
                return row if expected is None or abs(row - expected) <= 2 else None
        return None

    return ui.wait(
        painted, f"Menu boundary was not painted at the expected scale: {filename}", timeout=10
    )


with fixture_directory(prefix="rode-scale-ui-") as directory:
    for dpi in (1, 2):
        base = Path(directory) / str(dpi)
        root = base / "project"
        root.mkdir(parents=True)
        source = root / "main.txt"
        source.write_text("Original text\n")
        state_path = base / "ui-state.json"
        environment = fixture_environment(
            base,
            WINIT_UNIX_BACKEND="x11",
            WINIT_X11_SCALE_FACTOR=str(dpi),
            RODE_UI_TEST_STATE=str(state_path),
        )
        saved = base / "data/rode/app.ron"
        # Test zoom steps from explicit starting values; default font/theme
        # changes are exercised by fresh-start tests, not this arithmetic check.
        saved.parent.mkdir(parents=True, exist_ok=True)
        saved.write_text(json.dumps({"font_size": "15", "ui_scale": "1"}))
        # A flat fill lets the pixel check compare every outline edge directly.
        args = [str(BINARY), str(root), "--theme", "carbon"]
        with native_session(args, environment, root, f"dpi-{dpi}") as ui:
            ui.restore_opaque_backgrounds()
            ui.open_file("main.txt")
            ui.navigate("f")
            assert_pane_outline(ui, "Explorer", f"dpi-{dpi}-explorer-focus.png")
            ui.navigate("e")
            ui.click("source-editor")
            key("End", ("Control_L",))
            text("Unsaved text survives scaling\n")
            ui.source("Original text\nUnsaved text survives scaling\n")
            original = header_height(ui, f"dpi-{dpi}-original.png", dpi)
            key("equal", ("Control_L",))
            ui.wait(
                lambda: preferences(saved).get("font_size") == "16",
                "Editor font did not change",
            )
            assert header_height(ui, f"dpi-{dpi}-font.png", dpi, original) == original
            scale_menu(ui, 1)
            screenshot(ui.window, f"dpi-{dpi}-scale-presets.png")
            # A held pointer must not resize the GUI. Apply the preset only
            # after release, so its target never moves during the click.
            point = ui.control("interface-scale-75", hovered=True)
            mouse_button(*point, 1, True)
            assert preferences(saved).get("ui_scale", "1") == "1"
            mouse_button(*point, 1, False)
            ui.wait(
                lambda: preferences(saved).get("ui_scale") == "0.75",
                "Percentage preset did not apply on release",
            )
            scale_menu(ui, 0.75)
            ui.click("interface-larger")
            ui.wait(
                lambda: preferences(saved).get("ui_scale") == "0.8",
                "Larger action did not apply a 5% step",
            )
            scale_menu(ui, 0.8)
            ui.click("interface-smaller")
            ui.wait(
                lambda: preferences(saved).get("ui_scale") == "0.75",
                "Smaller action did not apply a 5% step",
            )
            key("0", ("Control_L",))
            ui.wait(
                lambda: preferences(saved).get("ui_scale") == "1",
                "Could not reset after using the scale menu",
            )
            for _ in range(5):
                ui.command("Interface: Zoom out")
            ui.wait(
                lambda: preferences(saved).get("ui_scale") == "0.75",
                "Interface scale was not saved",
            )
            assert preferences(saved)["font_size"] == "16"
            assert source.read_text() == "Original text\n", "Scaling saved a dirty buffer"
            ui.navigate("f")
            assert_pane_outline(ui, "Explorer", f"dpi-{dpi}-explorer-focus-75.png")
            ui.navigate("e")
            assert (
                abs(header_height(ui, f"dpi-{dpi}-75.png", dpi, original * 0.75) - original * 0.75)
                <= 2
            )
            ui.click("menu-view")
            screenshot(ui.window, f"dpi-{dpi}-view-menu.png")
            key("Escape")
            key("0", ("Control_L",))
            ui.wait(
                lambda: preferences(saved).get("ui_scale") == "1",
                "Ctrl+0 did not reset interface scale",
            )
            assert header_height(ui, f"dpi-{dpi}-reset.png", dpi, original) == original
            ui.click("source-editor")
            key("s", ("Control_L",))
            ui.wait(
                lambda: "Unsaved text survives scaling" in source.read_text(),
                "Scaling lost the dirty buffer",
            )
            for _ in range(5):
                ui.command("Interface: Zoom out")
            ui.wait(
                lambda: preferences(saved).get("ui_scale") == "0.75",
                "Scale was not saved before exit",
            )
        with native_session(args, environment, root, f"dpi-{dpi}-restart") as ui:
            ui.layout(
                lambda state: abs(state["pixels_per_point"] - dpi * 0.75) < 0.01,
                "Saved scale was not rendered",
            )
            assert (
                abs(
                    header_height(ui, f"dpi-{dpi}-restart.png", dpi, original * 0.75)
                    - original * 0.75
                )
                <= 2
            )
            assert preferences(saved)["font_size"] == "16"
        print(
            f"Native {dpi}x DPI: font size, interface scale, reset, dirty buffer and restart passed."
        )
