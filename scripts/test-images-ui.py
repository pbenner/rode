#!/usr/bin/env python3
"""Native raster tabs, zoom, reload, and edit protection, locally or over SSH."""

import hashlib
import os
import shutil
import struct
import subprocess
import time
import zlib
from pathlib import Path

os.environ["RODE_UI_ARTIFACTS"] = str(Path(__file__).resolve().parent.parent / "target/images-ui")
from ui_harness import (
    ARTIFACTS,
    BINARY,
    NativeUI,
    click_button,
    close_window,
    fixture_directory,
    fixture_environment,
    focus_window,
    key,
    screenshot,
    stop_process,
    text,
    wait_for_project,
    wait_for_ui_state,
    wait_for_window,
)


def png(path, alternate=False):
    width, height = 240, 160
    rows = []
    for y in range(height):
        row = bytearray(b"\0")
        for x in range(width):
            color = (
                (224, 40, 64, 255)
                if x < 120
                else (32, 192, 96, 255)
                if y < 80
                else (40, 96, 224, 255)
            )
            if alternate:
                color = (240, 160, 24, 255)
            if 100 <= x < 140 and 60 <= y < 100:
                color = (0, 0, 0, 0)
            row.extend(color)
        rows.append(row)

    def chunk(name, value):
        return (
            struct.pack(">I", len(value))
            + name
            + value
            + struct.pack(">I", zlib.crc32(name + value))
        )

    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(b"".join(rows)))
        + chunk(b"IEND", b"")
    )


def wait_for(check, message):
    until = time.monotonic() + 10
    while time.monotonic() < until:
        if check():
            return
        time.sleep(0.05)
    raise AssertionError(message)


def pixels(ui, name, color, check=lambda bounds: True):
    # Observe the actual canvas at its current size/DPI; never repeat zoom input.
    def painted():
        image = ui.pixels(name, "image-preview")
        points = [
            (image.left + index % image.width, image.top + index // image.width)
            for index, rgb in enumerate(zip(image.rgb[::3], image.rgb[1::3], image.rgb[2::3]))
            if rgb == color
        ]
        if len(points) <= 100:
            return False
        last = (
            min(x for x, _ in points),
            min(y for _, y in points),
            max(x for x, _ in points),
            max(y for _, y in points),
        )
        return last if check(last) else False

    return ui.wait(painted, f"Image pixels/bounds did not become ready: {name}")


def run(remote=False):
    label = "ssh" if remote else "local"
    with fixture_directory(prefix="rode-images-ui-") as base:
        root = base / "pictures"
        root.mkdir()
        source = root / "notes.txt"
        source.write_text("text remains editable\n")
        image = root / "alpha.png"
        png(image)
        subprocess.run(
            [
                "convert",
                str(image),
                "-background",
                "black",
                "-alpha",
                "remove",
                str(root / "photo.JPG"),
            ],
            check=True,
        )
        alternate = root / "animation-frame.png"
        png(alternate, alternate=True)
        subprocess.run(
            [
                "convert",
                "-delay",
                "20",
                str(image),
                "-delay",
                "30",
                str(alternate),
                "-loop",
                "0",
                str(root / "animation.gif"),
            ],
            check=True,
        )
        alternate.unlink()
        (root / "corrupt.png").write_bytes(b"not a PNG")
        original = hashlib.sha256(image.read_bytes()).digest()
        state_path = base / "ui-state.json"
        environment = fixture_environment(base)
        args = [str(BINARY), "--sandbox"]
        if remote:
            real_ssh = shutil.which("ssh")
            tools = base / "tools"
            tools.mkdir()
            wrapper = tools / "ssh"
            wrapper.write_text(
                "#!/usr/bin/python3\nimport os, sys\nbinary = "
                + repr(real_ssh)
                + "\nos.execv(binary, [binary] + ['-T' if a == '-tt' else a for a in sys.argv[1:]])\n"
            )
            wrapper.chmod(0o755)
            environment["PATH"] = str(tools) + os.pathsep + os.environ["PATH"]
            args += [
                "--ssh",
                "rode-test",
                "--ssh-config",
                os.environ["RODE_TEST_SSH_CONFIG"],
                "--remote-path",
                str(root),
            ]
        else:
            args.append(str(root))
        log_path = ARTIFACTS / (label + ".log")
        with log_path.open("w") as log:
            process = subprocess.Popen(args, env=environment, stdout=log, stderr=log)
            window = None
            try:
                window = wait_for_window(process, log_path)
                wait_for_project(window, process, log_path, root, state_path=state_path)
                focus_window(window)
                ui = NativeUI(window, process, log_path, state_path, root)
                ui.open_file("alpha.png")
                scale = ui.layout()["pixels_per_point"]
                normal = pixels(
                    ui,
                    label + "-png-phosphor.png",
                    (224, 40, 64),
                    check=lambda b: (
                        abs(b[2] - b[0] + 1 - 120 * scale) <= 2
                        and abs(b[3] - b[1] + 1 - 160 * scale) <= 2
                    ),
                )
                key("equal", ("Control_L",))
                pixels(
                    ui,
                    label + "-first-zoom.png",
                    (224, 40, 64),
                    check=lambda b: b[2] - b[0] > (normal[2] - normal[0]) * 1.2,
                )
                key("equal", ("Control_L",))
                enlarged = pixels(
                    ui,
                    label + "-zoom.png",
                    (224, 40, 64),
                    check=lambda b: b[2] - b[0] > (normal[2] - normal[0]) * 1.4,
                )
                assert enlarged[2] - enlarged[0] > (normal[2] - normal[0]) * 1.4
                ui.dismiss_notice()
                key("s", ("Control_L",))
                ui.notice("Image and PDF previews are read-only.")
                ui.dismiss_notice()
                key("s", ("Control_L", "Shift_L"))
                ui.notice("Image and PDF previews are read-only.")
                ui.dismiss_notice()
                assert hashlib.sha256(image.read_bytes()).digest() == original
                ui.open_file("notes.txt")
                ui.control("source-editor", focused=True)
                key("End", ("Control_L",))
                text("preserved while viewing images\n")
                ui.source("text remains editable\npreserved while viewing images\n")
                ui.open_file("photo.JPG")
                screenshot(window, label + "-jpeg.png")
                ui.open_file("animation.gif")
                ui.control("image-animation-playing")
                pixels(ui, label + "-gif-first.png", (224, 40, 64))
                pixels(ui, label + "-gif-second.png", (240, 160, 24))
                ui.click("image-animation-toggle")
                ui.control("image-animation-paused")

                def animation_frame():
                    return next(
                        button["name"]
                        for button in ui.layout()["buttons"]
                        if button["name"].startswith("image-animation-frame:")
                    )

                paused = animation_frame()
                ui.click("image-preview")
                key("equal", ("Control_L",))
                ui.resize(1000, 700)
                ui.resize(1380, 900)
                assert animation_frame() == paused, "A paused GIF advanced while zooming/resizing"
                ui.click("image-animation-toggle")
                ui.control("image-animation-playing")
                pixels(ui, label + "-gif-resumed.png", (240, 160, 24))
                ui.click("image-animation-restart")
                ui.value("image-animation-frame", "1")
                pixels(ui, label + "-gif-restarted.png", (224, 40, 64))
                ui.open_file("alpha.png")
                png(image, alternate=True)
                ui.command("Image: Reload preview")
                pixels(ui, label + "-reloaded.png", (240, 160, 24))
                ui.command("Theme: Carbon")
                screenshot(window, label + "-carbon.png")
                ui.resize(850, 560)
                screenshot(window, label + "-compact.png")
                # Exercise a persistent notice at the compact size, where it can
                # cover the image. Acknowledge it before measuring rendered bounds.
                ui.open_file("corrupt.png", expect_error=True)
                pixels(
                    ui,
                    label + "-corrupt-keeps-current-tab.png",
                    (240, 160, 24),
                )
                click_button(window, process, log_path, state_path, "notice-dismiss")
                wait_for_ui_state(
                    process,
                    log_path,
                    state_path,
                    lambda state: all(
                        button["name"] != "notice-dismiss" for button in state["buttons"]
                    ),
                    "Image error notification did not close",
                )
                click_button(window, process, log_path, state_path, "image-fit")
                # Fit depends on wrapped tabs, banners and scrollbar space.
                # Check visible pixels, aspect ratio and use of available space
                # rather than assuming the original image fits at 100%.
                layout = ui.layout()
                scale = layout["pixels_per_point"]
                canvas = next(b["rect"] for b in layout["buttons"] if b["name"] == "image-preview")
                canvas = [v * scale for v in canvas]

                def fits_canvas(bounds):
                    width, height = bounds[2] - bounds[0] + 1, bounds[3] - bounds[1] + 1
                    natural = abs(width - 240 * scale) <= 2 and abs(height - 160 * scale) <= 2
                    fills = (
                        min(canvas[2] - canvas[0] - width, canvas[3] - canvas[1] - height)
                        <= 20 * scale
                    )
                    return (
                        width <= 240 * scale + 2
                        and height <= 160 * scale + 2
                        and abs(width - height * 1.5) <= 2 * scale
                        and bounds[0] >= canvas[0] - 2
                        and bounds[1] >= canvas[1] - 2
                        and bounds[2] <= canvas[2] + 2
                        and bounds[3] <= canvas[3] + 2
                        and (natural or fills)
                    )

                pixels(
                    ui,
                    label + "-compact-fit.png",
                    (240, 160, 24),
                    check=fits_canvas,
                )
                ui.resize(1380, 900)
                ui.open_file("notes.txt")
                key("s", ("Control_L",))
                wait_for(
                    lambda: "preserved while viewing images" in source.read_text(),
                    "Image tabs lost the text buffer",
                )
                close_window(window, process)
                print(
                    label
                    + ": native image tabs, GIF playback/pause/restart, zoom, reload, themes, read-only saves, and text preservation passed."
                )
            except Exception:
                if window is not None and process.poll() is None:
                    screenshot(window, label + "-failure.png")
                raise
            finally:
                stop_process(process)


case = os.environ.get("RODE_IMAGES_UI_CASE", "all")
if case in ("all", "local"):
    run()
if case in ("all", "ssh") and os.environ.get("RODE_TEST_SSH_CONFIG"):
    run(remote=True)
