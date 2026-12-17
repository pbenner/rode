#!/usr/bin/env python3
"""Native workbook grids, copy/find, resizing and protected local/SSH reloads."""

import hashlib
import io
import os
import subprocess
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/spreadsheets-ui")
from ui_fixture import native_session, project_args
from ui_harness import fixture_directory, fixture_environment, key, mouse_button, text


def value(name, text):
    return name + ":" + hashlib.sha256(text.encode()).hexdigest()


def changed(original):
    output = io.BytesIO()
    with zipfile.ZipFile(io.BytesIO(original)) as source, zipfile.ZipFile(output, "w") as target:
        for item in source.infolist():
            data = source.read(item)
            if item.filename == "xl/worksheets/sheet1.xml":
                data = data.replace(b"1234.5", b"4567.5")
            target.writestr(item, data)
    return output.getvalue()


def run():
    remote = os.environ.get("RODE_SPREADSHEETS_UI_CASE", "local") == "ssh"
    label = "ssh" if remote else "local"
    with fixture_directory(prefix="rode-workbook-ui-") as base:
        project = base / "project"
        project.mkdir()
        path = project / "report.XLSX"
        original = (ROOT / "tests/fixtures/workbook.xlsx").read_bytes()
        path.write_bytes(original)
        notes = project / "notes.txt"
        notes.write_text("Keep this note.\n")
        environment = fixture_environment(base)
        with native_session(
            project_args(project, remote=remote, sandbox=True), environment, project, label
        ) as ui:
            ui.open_file("notes.txt")
            key("End", ("Control_L",))
            text("\nunsaved note")
            expected = "Keep this note.\n\nunsaved note"
            ui.source(expected)
            ui.open_file(path.name)
            ui.control("spreadsheet-preview")
            ui.control(value("spreadsheet-value:B2", "€1,234.50"))
            ui.absent("source-editor")
            ui.click("spreadsheet-cell:B4")
            ui.control(value("spreadsheet-formula-value", "=SUM(B2:B3)"))
            sentinel = f"Waiting for {label} workbook copy"
            subprocess.run(
                ["xclip", "-selection", "clipboard"],
                input=sentinel,
                text=True,
                check=True,
                timeout=5,
            )
            ui.wait(lambda: ui.clipboard() == sentinel, "Clipboard sentinel was not installed")
            ui.click("spreadsheet-copy")
            ui.wait(lambda: ui.clipboard() == "€3,000.00", "Selected cell was not copied")
            subprocess.run(
                ["xclip", "-selection", "clipboard"],
                input=sentinel,
                text=True,
                check=True,
                timeout=5,
            )
            ui.wait(lambda: ui.clipboard() == sentinel, "Clipboard sentinel was not reset")
            ui.click("spreadsheet-cell:B4")
            ui.control("spreadsheet-grid", focused=True)
            key("c", ("Control_L",))
            ui.wait(
                lambda: ui.clipboard() == "€3,000.00",
                "Keyboard copy did not use the grid selection",
            )
            ui.click("spreadsheet-cell:A2", mouse_button=3)
            ui.click("spreadsheet-copy-menu")
            ui.wait(
                lambda: ui.clipboard() == "Research λ",
                "The cell context menu copied the wrong selection",
            )

            def width():
                rect = next(
                    button["rect"]
                    for button in ui.layout()["buttons"]
                    if button["name"] == "spreadsheet-cell:A3"
                )
                return rect[2] - rect[0]

            before = width()
            start = ui.control("spreadsheet-resize:0", hovered=True)
            mouse_button(*start, 1, True)
            try:
                ui.move_pointer(start[0] + round(before / 2), start[1])
                ui.wait(lambda: width() > before + 20, "The workbook column did not resize")
            finally:
                mouse_button(start[0] + round(before / 2), start[1], 1, False)

            ui.edit("spreadsheet-find", "Research")
            ui.control("spreadsheet-matches:1")
            ui.click("spreadsheet-find")
            key("a", ("Control_L",))
            key("BackSpace")
            ui.absent("spreadsheet-matches:1")
            for name in ("Empty", "Offset", "Large"):
                ui.click(value("spreadsheet-sheet", name))
                if name == "Offset":
                    ui.control(value("spreadsheet-value:B3", "Offset result"))
                if name == "Large":
                    ui.edit("spreadsheet-address", "A10000")
                    ui.click("spreadsheet-go")
                    ui.control(value("spreadsheet-value:A10000", "Last row"))
                    assert (
                        sum(
                            button["name"].startswith("spreadsheet-cell:")
                            for button in ui.layout()["buttons"]
                        )
                        < 500
                    )
            ui.click(value("spreadsheet-sheet", "Budget λ"))
            ui.resize(640, 900)
            ui.control("spreadsheet-grid")
            ui.resize(1380, 900)
            ui.click("spreadsheet-cell:A1")
            key("F11")
            ui.control("pdf-fullscreen")
            ui.absent("menu-file")
            key("Escape")
            ui.absent("pdf-fullscreen")
            for command in ["Save file", "Save file as"]:
                ui.command(command)
                ui.notice("Spreadsheet previews are read-only.")
                ui.dismiss_notice()
            assert path.read_bytes() == original
            path.write_bytes(changed(original))
            ui.click("spreadsheet-reload")
            ui.control(value("spreadsheet-value:B2", "€4,567.50"))
            ui.dismiss_notice()
            path.write_bytes(b"corrupt workbook")
            ui.click("spreadsheet-reload")
            ui.control("notice-dismiss")
            ui.control(value("spreadsheet-value:B2", "€4,567.50"))
            ui.dismiss_notice()
            ui.click("spreadsheet-cell:A1")
            key("w", ("Control_L",))
            ui.document(notes)
            ui.source(expected)
            ui.command("Save file")
            ui.wait(
                lambda: notes.read_text() == expected, "The dirty source note was not preserved"
            )
            assert path.read_bytes() == b"corrupt workbook"
        print(
            f"{label}: native workbook sheets, formatting, copy/find, resizable columns, sparse grids, fullscreen, reload and protected source passed."
        )


if __name__ == "__main__":
    run()
