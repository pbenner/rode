#!/usr/bin/env python3
"""Native notebook execution, protected saves and cell editing, locally and over SSH."""

import base64
import errno
import hashlib
import json
import os
import shutil
import struct
import subprocess
import sys
from pathlib import Path

from fixture_support import private_directory

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/notebook-ui")
from test_capabilities import skip
from ui_fixture import native_session, project_args
from ui_harness import (
    ARTIFACTS,
    BINARY,
    click,
    fixture_directory,
    fixture_environment,
    key,
    mouse_button,
    screenshot,
    text,
    wait_for_effect,
)

PYTHON = Path(
    os.environ.get("RODE_TEST_JUPYTER", ROOT / "target/notebook-env/bin/python")
).absolute()
SANDBOX_BACKEND = os.environ.get("RODE_TEST_SANDBOX_BACKEND", "bwrap")


def stop_fixture_kernels(environment, project):
    """Clean up only this project's runtimes, including after a persistence assertion fails.

    RODE forwards the fixture's explicit service directory to the local SSH
    peer. Use that captured directory for both transports, never a user service.
    """
    runtime = environment.get("RODE_SESSION_DIR")
    if not runtime or not Path(runtime).resolve().is_relative_to(project.parent.resolve()):
        raise ValueError("Kernel cleanup requires a service under the private fixture root")
    if not Path(runtime).exists():
        return

    def request(action, **values):
        reply = subprocess.run(
            [str(BINARY), "--session-service", "request"],
            input=json.dumps(dict(action=action, **values)).encode(),
            env=environment,
            capture_output=True,
            timeout=10,
        )
        result = json.loads(reply.stdout) if reply.returncode == 0 else None
        if result is None or result["kind"] == "error":
            detail = result or reply.stderr.decode(errors="replace").strip() or reply.returncode
            if action == "end_runtime":
                # Foreground work and its service may exit between discovery
                # and End. Accept that race only after verifying this ID is gone.
                assert all(i["id"] != values["id"] for i in request("runtimes")), detail
                return []
            raise AssertionError(f"Notebook fixture cleanup {action} failed: {detail}")
        return result.get("data", [])

    for runtime in request("runtimes"):
        if runtime["root"] == str(project):
            request("end_runtime", id=runtime["id"], policy=runtime["policy"])
    wait_for_effect(
        lambda: not any(i["root"] == str(project) for i in request("runtimes")),
        "Notebook fixture kernels did not finish shutting down",
        timeout=15,
    )


def notebook(ui):
    return ui.layout(lambda state: state.get("notebook") is not None, "Notebook did not load")[
        "notebook"
    ]


def completed(ui, before, indices=None):
    """Observe completion; never press Save again while waiting for kernel results."""
    cells = before["cells"]
    indices = (
        indices
        if indices is not None
        else [i for i, cell in enumerate(cells) if cell["kind"] == "code"]
    )
    ui.layout(
        lambda state: (
            (current := state.get("notebook")) is not None
            and not current["busy"]
            and len(current["cells"]) == len(cells)
            and all(
                current["cells"][i]["execution_count"] is not None
                and current["cells"][i]["execution_count"] != cells[i]["execution_count"]
                for i in indices
            )
        ),
        "Notebook execution did not finish",
        timeout=45,
    )


def run_all(ui):
    before = notebook(ui)
    ui.command("Notebook: Run all cells")
    completed(ui, before)


def save(ui, path, check, message):
    key("s", ("Control_L",))
    ui.layout(
        lambda state: (state.get("notebook") or {}).get("saved") is True,
        "Notebook save was not acknowledged",
    )

    def saved():
        book = json.loads(path.read_text())
        return book if check(book) else None

    return ui.wait(saved, message)


def save_as(ui, name):
    key("s", ("Control_L", "Shift_L"))
    ui.fill_path(name)
    key("Return")
    ui.absent("file-dialog-path")
    ui.value("active-document", ui.project_root / name)
    ui.layout(
        lambda state: (state.get("notebook") or {}).get("saved") is True,
        "Notebook Save As was not acknowledged",
    )
    ui.wait((ui.project_root / name).exists, "Notebook Save As failed")


def search_navigation(ui, label="search"):
    # Search owns Enter until explicitly closed; navigating does not edit or execute.
    initial = notebook(ui)
    cells = initial["cells"]
    key("f", ("Control_L",))
    ui.fill("notebook-find", "counter")
    for trigger, at, start in [
        ("next", 1, 0),
        ("next", 2, 6),
        ("previous", 1, 0),
        ("shift-enter", 2, 6),
        ("enter", 1, 0),
    ]:
        if trigger in ("next", "previous"):
            ui.click("notebook-find-" + trigger)
        else:
            ui.press("notebook-find", "Return", ("Shift_L",) if trigger == "shift-enter" else ())
        ui.control(f"notebook-find-result:{cells[at]['uid']}:{start}:{start + 7}")
        ui.control("notebook-find", focused=True)
        after = notebook(ui)
        assert [c["source"] for c in after["cells"]] == [c["source"] for c in cells]
        assert [c["execution_count"] for c in after["cells"]] == [
            c["execution_count"] for c in cells
        ], "Find navigation executed a cell"
        assert not after["busy"], "Find navigation started cell execution"
    screenshot(ui.window, label + "-find.png")
    ui.press("notebook-find", "Escape")
    ui.absent("notebook-find")
    ui.control(f"notebook-cell:{cells[1]['uid']}", focused=True)


def execution(ui, source, original, label):
    ui.open_file("demo.ipynb")
    notebook(ui)
    ui.control("markdown-math-inline")
    ui.control("markdown-math-display")
    screenshot(ui.window, label + "-opened.png")
    search_navigation(ui, label)
    ui.click("notebook-settings")
    ui.control("notebook-settings-panel")
    ui.resize(850, 560)
    ui.scroll_to_control("notebook-output-budget", over="notebook-target")
    ui.value("notebook-output-budget-value", "256")
    ui.click("notebook-output-budget")
    ui.click("notebook-output-budget-64")
    ui.value("notebook-output-budget-value", "64")
    ui.click("notebook-output-budget")
    ui.click("notebook-output-budget-256")
    ui.value("notebook-output-budget-value", "256")
    ui.click("notebook-output-budget")
    ui.click("notebook-output-budget-custom")
    ui.edit("notebook-output-budget-custom-input", "0 TiB")
    ui.click("notebook-output-budget-apply")
    ui.control("notebook-output-budget-error")
    ui.value("notebook-output-budget-value", "256")
    ui.edit("notebook-output-budget-custom-input", "4 TiB")
    ui.press("notebook-output-budget-custom-input", "Return")
    ui.value("notebook-output-budget-value", str(4 * 1024 * 1024))
    screenshot(ui.window, label + "-custom-memory.png")
    ui.resize(1380, 900)
    screenshot(ui.window, label + "-settings.png")
    ui.click("notebook-settings")
    assert json.loads(source.read_text()) == original, "Opening a notebook changed its source"
    run_all(ui)
    book = save(
        ui,
        source,
        lambda book: (
            [c.get("execution_count") for c in book["cells"] if c["cell_type"] == "code"]
            == [1, 2, 3]
        ),
        "Notebook output was not saved",
    )
    assert any("image/png" in o.get("data", {}) for o in book["cells"][3]["outputs"])
    assert book["cells"][2]["outputs"][0]["text"] == "42\n", "Cells did not share kernel state"
    assert book["metadata"]["custom"] == original["metadata"]["custom"]
    assert book["cells"][0]["attachments"] == original["cells"][0]["attachments"]
    screenshot(ui.window, label + "-executed.png")

    # Find selects the matching source in the actual cell editor, including after scrolling.
    key("f", ("Control_L",))
    ui.fill("notebook-find", "plt.show()")
    key("Return")
    plot = notebook(ui)["cells"][3]
    ui.control("notebook-find", focused=True)
    key("Escape")
    ui.control(f"notebook-cell:{plot['uid']}", focused=True)
    ui.control("notebook-output-image")
    output_index = next(
        i for i, o in enumerate(book["cells"][3]["outputs"]) if "image/png" in o.get("data", {})
    )
    original_image = book["cells"][3]["outputs"][output_index]["data"]["image/png"]
    if isinstance(original_image, list):
        original_image = "".join(original_image)
    assert len(original_image) > 2 * 1024 * 1024, "Plot must exceed the old transport/preview limit"
    image_path = ui.project_root / "exported-plot.png"
    image_control = f"notebook-output-image:{plot['uid']}:{output_index}"
    pixels = base64.b64decode(original_image)
    width, height = struct.unpack(">II", pixels[16:24])
    ui.click("notebook-image-actual")
    ui.value("notebook-image-zoom-value", "100")
    ui.value("notebook-image-size", f"{width}x{height}")
    ui.click("notebook-image-zoom-in")
    ui.value("notebook-image-zoom-value", "125")
    ui.value("notebook-image-size", f"{width * 1.25:.0f}x{height * 1.25:.0f}")
    ui.click("notebook-image-zoom-out")
    ui.value("notebook-image-zoom-value", "100")
    ui.click("notebook-image-zoom")
    ui.press("notebook-image-zoom", "a", ("Control_L",))
    text("150")
    ui.press("notebook-image-zoom", "Return")
    ui.value("notebook-image-size", f"{width * 1.5:.0f}x{height * 1.5:.0f}")
    ui.click("notebook-image-fit-width")
    ui.resize(850, 560)
    ui.control("notebook-image-zoom-in")
    ui.click("notebook-image-fit")
    ui.resize(1380, 900)
    ui.control(image_control)
    assert json.loads(source.read_text()) == book, "Image sizing changed the notebook"
    # Seed text so a stale image clipboard cannot satisfy the copy assertion.
    ui.click(f"notebook-cell:{plot['uid']}")
    ui.copy(f"notebook-cell:{plot['uid']}", "".join(book["cells"][3]["source"]))
    ui.click(image_control, mouse_button=3)
    ui.control("notebook-image-menu-save")
    ui.click("notebook-image-menu-copy")

    def clipboard_image():
        try:
            reply = subprocess.run(
                ["xclip", "-selection", "clipboard", "-t", "image/png", "-o"],
                capture_output=True,
                timeout=1,
            )
            return (
                reply.stdout
                if reply.returncode == 0 and reply.stdout.startswith(b"\x89PNG")
                else None
            )
        except subprocess.TimeoutExpired:
            return None

    copied = ui.wait(clipboard_image, "Notebook image was not copied to the desktop clipboard")
    original_pixels = subprocess.check_output(
        ["convert", "-", "-depth", "8", "rgba:-"],
        input=base64.b64decode(original_image),
        timeout=5,
    )
    copied_pixels = subprocess.check_output(
        ["convert", "-", "-depth", "8", "rgba:-"], input=copied, timeout=5
    )
    assert copied_pixels == original_pixels, (
        "Clipboard image changed the plot's pixels or dimensions"
    )
    ui.click(image_control)
    ui.control(image_control, focused=True)
    key("F10", ("Shift_L",))
    ui.control("notebook-image-menu-copy")
    key("Escape")
    ui.absent("notebook-image-menu-copy")
    ui.click(image_control, mouse_button=3)
    screenshot(ui.window, label + "-image-menu.png")
    ui.click("notebook-image-menu-save")
    ui.value("file-dialog-path-value", f"demo-cell-4-output-{output_index + 1}.png")
    ui.resize(850, 560)
    ui.control("file-dialog-submit")
    ui.control("file-dialog-hidden")
    screenshot(ui.window, label + "-image-save.png")
    ui.fill_path(image_path.name)
    ui.value("file-picker-row", source)
    key("Return")
    ui.absent("file-dialog-path")
    ui.wait(image_path.exists, "Plot image was not saved on its project host")
    ui.resize(1380, 900)
    assert image_path.read_bytes() == base64.b64decode(original_image), (
        "Export changed the original image"
    )
    assert json.loads(source.read_text()) == book, "Image export changed the notebook"
    # Existing destinations stay intact and a failed export leaves the notebook usable.
    ui.dismiss_notice()
    ui.click(f"notebook-save-image:{plot['uid']}:{output_index}")
    ui.fill_path(str(image_path))
    key("Return")
    ui.notice("Image not saved: the destination already exists. Choose a new filename.")
    assert image_path.read_bytes() == base64.b64decode(original_image)
    ui.dismiss_notice()
    screenshot(ui.window, label + "-plot.png")
    key("f", ("Control_L",))
    ui.fill("notebook-find", "counter = 40")
    key("Return")
    first = notebook(ui)["cells"][1]
    ui.control("notebook-find", focused=True)
    key("Escape")
    ui.control(f"notebook-cell:{first['uid']}", focused=True)
    text("counter = 41")
    expected = "".join(original["cells"][1]["source"]).replace("counter = 40", "counter = 41")
    ui.value(f"notebook-cell:{first['uid']}-value", expected, focused=True)
    before = notebook(ui)
    key("Return", ("Shift_L",))
    completed(ui, before, [1])
    cells = notebook(ui)["cells"]
    ui.control(f"notebook-cell:{cells[2]['uid']}", focused=True)
    before = notebook(ui)
    key("Return", ("Shift_L",))
    completed(ui, before, [2])
    ui.control(f"notebook-cell:{cells[3]['uid']}", focused=True)
    before = notebook(ui)
    key("Return", ("Shift_L",))
    completed(ui, before, [3])
    ui.control(f"notebook-cell:{cells[3]['uid']}", focused=True)
    assert len(notebook(ui)["cells"]) == len(cells), "Last-cell execution added a cell"
    key("f", ("Control_L",))
    ui.fill("notebook-find", "counter = 41")
    key("Return")
    ui.control("notebook-find", focused=True)
    key("Escape")
    ui.control(f"notebook-cell:{first['uid']}", focused=True)
    before = notebook(ui)
    ui.command("Notebook: Run cell and select next")
    completed(ui, before, [1])
    ui.control(f"notebook-cell:{cells[2]['uid']}", focused=True)
    retained = save(
        ui,
        source,
        lambda book: "counter = 41" in book["cells"][1]["source"],
        "Cell edit / Shift+Enter was not saved",
    )
    # A new ready runtime, rather than a fixed delay, acknowledges the restart.
    previous_runtime = {
        control["name"]
        for control in ui.layout()["buttons"]
        if control["name"].startswith("notebook-kernel-runtime:")
    }
    assert previous_runtime, "Executed notebook has no host runtime identity"
    before = notebook(ui)
    ui.resize(850, 560)
    ui.click("notebook-restart")
    restarted = ui.layout(
        lambda state: (
            any(
                control["name"].startswith("notebook-kernel-runtime:")
                and control["name"] not in previous_runtime
                for control in state["buttons"]
            )
            and any(control["name"] == "notebook-kernel-ready" for control in state["buttons"])
        ),
        "Restart did not create a fresh ready kernel",
        timeout=45,
    )
    assert restarted["notebook"]["cells"] == before["cells"], "Restart changed notebook cells"
    screenshot(ui.window, label + "-kernel-restarted.png")
    ui.resize(1380, 900)
    save(ui, source, lambda book: book == retained, "Restart discarded notebook contents or output")
    # The result cell is selected; its old variable must be absent in the new kernel.
    ui.command("Notebook: Run cell and select next")
    completed(ui, before, [2])
    save(
        ui,
        source,
        lambda book: any(o.get("ename") == "NameError" for o in book["cells"][2]["outputs"]),
        "Restart retained variables from the old kernel",
    )
    run_all(ui)
    save(
        ui,
        source,
        lambda book: book["cells"][2]["outputs"][0]["text"] == "43\n",
        "Rerun did not use edited source",
    )


def execution_progress(ui, source, label):
    """Hold real cells at FIFO gates to observe progress without timing assumptions."""
    ui.open_file(source.name)
    before = notebook(ui)
    first, last = before["cells"][1], before["cells"][3]
    first_source = f"notebook-cell:{first['uid']}"
    last_source = f"notebook-cell:{last['uid']}"
    ui.command("Notebook: Run all cells")
    ui.wait(
        (ui.project_root / "progress-1.ready").exists,
        "First progress cell did not start",
        timeout=45,
    )
    ui.value("notebook-running-status", "Running cell 2 of 4")
    ui.control(f"notebook-running-cell:{first['uid']}")
    # Reading another cell must not change the execution indicator or force
    # scrolling back to the executing cell.
    key("f", ("Control_L",))
    ui.fill("notebook-find", "progress-2.ready")
    key("Return")
    ui.control("notebook-find", focused=True)
    key("Escape")
    ui.control(last_source, focused=True)
    ui.absent(f"notebook-running-cell:{first['uid']}")
    ui.value("notebook-running-status", "Running cell 2 of 4")
    screenshot(ui.window, label + "-running-offscreen.png")
    ui.hint("Show running cell")
    ui.press("notebook-show-running-cell", "Return")
    ui.control(first_source, focused=True)
    ui.control(f"notebook-running-cell:{first['uid']}")
    for width, height in [(850, 560), (320, 560), (1380, 900)]:
        ui.resize(width, height)
        ui.control("notebook-show-running-cell")
        state = ui.layout()
        controls = {control["name"]: control["rect"] for control in state["buttons"]}
        outer, inner = controls["notebook-toolbar"], controls["notebook-show-running-cell"]
        assert outer[0] <= inner[0] < inner[2] <= outer[2], (outer, inner)
        assert outer[1] <= inner[1] < inner[3] <= outer[3], (outer, inner)

    def release(number):
        def write_gate():
            try:
                descriptor = os.open(
                    ui.project_root / f"progress-{number}.release", os.O_WRONLY | os.O_NONBLOCK
                )
            except OSError as error:
                if error.errno == errno.ENXIO:
                    return False
                raise
            try:
                os.write(descriptor, b"continue")
            finally:
                os.close(descriptor)
            return True

        ui.wait(write_gate, f"Cell {number} did not reach its execution gate")

    release(1)
    ui.wait((ui.project_root / "progress-2.ready").exists, "Second progress cell did not start")
    ui.value("notebook-running-status", "Running cell 4 of 4")
    ui.control(first_source, focused=True)
    ui.absent(f"notebook-running-cell:{last['uid']}")
    ui.click("notebook-show-running-cell")
    ui.control(last_source, focused=True)
    ui.control(f"notebook-running-cell:{last['uid']}")
    ui.absent(f"notebook-running-cell:{first['uid']}")
    screenshot(ui.window, label + "-running-cell.png")
    release(2)
    completed(ui, before)
    ui.absent("notebook-show-running-cell")
    ui.absent(f"notebook-running-cell:{last['uid']}")
    save(
        ui,
        source,
        lambda book: (
            [book["cells"][i]["outputs"][0]["text"] for i in [1, 3]] == ["done 1\n", "done 2\n"]
        ),
        "Progress tracking changed execution results",
    )


def execution_modes(ui, source, secret, label):
    """Check real filesystem authority and confirmed mode changes through native input."""
    ui.open_file(source.name)
    notebook(ui)
    ui.click("notebook-settings")
    ui.click("notebook-mode")
    ui.control("notebook-mode-outside")
    choices = ui.layout()["buttons"]
    sandboxed = next(c["enabled"] for c in choices if c["name"] == "notebook-mode-sandbox")
    if not sandboxed:
        skip(
            SANDBOX_BACKEND,
            "Project sandbox unavailable; checking normal-mode notebook only",
            test=label,
        )
    key("Escape")
    initial = "sandbox" if sandboxed else "outside"
    ui.value("notebook-mode-value", initial)
    marker = ui.project_root / "mode-result.json"

    def run(counter, access):
        marker.unlink(missing_ok=True)
        ui.command("Notebook: Run all cells")
        ui.wait(marker.exists, "Kernel did not publish its execution mode", timeout=30)
        ui.control("notebook-kernel-ready", timeout=30)
        result = json.loads(marker.read_text())
        assert result == {"counter": counter, "access": access}, result
        return save(
            ui, source, lambda book: bool(book["cells"][0]["outputs"]), "Mode output not saved"
        )

    def stopped():
        ui.layout(
            lambda state: (
                not any(c["name"].startswith("notebook-kernel-runtime:") for c in state["buttons"])
            ),
            "Kernel did not stop",
        )

    def runtime():
        return next(
            c["name"]
            for c in ui.layout()["buttons"]
            if c["name"].startswith("notebook-kernel-runtime:")
        )

    before = run(1, "blocked" if sandboxed else secret.read_text())
    if sandboxed:
        previous = runtime()
        ui.click("notebook-mode")
        ui.click("notebook-mode-outside")
        ui.value("notebook-mode-value", "sandbox")
        ui.click("notebook-execution-cancel")
        assert runtime() == previous, "Cancelling replaced the kernel"
        run(2, "blocked")
        retained_cells = notebook(ui)["cells"]
        ui.click("notebook-mode")
        ui.click("notebook-mode-outside")
        ui.click("notebook-execution-confirm")
        ui.value("notebook-mode-value", "outside")
        stopped()
        assert notebook(ui)["cells"] == retained_cells, (
            "Changing execution mode discarded cell contents or output"
        )
        assert json.loads(source.read_text())["cells"][0]["source"] == before["cells"][0]["source"]
        run(1, secret.read_text())
        assert runtime() != previous, "Mode change reused the old kernel"
    # Persistence is independent of the project's sandbox, and reattachment
    # must recover exactly the selected outside mode rather than the project default.
    ui.scroll_to_control("notebook-persistence", over="notebook-mode")
    ui.click("notebook-persistence")
    ui.layout(lambda state: not state["notebook"]["busy"], "Persistence change did not finish")
    ui.click("notebook-detach")
    stopped()
    ui.click("notebook-reattach")
    ui.control("notebook-kernel-ready", timeout=30)
    run(2, secret.read_text())
    # Restart must retain outside mode even when the project remains sandboxed.
    previous = runtime()
    ui.click("notebook-restart")
    ui.layout(
        lambda state: any(
            c["name"].startswith("notebook-kernel-runtime:") and c["name"] != previous
            for c in state["buttons"]
        ),
        "Mode restart did not replace the kernel",
        timeout=30,
    )
    ui.control("notebook-kernel-ready", timeout=30)
    run(1, secret.read_text())
    screenshot(ui.window, label + "-outside-kernel.png")
    # Stop explicitly so this regression leaves no persistent host state.
    ui.click("notebook-menu")
    ui.click("notebook-shutdown")
    stopped()
    if sandboxed:
        ui.scroll_to_control("notebook-mode", over="notebook-persistence", direction="up")
        ui.click("notebook-mode")
        ui.click("notebook-mode-sandbox")
        ui.value("notebook-mode-value", "sandbox")
        run(1, "blocked")
        ui.click("notebook-menu")
        ui.click("notebook-shutdown")
        stopped()


def protected_saves(ui, source, label):
    external = json.loads(source.read_text())
    external["metadata"]["external"] = True
    source.write_text(json.dumps(external))
    run_all(ui)
    key("s", ("Control_L",))
    ui.notice(
        "Save conflict: this file changed on disk. Your edits are still open; "
        "use Save As to keep a separate copy, or close and reopen to load the disk version.",
        first_line=True,
    )
    assert json.loads(source.read_text()) == external, (
        "Notebook save conflict overwrote external data"
    )
    screenshot(ui.window, label + "-conflict.png")
    ui.dismiss_notice()
    save_as(ui, "copy.ipynb")
    copy = json.loads((ui.project_root / "copy.ipynb").read_text())
    assert "external" not in copy["metadata"], "Save As discarded the retained notebook buffer"
    assert copy["cells"][2]["outputs"][0]["text"] == "43\n"
    for source_mode, suffix in [(True, "json-source"), (False, "cells-restored")]:
        ui.command("Notebook: Toggle JSON source view")
        ui.layout(
            lambda state: (state.get("notebook") or {}).get("source_mode") is source_mode,
            "Notebook view did not switch",
        )
        screenshot(ui.window, label + "-" + suffix + ".png")


def insertion(ui, label):
    ui.open_file("notes.txt")
    ui.control("source-editor", focused=True)
    key("End", ("Control_L",))
    text("dirty_text")
    ui.source("preserve text\ndirty_text")
    ui.command("Notebook: New Jupyter notebook")
    notebook(ui)
    screenshot(ui.window, label + "-new.png")
    key("w", ("Control_L",))
    ui.control("guard-keep-editing")
    screenshot(ui.window, label + "-dirty-guard.png")
    ui.click("guard-keep-editing")
    save_as(ui, "new.ipynb")
    for button, index, value in [
        ("notebook-add-code", 1, "inserted_code = 7"),
        ("notebook-add-markdown", 2, "Inserted markdown"),
    ]:
        ui.click("notebook-insert")
        ui.click(button)
        current = ui.layout(
            lambda state: len((state.get("notebook") or {}).get("cells", [])) == index + 1,
            "Cell was not inserted",
        )["notebook"]
        name = f"notebook-cell:{current['cells'][index]['uid']}"
        ui.control(name, focused=True)
        text(value)
        ui.value(name + "-value", value, focused=True)
    target = ui.project_root / "new.ipynb"
    book = save(ui, target, lambda book: len(book["cells"]) == 3, "Cell insertion was not saved")
    assert [c["cell_type"] for c in book["cells"]] == ["code", "code", "markdown"]
    assert "inserted_code = 7" in "".join(book["cells"][1]["source"])
    assert "Inserted markdown" in "".join(book["cells"][2]["source"])
    screenshot(ui.window, label + "-inserted-cells.png")
    # The inline insertion control is distinct from the toolbar's append-after-selection action.
    ui.click("notebook-insert-markdown:0")
    current = ui.layout(
        lambda state: len((state.get("notebook") or {}).get("cells", [])) == 4,
        "Inline cell was not inserted",
    )["notebook"]
    name = f"notebook-cell:{current['cells'][1]['uid']}"
    ui.control(name, focused=True)
    text("Between cells")
    ui.value(name + "-value", "Between cells", focused=True)
    book = save(ui, target, lambda book: len(book["cells"]) == 4, "Inline insertion was not saved")
    assert [c["cell_type"] for c in book["cells"]] == ["code", "markdown", "code", "markdown"]
    assert "Between cells" in "".join(book["cells"][1]["source"])
    assert "inserted_code = 7" in "".join(book["cells"][2]["source"])
    screenshot(ui.window, label + "-between-cells.png")
    ui.open_file("notes.txt")
    ui.source("preserve text\ndirty_text")
    key("s", ("Control_L",))
    ui.control("source-editor-saved")
    assert (ui.project_root / "notes.txt").read_text() == "preserve text\ndirty_text"


def scrolling(ui, label):
    """Wide plots keep vertical wheel input and their size across texture eviction."""
    encoded = base64.b64encode((ui.project_root / "exported-plot.png").read_bytes()).decode()
    cells = []
    # Scroll until the earlier image actually leaves the viewport, rather
    # than inserting many repeated cells just to force it far away.
    for index in range(4):
        cells.append(
            dict(
                cell_type="code",
                metadata={},
                execution_count=None,
                source=f"# Scroll section {index}",
                outputs=[dict(output_type="display_data", data={"image/png": encoded}, metadata={})]
                if index in (0, 3)
                else [],
            )
        )
    source = ui.project_root / "scrolling.ipynb"
    original = json.dumps(dict(nbformat=4, nbformat_minor=5, metadata={}, cells=cells))
    source.write_text(original)
    ui.open_file(source.name)
    current = notebook(ui)["cells"]
    first, last = current[0]["uid"], current[-1]["uid"]
    image = f"notebook-output-image:{first}:0"
    ready = f"notebook-output-image-ready:{first}:0"
    ui.control(ready)
    ui.click("notebook-image-actual")
    ui.value("notebook-image-zoom-value", "100")
    point = ui.control(image, hovered=True)
    before = next(button["rect"][1] for button in ui.layout()["buttons"] if button["name"] == image)
    click(*point, button=5)
    ui.layout(
        lambda state: any(
            button["name"] == image and button["rect"][1] < before - 1
            for button in state["buttons"]
        ),
        "A wide plot consumed the notebook's vertical wheel input",
    )
    ui.scroll_to_control(f"notebook-output-image-ready:{last}:0", over=image, also_absent=(ready,))
    ui.absent(ready)
    ui.scroll_to_control(
        f"notebook-cell:{first}", over=f"notebook-output-image:{last}:0", direction="up"
    )
    ui.control(ready)
    ui.value("notebook-image-zoom-value", "100")
    settled = ui.layout(
        lambda state: not state.get("scrolling", False), "Notebook scrolling did not settle"
    )
    top = next(button["rect"][1] for button in settled["buttons"] if button["name"] == image)
    ui.control(ready, hovered=True)
    later = ui.layout(
        lambda state: state["pass"] > settled["pass"], "Notebook did not repaint its restored plot"
    )
    restored = next(button["rect"][1] for button in later["buttons"] if button["name"] == image)
    assert abs(top - restored) <= 1, "A restored plot moved the notebook after scrolling stopped"
    assert source.read_text() == original, "Scrolling changed the notebook's saved data"
    screenshot(ui.window, label + "-stable-scroll.png")


def animated_images(ui, label):
    """Saved MIME bundles and live IPython output use the same animated renderer."""
    project = ui.project_root
    image_path = project / "animation.gif"
    subprocess.run(
        [
            "convert",
            "-size",
            "160x90",
            "-delay",
            "80",
            "xc:red",
            "-delay",
            "30",
            "xc:lime",
            "-loop",
            "0",
            str(image_path),
        ],
        check=True,
        timeout=10,
    )
    encoded = base64.b64encode(image_path.read_bytes()).decode()
    source = project / "gif.ipynb"
    original = dict(
        nbformat=4,
        nbformat_minor=5,
        metadata={},
        cells=[
            dict(
                cell_type="code",
                metadata={},
                execution_count=None,
                source="from IPython.display import Image, display\n"
                "display(Image(filename='animation.gif'))\n",
                outputs=[
                    dict(
                        output_type="display_data",
                        metadata={},
                        data={
                            "image/gif": encoded,
                            "text/plain": "<IPython.core.display.Image object>",
                        },
                    )
                ],
            )
        ],
    )
    source.write_text(json.dumps(original))
    ui.open_file(source.name)
    uid = notebook(ui)["cells"][0]["uid"]
    ready = f"notebook-output-image-ready:{uid}:0"
    playback = f"notebook-image-animation:{uid}:0"

    def green(image):
        return (
            sum(
                g > 200 and r < 30 and b < 30
                for r, g, b in zip(image.rgb[::3], image.rgb[1::3], image.rgb[2::3])
            )
            > 10000
        )

    def red(image):
        return (
            sum(
                r > 200 and g < 30 and b < 30
                for r, g, b in zip(image.rgb[::3], image.rgb[1::3], image.rgb[2::3])
            )
            > 10000
        )

    ui.control(ready)
    ui.wait_pixels(
        label + "-notebook-gif-playing.png", ready, green, "Stored notebook GIF did not animate"
    )
    ui.click(playback + "-toggle")
    ui.control(playback + "-paused")
    frozen = ui.pixels(label + "-notebook-gif-paused.png", ready)
    ui.resize(850, 560)
    ui.wait_pixels(
        label + "-notebook-gif-paused-resized.png",
        ready,
        lambda image: image.rgb == frozen.rgb,
        "Paused GIF changed when resizing the notebook",
    )
    ui.resize(1380, 900)
    ui.click(playback + "-restart")
    ui.wait_pixels(
        label + "-notebook-gif-restarted.png",
        ready,
        red,
        "GIF restart did not show its first frame",
    )
    assert json.loads(source.read_text()) == original, "GIF playback changed notebook data"

    # Execute the user's actual IPython Image workflow, replacing the stored output.
    run_all(ui)
    ui.control(ready)
    ui.wait_pixels(
        label + "-notebook-gif-live.png", ready, green, "Live kernel GIF output did not animate"
    )
    book = save(
        ui,
        source,
        lambda book: (
            book["cells"][0]["execution_count"] is not None
            and any(
                o.get("data", {}).get("image/gif") == encoded for o in book["cells"][0]["outputs"]
            )
        ),
        "Saving notebook output lost the original GIF",
    )
    ui.click(f"notebook-save-image:{uid}:0")
    ui.value("file-dialog-path-value", "gif-cell-1-output-1.gif")
    ui.fill_path("exported-animation.gif")
    key("Return")
    ui.absent("file-dialog-path")
    exported = project / "exported-animation.gif"
    ui.wait(exported.exists, "Animated GIF was not saved on the project host")
    assert exported.read_bytes() == image_path.read_bytes(), "GIF export lost frames or timing"
    assert json.loads(source.read_text()) == book, "GIF export changed the notebook"
    screenshot(ui.window, label + "-notebook-gif.png")


def interactive_widgets(ui, label):
    project = ui.project_root
    (project / "widgets_setup.py").write_text(
        """import base64, io, json, os
os.environ['JUPYTER_WIDGETS_ECHO'] = '0'
from pathlib import Path
from PIL import Image as PILImage
import ipywidgets as w
from IPython.display import display
frames = []
for color in ('red', 'lime', 'blue'):
    buffer = io.BytesIO()
    PILImage.new('RGB', (160, 90), color).save(buffer, format='PNG')
    frames.append(buffer.getvalue())
picture = w.Image(value=frames[0], format='png')
slider = w.IntSlider(min=0, max=2, value=0, description='Frame', continuous_update=False)
play = w.Play(min=0, max=2, value=0, interval=400, repeat=True, description='Playback')
link = w.jslink((play, 'value'), (slider, 'value'))
def changed(change):
    picture.value = frames[change['new']]
slider.observe(changed, names='value')
button = w.Button(description='Last frame')
button.on_click(lambda _: setattr(picture, 'value', frames[2]))
box = w.VBox([picture, w.HBox([play, slider]), button])
display(box)
Path('widget-ids.json').write_text(json.dumps({
    'image': picture.model_id, 'slider': slider.model_id,
    'play': play.model_id, 'button': button.model_id,
}))
"""
    )
    source = project / "widgets.ipynb"
    source.write_text(
        json.dumps(
            dict(
                nbformat=4,
                nbformat_minor=5,
                metadata={},
                cells=[
                    dict(
                        cell_type="code",
                        metadata={},
                        execution_count=None,
                        outputs=[],
                        source="exec(open('widgets_setup.py').read())",
                    )
                ],
            )
        )
    )
    ui.open_file(source.name)
    run_all(ui)
    ids = json.loads((project / "widget-ids.json").read_text())
    image = f"notebook-widget-image-ready:{ids['image']}"
    slider = f"notebook-widget:{ids['slider']}"
    play = f"notebook-widget:{ids['play']}"

    def color(channel):
        def matches(image):
            return (
                sum(
                    pixel[channel] > 200
                    and all(c < 30 for at, c in enumerate(pixel) if at != channel)
                    for pixel in zip(image.rgb[::3], image.rgb[1::3], image.rgb[2::3])
                )
                > 10000
            )

        return matches

    ui.control(image)
    ui.wait_pixels(label + "-widget-first.png", image, color(0), "Widget Image did not render")
    point = ui.control(slider, hovered=True)
    mouse_button(*point, 1, True)
    try:
        ui.move_pointer(point[0] + 8, point[1])
    finally:
        mouse_button(point[0] + 8, point[1], 1, False)
    ui.value(f"notebook-widget-value:{ids['slider']}", "2")
    ui.value(f"notebook-widget-value:{ids['play']}", "2")
    ui.wait_pixels(
        label + "-widget-slider.png",
        image,
        color(2),
        "Slider callback did not update its image after cell completion",
    )
    ui.click(play)
    ui.control(f"notebook-widget-playing:{ids['play']}")
    ui.wait_pixels(
        label + "-widget-autoplay.png",
        image,
        color(1),
        "Play/jslink did not advance the slider and image",
    )
    ui.click(play)
    ui.control(f"notebook-widget-paused:{ids['play']}")
    ui.click(f"notebook-widget-restart:{ids['play']}")
    ui.value(f"notebook-widget-value:{ids['slider']}", "0")
    ui.wait_pixels(
        label + "-widget-restarted.png",
        image,
        color(0),
        "Widget restart did not update its linked slider",
    )
    ui.resize(850, 560)
    ui.control(play)
    ui.control(slider)
    ui.resize(1380, 900)
    ui.click(f"notebook-widget:{ids['button']}")
    ui.wait_pixels(
        label + "-widget-button.png", image, color(2), "Widget custom button callback did not run"
    )
    book = save(
        ui,
        source,
        lambda book: any(
            "application/vnd.jupyter.widget-state+json" in o.get("data", {})
            for o in book["cells"][0]["outputs"]
        ),
        "Widget state was not saved for replay",
    )
    snapshot = book["cells"][0]["outputs"][0]["data"]["application/vnd.jupyter.widget-state+json"]
    encoded = snapshot["state"][ids["image"]]["buffers"][0]["data"]
    save_button = next(
        b["name"] for b in ui.layout()["buttons"] if b["name"].startswith("notebook-save-image:")
    )
    ui.click(save_button)
    ui.fill_path("widget-frame.png")
    key("Return")
    ui.absent("file-dialog-path")
    exported = project / "widget-frame.png"
    ui.wait(exported.exists, "Widget image was not exported")
    assert exported.read_bytes() == base64.b64decode(encoded), "Widget export changed its pixels"
    screenshot(ui.window, label + "-widgets.png")


def selection_and_markdown(ui, label):
    project = ui.project_root
    notes = [
        "**Widget note** with $t_i$.\n\n![Frame](widget-frame.png)",
        "### First Markdown output\n\n![Frame](widget-frame.png)",
        "A **second** Markdown output.",
    ]
    (project / "selection-notes.json").write_text(json.dumps(notes))
    setup = """import json
from pathlib import Path
import ipywidgets as w
from IPython.display import Markdown, display
messages = json.loads(Path('selection-notes.json').read_text())
selection = w.SelectionSlider(options=[('Past', 0.0), ('Present', 0.25), ('Future', 2.0)], description='Time', continuous_update=False)
dropdown = w.Dropdown(options=[0.0, 0.25, 2.0], description='t')
def record(name):
    def changed(change):
        pending = Path(name + '.pending')
        pending.write_text(json.dumps(change['new']))
        pending.replace(name)
    return changed
selection.observe(record('selection-result.json'), names='value')
dropdown.observe(record('dropdown-result.json'), names='value')
notes = w.Output()
notes.append_display_data(Markdown(messages[0]))
display(w.VBox([selection, dropdown, notes]))
display(Markdown(messages[1]))
display(Markdown(messages[2]))
Path('selection-ids.json').write_text(json.dumps({'selection':selection.model_id, 'dropdown':dropdown.model_id}))
"""
    (project / "selection_setup.py").write_text(setup)
    source = project / "selection.ipynb"
    source.write_text(
        json.dumps(
            dict(
                nbformat=4,
                nbformat_minor=5,
                metadata={},
                cells=[
                    dict(
                        cell_type="code",
                        metadata={},
                        execution_count=None,
                        outputs=[],
                        source="exec(open('selection_setup.py').read())",
                    )
                ],
            )
        )
    )
    ui.open_file(source.name)
    run_all(ui)
    ids = json.loads((project / "selection-ids.json").read_text())
    for note in notes:
        ui.value("notebook-markdown-output-value", note)
    for index, note in enumerate(notes[:2]):
        preview = "notebook-markdown-output-value:" + hashlib.sha256(note.encode()).hexdigest()
        ui.wait_pixels(
            f"{label}-selection-markdown-{index}.png",
            preview,
            lambda image: (
                sum(
                    b > 200 and r < 30 and g < 30
                    for r, g, b in zip(image.rgb[::3], image.rgb[1::3], image.rgb[2::3])
                )
                > 8000
            ),
            "Linked Markdown image did not render on the project host",
        )
    for name in ("selection", "dropdown"):
        # Drag through the observed track's centre to the middle original
        # choice, whose value is 0.25 rather than its index or an interpolation.
        control = f"notebook-widget:{ids[name]}"
        point = ui.control(control, hovered=True)
        layout = ui.layout()
        track = next(button["rect"] for button in layout["buttons"] if button["name"] == control)
        width = (track[2] - track[0]) * layout["pixels_per_point"]
        start = (point[0] - max(1, round(width / 4)), point[1])
        mouse_button(*start, 1, True)
        try:
            ui.move_pointer(*point)
        finally:
            mouse_button(*point, 1, False)
        ui.value(f"notebook-widget-value:{ids[name]}", "1")
        result = project / f"{name}-result.json"
        ui.wait(
            lambda: result.exists() and json.loads(result.read_text()) == 0.25,
            f"{name} slider did not preserve the notebook's exact time value",
        )
    book = save(
        ui, source, lambda book: len(book["cells"][0]["outputs"]) == 3, "Rich output was not saved"
    )
    assert [o["data"]["text/markdown"] for o in book["cells"][0]["outputs"][1:]] == notes[1:]
    screenshot(ui.window, label + "-selection-markdown.png")


def run(remote=False):
    assert PYTHON.is_file(), (
        "Set RODE_TEST_JUPYTER to an interpreter with jupyter_client, ipykernel and matplotlib"
    )
    label = "ssh" if remote else "local"
    with fixture_directory(prefix="rode-notebook-ui-") as base:
        project = base / "project"
        project.mkdir()
        (project / ".venv").symlink_to(PYTHON.parent.parent)
        source = project / "demo.ipynb"
        progress_source = project / "progress.ipynb"
        progress_cells = [
            dict(cell_type="markdown", metadata={}, source="# Execution progress"),
            {},
            dict(
                cell_type="markdown",
                metadata={},
                source="\n".join(f"- Notebook section {i}" for i in range(100)),
            ),
            {},
        ]
        for number, at in [(1, 1), (2, 3)]:
            os.mkfifo(project / f"progress-{number}.release", 0o600)
            progress_cells[at] = dict(
                cell_type="code",
                metadata={},
                outputs=[],
                execution_count=None,
                source="from pathlib import Path\n"
                f"Path('progress-{number}.ready').write_text('ready')\n"
                f"with Path('progress-{number}.release').open() as gate:\n    gate.read()\n"
                f"print('done {number}')\n",
            )
        progress_source.write_text(
            json.dumps(dict(nbformat=4, nbformat_minor=5, metadata={}, cells=progress_cells))
        )
        shutil.copyfile(ROOT / "tests/fixtures/notebook.ipynb", source)
        original = json.loads(source.read_text())
        original["cells"][0]["source"].extend(
            ["\n\nInline $E=mc^2$.\n\n", "$$x_i^2 + y_i^2 = z_i^2$$\n"]
        )
        # A detailed wide plot crosses the former 1 MiB output and 2 MiB
        # preview/transport limits while fitting the existing viewport layout.
        original["cells"][3]["source"] = [
            "import matplotlib.pyplot as plt\n",
            "import numpy as np\n",
            "plt.figure(figsize=(20.48, 5.12), dpi=100)\n",
            "plt.axes([0, 0, 1, 1]); plt.axis('off')\n",
            "plt.imshow(np.random.default_rng(7).integers(0, 256, (512, 2048, 3), dtype=np.uint8), interpolation='nearest')\n",
            "plt.show()\n",
        ]
        # Include partial transparency so copying cannot silently premultiply
        # the clipboard's straight RGBA pixels and darken pasted plots.
        original["cells"][3]["source"].insert(
            -1, "plt.gcf().patch.set_alpha(0.5)\nplt.gca().patch.set_alpha(0.5)\n"
        )
        source.write_text(json.dumps(original))
        (project / "notes.txt").write_text("preserve text\n")
        secret = base / "outside-project"
        secret.write_text("outside-project-data")
        mode_source = project / "modes.ipynb"
        mode_book = json.loads((ROOT / "tests/fixtures/notebook.ipynb").read_text())
        mode_book["cells"] = [
            dict(
                cell_type="code",
                metadata={},
                outputs=[],
                execution_count=None,
                source="import json\nfrom pathlib import Path\n"
                "counter = globals().get('counter', 0) + 1\n"
                "try:\n"
                f"    access = Path({str(secret)!r}).read_text()\n"
                "except (PermissionError, FileNotFoundError):\n    access = 'blocked'\n"
                "pending = Path('mode-result.pending')\n"
                "pending.write_text(json.dumps(dict(counter=counter, access=access)))\n"
                "pending.replace('mode-result.json')\nprint(counter, access)\n",
            )
        ]
        mode_source.write_text(json.dumps(mode_book))
        environment = fixture_environment(base)
        # Frontend-owned state must work even when the kernel suppresses the
        # optional echo messages (also absent from older widget versions).
        environment["JUPYTER_WIDGETS_ECHO"] = "0"
        # IPython writes its profile on the execution host. Grant that fixture
        # directory explicitly while keeping the sibling access probe hidden.
        host_home = Path(os.environ["RODE_TEST_SSH_HOME"] if remote else environment["HOME"])
        # The execution host can have a different HOME from the desktop fixture.
        private_directory(host_home / ".cache")
        profile = host_home / ".ipython"
        profile.mkdir(exist_ok=True)
        font_caches = {
            host_home / ".cache/fontconfig",
            Path(environment["XDG_CACHE_HOME"]) / "fontconfig",
        }
        for cache in font_caches:
            cache.mkdir(parents=True, exist_ok=True)
        policy = {
            "enabled": True,
            "backend": SANDBOX_BACKEND,
            "read_write": sorted(str(path) for path in [profile, *font_caches]),
            # Landlock's no-network filter also blocks Jupyter's IPC bind().
            # This fixture tests filesystem authority; bwrap keeps network off.
            "share_network": SANDBOX_BACKEND == "landlock",
            "read_only": sorted({str(PYTHON.parent.parent), str(PYTHON.resolve().parent.parent)}),
        }
        host = ["rode-test", "", "", os.environ["RODE_TEST_SSH_CONFIG"], ""] if remote else None
        context = json.dumps([host, str(project)], separators=(",", ":"))
        config = base / "data/rode"
        config.mkdir()
        (config / "app.ron").write_text(
            json.dumps(
                {
                    "sandbox_defaults": json.dumps(policy),
                    "project_preferences": json.dumps({context: {"sandbox": policy}}),
                }
            )
        )
        try:
            args = project_args(project, remote=remote, sandbox=True)
            if remote and (backend := os.environ.get("RODE_NOTEBOOK_UI_SSH_BACKEND")):
                args += ["--ssh-backend", backend]
            with native_session(args, environment, project, label) as ui:
                if not os.environ.get("RODE_NOTEBOOK_UI_WIDGETS_ONLY"):
                    execution(ui, source, original, label)
                    protected_saves(ui, source, label)
                    insertion(ui, label)
                    execution_modes(ui, mode_source, secret, label)
                    execution_progress(ui, progress_source, label)
                    scrolling(ui, label)
                    animated_images(ui, label)
                interactive_widgets(ui, label)
                selection_and_markdown(ui, label)
        except BaseException:
            shutil.copyfile(source, ARTIFACTS / (label + "-failure.ipynb"))
            raise
        finally:
            failed = sys.exc_info()[0] is not None
            try:
                stop_fixture_kernels(environment, project)
            except Exception as error:
                if not failed:
                    raise
                print(f"Could not clean up notebook fixture kernels: {error}", file=sys.stderr)
    print(label + ": notebook execution, protected saves and cell editing passed")


if __name__ == "__main__":
    if not os.environ.get("RODE_NOTEBOOK_UI_REMOTE_ONLY"):
        run()
    if os.environ.get("RODE_TEST_SSH_CONFIG"):
        run(True)
