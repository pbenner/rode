#!/usr/bin/env python3
"""Native workbook/CSV grids, cell editing, shared undo and local/SSH saving."""

import hashlib
import io
import os
import subprocess
import zipfile
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/spreadsheets-ui")
import ui_harness
from ui_fixture import native_session, project_args
from ui_harness import fixture_directory, fixture_environment, key, mouse_button, text


def value(name, text):
    return name + ":" + hashlib.sha256(text.encode()).hexdigest()


def edit_cell_across_focus_handoffs(ui, value):
    """Lose native focus after clicking and each selection, without replaying input."""
    clicked = ui.click
    sent = ui_harness.key
    losses = []

    def lose_focus(boundary):
        root = ui_harness.x11.XDefaultRootWindow(ui_harness.display)
        assert ui_harness.focus_request(root), "Could not take native focus from the cell editor"
        ui.layout(
            lambda state: state.get("focused") is False,
            "Cell editor did not acknowledge losing native focus",
        )
        losses.append(boundary)

    def click(name, **kwargs):
        clicked(name, **kwargs)
        if name == "csv-cell-value" and not losses:
            lose_focus("click")

    def key(name, modifiers=()):
        sent(name, modifiers)
        if name == "a" and modifiers == ("Control_L",):
            lose_focus("selection")

    with patch.object(ui, "click", side_effect=click), patch("ui_harness.key", side_effect=key):
        ui.edit("csv-cell-value", value)
    assert losses == ["click", "selection", "selection"], losses


def changed(original):
    output = io.BytesIO()
    with zipfile.ZipFile(io.BytesIO(original)) as source, zipfile.ZipFile(output, "w") as target:
        for item in source.infolist():
            data = source.read(item)
            if item.filename == "xl/worksheets/sheet1.xml":
                data = data.replace(b"1234.5", b"4567.5")
            target.writestr(item, data)
    return output.getvalue()


def with_link(original):
    output = io.BytesIO()
    with zipfile.ZipFile(io.BytesIO(original)) as source, zipfile.ZipFile(output, "w") as target:
        for item in source.infolist():
            data = source.read(item)
            if item.filename == "xl/worksheets/sheet1.xml":
                data = data.replace(
                    b"</worksheet>",
                    b'<hyperlinks xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><hyperlink ref="A1" r:id="web"/></hyperlinks></worksheet>',
                )
            target.writestr(item, data)
        target.writestr(
            "xl/worksheets/_rels/sheet1.xml.rels",
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="web" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/guide" TargetMode="External"/></Relationships>',
        )
    return output.getvalue()


def csv_preview(ui, path, source):
    ui.open_file(path.name)
    ui.control("csv-ready")
    ui.control(value("spreadsheet-value:A2", "α;β"))
    ui.control(value("spreadsheet-value:B2", "00123"))
    ui.control(value("spreadsheet-value:C2", 'line one\nline "two"'))
    ui.click("spreadsheet-cell:B2")
    ui.click("spreadsheet-copy")
    ui.wait(lambda: ui.clipboard() == "00123", "CSV copy changed leading zeros")
    key("f", ("Control_L",))
    ui.control("spreadsheet-find", focused=True)
    ui.edit("spreadsheet-find", "last")
    ui.control("spreadsheet-matches:1")
    ui.click("spreadsheet-find")
    key("a", ("Control_L",))
    key("BackSpace")
    ui.click("csv-delimiter")
    ui.click("csv-delimiter:Comma")
    ui.control(value("spreadsheet-value:A1", "Name;Amount;Note"))
    ui.click("csv-delimiter")
    ui.click("csv-delimiter:Semicolon")
    ui.control(value("spreadsheet-value:B2", "00123"))
    ui.click("csv-header")
    ui.control("csv-ready")
    ui.resize(640, 900)
    ui.control("spreadsheet-grid")
    ui.resize(1380, 900)
    ui.click("spreadsheet-cell:A1")
    key("F11")
    ui.control("pdf-fullscreen")
    key("Escape")
    ui.absent("pdf-fullscreen")
    ui.click("spreadsheet-cell:B2")
    key("F2")
    ui.control("csv-cell-value", focused=True)
    ui.control(value("csv-cell-value-text", "00123"))
    ui.edit("csv-cell-value", "cancelled")
    ui.click("csv-cell-cancel")
    ui.absent("csv-cell-value")
    ui.control(value("spreadsheet-value:B2", "00123"))
    ui.click("csv-edit-cell")
    ui.edit("csv-cell-value", 'changed;"quoted"\nsecond line')
    key("Return", ("Control_L",))
    ui.absent("csv-cell-value")
    ui.control(value("spreadsheet-value:B2", 'changed;"quoted"\nsecond line'))
    assert path.read_text() == source, "Applying a CSV cell edit saved without permission"
    ui.control("spreadsheet-grid", focused=True)
    key("z", ("Control_L",))
    ui.control(value("spreadsheet-value:B2", "00123"))
    ui.control("spreadsheet-grid", focused=True)
    key("z", ("Control_L", "Shift_L"))
    ui.control(value("spreadsheet-value:B2", 'changed;"quoted"\nsecond line'))
    edited = source.replace("00123", '"changed;""quoted""\nsecond line"')
    ui.click("csv-edit")
    ui.source(edited)
    key("z", ("Control_L",))
    ui.source(source)
    ui.click("csv-show")
    ui.control(value("spreadsheet-value:B2", "00123"))
    ui.click("spreadsheet-cell:C2", mouse_button=3)
    ui.click("csv-edit-cell-menu")
    ui.edit("csv-cell-value", 'new;"note"\ncontinued')
    ui.click("csv-cell-apply")
    ui.control(value("spreadsheet-value:C2", 'new;"note"\ncontinued'))
    updated = source.replace('"line one\nline ""two"""', '"new;""note""\ncontinued"')
    ui.command("Save file")
    ui.wait(lambda: path.read_text() == updated, "Saving a CSV cell edit changed other fields")
    source = updated
    ui.click("csv-edit")
    ui.source(source)
    key("End", ("Control_L",))
    text("new;42;added\n")
    expected = source + "new;42;added\n"
    ui.source(expected)
    ui.click("csv-show")
    ui.control(value("spreadsheet-value:C4", "added"))
    assert path.read_text() == source, "CSV preview wrote unsaved edits to disk"
    ui.command("Save file")
    ui.wait(lambda: path.read_text() == expected, "Saving from CSV preview lost its source")
    ui.click("csv-refresh")
    ui.control(value("spreadsheet-value:C4", "added"))
    ui.click("csv-edit")
    ui.source(expected)
    key("r", ("Control_L", "Shift_L"))
    ui.control("csv-ready")
    ui.open_file("values.tsv")
    ui.control(value("spreadsheet-value:B2", "tab value"))


def r_table_preview(ui, path, source):
    ui.open_file(path.name)
    ui.control("csv-ready")
    ui.control(value("spreadsheet-value:B1", "amount"))
    ui.control(value("spreadsheet-value:A2", "row one"))
    ui.control(value("spreadsheet-value:B2", "00123"))
    ui.control(value("spreadsheet-value:C2", 'keep # and "quotes"'))
    ui.click("spreadsheet-cell:A1")
    ui.layout(
        lambda state: any(
            button["name"] == "csv-edit-cell" and not button["enabled"]
            for button in state["buttons"]
        ),
        "The omitted R row-name heading should not be editable",
    )
    key("F2")
    ui.absent("csv-cell-value")
    ui.click("spreadsheet-cell:B1")
    key("F2")
    ui.edit("csv-cell-value", "quantity")
    ui.click("csv-cell-apply")
    ui.control(value("spreadsheet-value:B1", "quantity"))
    ui.click("spreadsheet-cell:C2")
    key("F2")
    edit_cell_across_focus_handoffs(ui, "two words\\")
    ui.click("csv-cell-apply")
    ui.control("csv-cell-error")
    assert path.read_text() == source, "A rejected R cell edit changed the file"
    changed_value = 'new # "quoted"\nnext'
    ui.edit("csv-cell-value", changed_value)
    ui.click("csv-cell-apply")
    ui.control(value("spreadsheet-value:C2", changed_value))
    assert path.read_text() == source, "R table edits saved before Save"
    ui.control("spreadsheet-grid", focused=True)
    key("z", ("Control_L",))
    ui.control(value("spreadsheet-value:C2", 'keep # and "quotes"'))
    ui.control("spreadsheet-grid", focused=True)
    key("z", ("Control_L", "Shift_L"))
    ui.control(value("spreadsheet-value:C2", changed_value))
    expected = source.replace('"amount"', '"quantity"').replace(
        r'"keep # and \"quotes\""', '"new # \\"quoted\\"\nnext"'
    )
    ui.click("csv-edit")
    ui.source(expected)
    ui.click("csv-show")
    ui.control(value("spreadsheet-value:C2", changed_value))
    ui.command("Save file")
    ui.wait(lambda: path.read_text() == expected, "R table Save changed spacing or comments")
    ui.click("table-r-syntax")
    ui.control(value("spreadsheet-value:A1", "#"))
    ui.click("table-r-syntax")
    ui.control(value("spreadsheet-value:B1", "quantity"))
    ui.open_file("comma.table")
    ui.control("csv-ready")
    ui.click("csv-delimiter")
    ui.click("csv-delimiter:Comma")
    ui.control(value("spreadsheet-value:B2", "00123"))


def run():
    remote = os.environ.get("RODE_SPREADSHEETS_UI_CASE", "local") == "ssh"
    label = "ssh" if remote else "local"
    with fixture_directory(prefix="rode-workbook-ui-") as base:
        project = base / "project"
        project.mkdir()
        path = project / "report.XLSX"
        original = with_link((ROOT / "tests/fixtures/workbook.xlsx").read_bytes())
        path.write_bytes(original)
        notes = project / "notes.txt"
        notes.write_text("Keep this note.\n")
        csv_path = project / "data.CSV"
        csv_source = (
            'Name;Amount;Note\n"α;β";00123;"line one\nline ""two"""\nlast;=SUM(A1:A2);end\n'
        )
        csv_path.write_text(csv_source)
        (project / "values.tsv").write_text("name\tvalue\nfirst\ttab value\n")
        table_path = project / "data.table"
        table_source = (
            '# R table\n"amount" "note"\n'
            '"row one"\t00123  "keep # and \\"quotes\\""  # first\n'
            '"row two"  NA  "two\nlines"\n'
        )
        table_path.write_text(table_source)
        (project / "comma.table").write_text('"name","value"\n"first",00123\n')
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
            point = ui.control("spreadsheet-link:A1")
            ui.move_pointer(*point)
            ui.layout(
                lambda state: state.get("cursor") == "PointingHand",
                "Workbook link had no hand cursor",
            )
            ui.click("spreadsheet-link:A1", mouse_button=3)
            ui.click("spreadsheet-copy-link")
            ui.wait(
                lambda: ui.clipboard() == "https://example.com/guide",
                "Workbook hyperlink lost its destination",
            )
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
            csv_preview(ui, csv_path, csv_source)
            r_table_preview(ui, table_path, table_source)
        print(
            f"{label}: workbook and CSV/TSV/R tables, cell edits, shared undo, copy/find, resizing, fullscreen, reload and saving passed."
        )


if __name__ == "__main__":
    run()
