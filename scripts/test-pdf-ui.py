#!/usr/bin/env python3
"""Native read-only PDFs, page navigation/reload and local/SSH sandbox reads."""

import os
import re
import shutil
import subprocess
import time
from pathlib import Path

os.environ["RODE_UI_ARTIFACTS"] = str(Path(__file__).resolve().parent.parent / "target/pdf-ui")
from ui_fixture import capture_failure
from ui_harness import (
    ARTIFACTS,
    BINARY,
    NativeUI,
    click,
    close_window,
    delayed_input,
    fixture_directory,
    fixture_environment,
    focus_window,
    key,
    mouse_button,
    screenshot,
    stop_process,
    text,
    wait_for_project,
    wait_for_window,
    window_geometry,
)

FIXTURE = Path(__file__).resolve().parent.parent / "tests/fixtures/pages.pdf"


def with_links(source):
    objects = dict(re.findall(rb"(\d+) 0 obj\n(.*?)\nendobj", source, re.S))
    objects[b"3"] = objects[b"3"].replace(b"/Contents", b"/Annots [8 0 R 9 0 R] /Contents")
    objects[b"8"] = (
        b"<< /Subtype /Link /Rect [50 380 240 410] /A << /S /URI /URI (https://example.com/guide) >> >>"
    )
    objects[b"9"] = b"<< /Subtype /Link /Rect [50 360 240 375] /Dest [4 0 R /Fit] >>"
    output = bytearray(b"%PDF-1.4\n")
    offsets = []
    for number in range(1, len(objects) + 1):
        offsets.append(len(output))
        output.extend(
            str(number).encode() + b" 0 obj\n" + objects[str(number).encode()] + b"\nendobj\n"
        )
    xref = len(output)
    output.extend(f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode())
    for offset in offsets:
        output.extend(f"{offset:010} 00000 n \n".encode())
    output.extend(
        f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    )
    return bytes(output)


def wait_for(check, message):
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(0.12)
    raise AssertionError(message)


def wheel(ui, up, ticks=1):
    point = ui.control(
        "pdf-document"
        if any(b["name"] == "pdf-document" for b in ui.layout()["buttons"])
        else "image-preview"
    )
    for _ in range(ticks):
        click(*point, button=4 if up else 5)


def color(ui, name, kind):
    rgb = ui.pixels(name, "image-preview").at()
    if kind == "red":
        return rgb[0] > 180 and rgb[1] < 100 and rgb[2] < 100
    if kind == "blue":
        return rgb[2] > 180 and rgb[0] < 100
    return rgb[1] > 150 and rgb[0] < 100 and rgb[2] < 100


def text_point(ui, page, *, end=False):
    ui.control(f"pdf-text-ready:{page}")
    name = f"pdf-text-bounds:{page}"
    state = ui.layout(lambda state: any(b["name"] == name for b in state["buttons"]))
    rect = next(b["rect"] for b in state["buttons"] if b["name"] == name)
    origin = window_geometry(ui.window)[:2]
    point = (rect[2] - 1 if end else rect[0] + 1, (rect[1] + rect[3]) * 0.5)
    return tuple(
        round(offset + logical * state["pixels_per_point"])
        for offset, logical in zip(origin, point)
    )


def repeated_text_clicks(ui, page, expected):
    point = text_point(ui, page)
    click(*point, count=2)
    ui.value("pdf-selection", "RODE")
    click(*point, count=3)
    ui.value("pdf-selection", expected)
    ui.control(f"pdf-current-page:{page}")
    key("c", ("Control_L",))
    ui.wait(lambda: ui.clipboard() == expected, "Triple-click did not copy the full PDF line")


def select_across_pages(ui, *, continuous):
    first, last = (2, 1) if continuous else (1, 2)
    start = text_point(ui, first, end=continuous)
    point = (start[0] - 20 if continuous else start[0] + 20, start[1])
    mouse_button(*start, 1, True)
    try:
        ui.move_pointer(*point)
        if continuous:
            state = ui.layout()
            rect = next(b["rect"] for b in state["buttons"] if b["name"] == "pdf-text-viewport")
            origin = window_geometry(ui.window)[:2]
            point = tuple(
                round(offset + logical * state["pixels_per_point"])
                for offset, logical in zip(origin, ((rect[0] + rect[2]) * 0.5, rect[1] + 1))
            )
            ui.move_pointer(*point)
        else:
            # Wheel events must still scroll while the primary button selects.
            for _ in range(12):
                click(*point, button=5)
        point = text_point(ui, last, end=not continuous)
        ui.move_pointer(*point)
        ui.control("pdf-selection-pages:1:2")
    finally:
        mouse_button(*point, 1, False)
    key("c", ("Control_L",))
    ui.wait(
        lambda: ui.clipboard() == "RODE - Page One\nRODE - Page Two",
        "Selection across PDF pages copied incomplete or reversed text",
    )


def run(remote=False):
    label = "ssh" if remote else "local"
    with fixture_directory(prefix="rode-pdf-ui-") as base:
        root = base / "project"
        root.mkdir()
        pdf = root / "report.PDF"
        pdf.write_bytes(with_links(FIXTURE.read_bytes()))
        notes = root / "notes.txt"
        notes.write_text("Keep this note.\n")
        private = base / "private.pdf"
        private.write_bytes(FIXTURE.read_bytes())
        (root / "escape.pdf").symlink_to(private)
        environment = fixture_environment(base)
        args = [str(BINARY), "--sandbox", "--theme", "carbon"]
        if remote:
            tools = base / "ssh-fixture"
            tools.mkdir()
            wrapper = tools / "ssh"
            wrapper.write_text(
                "#!/usr/bin/python3\nimport os,sys\nbinary="
                + repr(shutil.which("ssh"))
                + "\nos.execv(binary,[binary]+['-T' if a=='-tt' else a for a in sys.argv[1:]])\n"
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
            args += [str(root)]
        environment["RODE_UI_TEST_STATE"] = str(base / "ui-state.json")
        log_path = ARTIFACTS / (label + ".log")
        with log_path.open("w") as log:
            process = subprocess.Popen(args, env=environment, stdout=log, stderr=log)
            window = None
            try:
                window = wait_for_window(process, log_path)
                wait_for_project(
                    window, process, log_path, root, state_path=environment["RODE_UI_TEST_STATE"]
                )
                focus_window(window)
                ui = NativeUI(window, process, log_path, environment["RODE_UI_TEST_STATE"], root)
                ui.open_file("report.PDF")
                wait_for(
                    lambda: color(ui, label + "-first-page.png", "red"),
                    "First PDF page missing",
                )
                point = ui.control("pdf-link:1:0")
                ui.move_pointer(*point)
                ui.layout(
                    lambda state: state.get("cursor") == "PointingHand",
                    "PDF link had no hand cursor",
                )
                ui.click("pdf-link:1:0", mouse_button=3)
                ui.click("pdf-copy-link")
                ui.wait(
                    lambda: ui.clipboard() == "https://example.com/guide",
                    "PDF link lost its destination",
                )
                ui.click("pdf-link:1:1")
                ui.control("pdf-current-page:2")
                ui.control("pdf-page-ready:2")
                ui.click("pdf-previous")
                ui.control("pdf-page-ready:1")
                start = text_point(ui, 1)
                end = text_point(ui, 1, end=True)
                ui.move_pointer(*start)
                ui.layout(
                    lambda state: state.get("cursor") == "Text",
                    "Selectable PDF text had no text cursor",
                )
                mouse_button(*start, 1, True)
                ui.move_pointer(*end)
                ui.value("pdf-selection", "RODE - Page One")
                mouse_button(*end, 1, False)
                ui.control("image-preview", focused=True)
                key("c", ("Control_L",))
                ui.wait(lambda: ui.clipboard() == "RODE - Page One", "PDF text drag/copy failed")
                screenshot(window, label + "-selection.png")
                repeated_text_clicks(ui, 1, "RODE - Page One")
                select_across_pages(ui, continuous=False)
                key("Home")
                ui.control("pdf-current-page:1")
                key("f", ("Control_L",))
                ui.control("pdf-find-input", focused=True)
                ui.fill("pdf-find-input", "page")
                ui.control("pdf-find-count:2")
                ui.press("pdf-find-input", "Return")
                ui.control("pdf-current-page:2")
                ui.control("pdf-page-ready:2")
                screenshot(window, label + "-search.png")
                ui.press("pdf-find-input", "Return", ("Shift_L",))
                ui.control("pdf-current-page:1")
                ui.click("pdf-find-case")
                ui.control("pdf-find-count:0")
                ui.click("pdf-find-case")
                ui.control("pdf-find-count:2")
                key("Escape")
                ui.absent("pdf-find-input")
                # Fullscreen uses the same reader, retains page/mode, and restores
                # the ordinary editor chrome without changing sidebar preferences.
                ui.click("pdf-fullscreen-toggle")
                ui.control("pdf-fullscreen")
                ui.absent("menu-file")
                ui.absent("explorer-root")
                ui.click("image-preview")
                ui.control("image-preview", focused=True)
                key("Page_Down")
                ui.control("pdf-current-page:2")
                ui.control("pdf-page-ready:2")
                ui.control("pdf-text-ready:2")
                key("a", ("Control_L",))
                key("c", ("Control_L",))
                ui.wait(
                    lambda: ui.clipboard() == "RODE - Page Two", "Fullscreen copied the wrong page"
                )
                key("f", ("Control_L",))
                ui.control("pdf-find-input", focused=True)
                key("Escape")
                ui.absent("pdf-find-input")
                ui.control("pdf-fullscreen")
                screenshot(window, label + "-fullscreen.png")
                # Escape first dismisses an open palette, then exits the reader.
                key("p", ("Control_L", "Shift_L"))
                ui.control("command-palette-input", focused=True)
                key("Escape")
                ui.absent("command-palette-input")
                ui.control("pdf-fullscreen")
                key("Escape")
                ui.absent("pdf-fullscreen")
                ui.control("menu-file")
                ui.control("pdf-current-page:2")
                key("F11")
                ui.control("pdf-fullscreen")
                ui.click("pdf-fullscreen-toggle")
                ui.absent("pdf-fullscreen")
                ui.control("menu-file")
                ui.click("image-preview")
                key("Home")
                ui.control("pdf-current-page:1")
                ui.control("pdf-page-ready:1")
                # Wheel/trackpad navigation also works when a whole page fits.
                wheel(ui, False, 4)
                wait_for(
                    lambda: color(ui, label + "-wheel-next.png", "blue"),
                    "Wheel did not advance to the next PDF page",
                )
                wheel(ui, True, 4)
                wait_for(
                    lambda: color(ui, label + "-wheel-previous.png", "red"),
                    "Wheel did not return to the previous PDF page",
                )
                ui.click("image-preview")
                key("equal", ("Control_L",))
                wheel(ui, False)
                assert color(ui, label + "-scroll-within-page.png", "red"), (
                    "Scrolling a zoomed page skipped its remaining content"
                )
                wheel(ui, False, 20)
                wait_for(
                    lambda: color(ui, label + "-scroll-next.png", "blue"),
                    "Scrolling past the bottom did not advance the PDF",
                )
                wheel(ui, True, 20)
                wait_for(
                    lambda: color(ui, label + "-scroll-back.png", "red"),
                    "Scrolling past the top did not go back in the PDF",
                )
                key("minus", ("Control_L",))
                key("Page_Down")
                wait_for(
                    lambda: color(ui, label + "-second-page.png", "blue"),
                    "Second PDF page missing",
                )
                key("equal", ("Control_L",))
                screenshot(window, label + "-zoom.png")
                key("minus", ("Control_L",))
                # Continuous mode must display adjacent pages together and keep
                # real keyboard/fit navigation working across mixed orientations.
                ui.click("pdf-view-settings")
                ui.click("pdf-continuous")
                ui.click("image-fit")
                ui.click("pdf-document")
                ui.control("pdf-document", focused=True)
                key("Home")
                ui.control("pdf-current-page:1")
                ui.control("pdf-page-ready:1")
                key("f", ("Control_L",))
                ui.control("pdf-find-input", focused=True)
                ui.fill("pdf-find-input", "PAGE TWO")
                ui.control("pdf-find-count:1")
                ui.control("pdf-current-page:2")
                ui.control("pdf-page-ready:2")
                screenshot(window, label + "-continuous-search.png")
                key("Escape")
                ui.absent("pdf-find-input")
                ui.click("pdf-document")
                key("Home")
                ui.control("pdf-current-page:1")
                wheel(ui, False, 4)
                ui.layout(
                    lambda state: {"pdf-page-ready:1", "pdf-page-ready:2"}.issubset(
                        button["name"] for button in state["buttons"]
                    ),
                    "Continuous PDF did not show adjacent rendered pages",
                )
                screenshot(window, label + "-continuous.png")
                key("End")
                ui.control("pdf-current-page:2")
                repeated_text_clicks(ui, 2, "RODE - Page Two")
                select_across_pages(ui, continuous=True)
                screenshot(window, label + "-continuous-selection.png")
                ui.click("pdf-fullscreen-toggle")
                ui.control("pdf-fullscreen")
                ui.click("pdf-document")
                key("End")
                ui.control("pdf-current-page:2")
                ui.control("pdf-page-ready:2")
                key("F11")
                ui.absent("pdf-fullscreen")
                ui.control("pdf-current-page:2")
                ui.click("image-fit-width")
                ui.click("pdf-document")
                key("End")
                ui.control("pdf-current-page:2")
                ui.control("pdf-page-ready:2")
                key("Home")
                ui.control("pdf-current-page:1")
                key("End")
                ui.control("pdf-current-page:2")
                ui.click("pdf-single")
                ui.click("image-fit")
                ui.control("pdf-page-ready:2")
                wait_for(
                    lambda: color(ui, label + "-single-again.png", "blue"),
                    "Returning to single-page mode lost the selected page",
                )
                original = pdf.read_bytes()
                ui.command("Save file")
                ui.notice("Image and PDF previews are read-only.")
                ui.dismiss_notice()
                ui.command("Save file as")
                ui.notice("Image and PDF previews are read-only.")
                ui.dismiss_notice()
                assert pdf.read_bytes() == original, "Read-only PDF was saved"
                ui.open_file("notes.txt")
                ui.control("source-editor", focused=True)
                key("End", ("Control_L",))
                text("\n// keep_dirty_text")
                ui.source("Keep this note.\n\n// keep_dirty_text")
                ui.open_file("report.PDF")
                assert notes.read_text() == "Keep this note.\n"
                pdf.write_bytes(original.replace(b"0.1 0.25 0.9 rg", b"0.1 0.80 0.1 rg"))
                ui.command("PDF: Reload preview")
                wait_for(
                    lambda: color(ui, label + "-reload.png", "green"),
                    "Reload lost the selected page",
                )
                ui.command("Theme: Matrix")
                ui.wait(
                    lambda: color(ui, label + "-matrix.png", "green"),
                    "PDF content did not retain its color after switching themes",
                )
                pdf.write_bytes(b"%PDF-1.4\nbroken\n")
                ui.command("PDF: Reload preview")
                ui.control("notice-dismiss")
                ui.wait(
                    lambda: color(ui, label + "-failed-reload.png", "green"),
                    "Failed reload lost previous page",
                )
                ui.command("PDF: Toggle fullscreen")
                ui.control("pdf-fullscreen")
                # A delayed-input run queues both shortcuts before the GUI
                # resumes. The palette must belong to the restored notes tab.
                focus_window(window)
                with delayed_input(process):
                    key("w", ("Control_L",))
                    key("p", ("Control_L", "Shift_L"))
                ui.control("command-palette-input", focused=True)
                ui.absent("pdf-fullscreen")
                expected = "Keep this note.\n\n// keep_dirty_text"
                ui.value("active-document", str(notes), enabled=False)
                ui.value("source-editor-value", expected, enabled=False)
                assert notes.read_text() == "Keep this note.\n", (
                    "Preview switching wrote the dirty source"
                )
                text("Save file")
                ui.control("command-match:Save file")
                ui.control("command-palette-input", focused=True)
                before = ui.layout()["pass"]
                key("Return")
                ui.absent("command-palette-input", after_pass=before)
                ui.document(notes)
                ui.source(expected)
                ui.control("source-editor-saved")
                ui.wait(lambda: notes.read_text() == expected, "Restored notes did not save")
                close_window(window, process)
                print(
                    label
                    + ": Bundled PDF rendering, single/continuous pages, fit modes, keyboard/wheel navigation, zoom, read-only saves, reload and dirty-buffer preservation passed."
                )
            except Exception:
                capture_failure(
                    label,
                    process,
                    window,
                    files=((environment["RODE_UI_TEST_STATE"], ".json"), (log_path, ".log")),
                )
                raise
            finally:
                stop_process(process)


if __name__ == "__main__":
    case = os.environ.get("RODE_PDF_UI_CASE", "all")
    if case in ("all", "local"):
        run()
    if case in ("all", "ssh") and os.environ.get("RODE_TEST_SSH_CONFIG"):
        run(remote=True)
