#!/usr/bin/env python3
"""Installed text-notebook codecs use native kernels and protected source saves."""

import json
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
QUARTO = (
    bool(os.environ.get("RODE_NOTEBOOK_FORMAT_PROVIDER"))
    or os.environ.get("RODE_NOTEBOOK_FORMAT_CASE") == "quarto"
)
REMOTE = os.environ.get("RODE_NOTEBOOK_FORMAT_REMOTE") == "1"
os.environ["RODE_UI_ARTIFACTS"] = str(
    ROOT
    / "target/notebook-formats-ui"
    / ("quarto" if QUARTO else "codec")
    / ("ssh" if REMOTE else "local")
)
from ui_fixture import native_session, project_args
from ui_harness import BINARY, fixture_directory, fixture_environment, key, screenshot


def run():
    with fixture_directory(prefix="rode-notebook-formats-") as base:
        env = fixture_environment(base)
        renderer = os.environ.get("RODE_TEST_QUARTO")
        if renderer:
            env["QUARTO_PYTHON"] = os.environ["RODE_TEST_JUPYTER"]
        project = base / "project"
        project.mkdir()
        (project / ".venv").symlink_to(Path(os.environ["RODE_TEST_JUPYTER"]).parent.parent)
        original = "print('format codec execution')\n"
        source = project / "demo.qnb"
        source.write_text(original)
        manifest = base / "config/rode/extensions/test.notebook.json"
        manifest.parent.mkdir(parents=True)
        provider = os.environ.get("RODE_NOTEBOOK_FORMAT_PROVIDER")
        quarto = QUARTO
        if quarto:
            if not provider and REMOTE:
                # The private SSH fixture shares this source tree. An installed
                # override selects the transferred build instead of host tools.
                provider = str(BINARY.with_name("rode-quarto"))
            # Optional explicit providers also exercise installed overrides.
            if provider:
                import subprocess

                manifest.write_bytes(subprocess.check_output([provider, "--manifest"], timeout=20))
            extension = "pbenner.quarto"
            source = project / "demo.qmd"
            original = "---\ntitle: Notebook codec\njupyter: python3\n---\n\n```{python}\nprint('format codec execution')\n```\n"
            source.write_text(original)
        else:
            alias = source
            source = project / "canonical.ipynb"
            source.write_text(original)
            alias.unlink()
            alias.symlink_to(source.name)
            extension = "test.notebook"
            manifest.write_text(
                json.dumps(
                    dict(
                        api=1,
                        id=extension,
                        name="Notebook codec",
                        version="1",
                        description="Native codec fixture",
                        tool=dict(
                            program=sys.executable,
                            args=[str(ROOT / "tests/fixtures/notebook_format.py")],
                            notebooks=["qnb"],
                            commands=[dict(id="test.task", title="Run task", input="file")],
                        ),
                    )
                )
            )
        with native_session(
            project_args(project, remote=REMOTE),
            env,
            project,
            "formats",
        ) as ui:
            key("x", ("Control_L", "Shift_L"))
            ui.fill("extension-filter", extension)
            ui.click(f"extension-toggle:{extension}")
            if quarto and renderer:
                ui.click(f"extension-edit-settings:{extension}")
                ui.click("extension-settings-json")
                ui.fill("extension-settings-json", json.dumps({"quarto": renderer}))
                ui.click("extension-save-settings")
            key("Escape")
            if quarto:
                ui.open_file(source.name)
            else:
                ui.command("Open file by path")
                ui.fill_path(alias.name)
                key("Return")
                ui.absent("file-dialog-path")
                ui.document(source, focused=False)
            state = ui.layout(lambda s: s.get("notebook") is not None, "Text notebook did not open")
            assert source.read_text() == original
            assert all(c["execution_count"] is None for c in state["notebook"]["cells"])
            ui.command("Notebook: Run all cells")
            ui.layout(
                lambda s: (
                    (book := s.get("notebook")) is not None
                    and not book["busy"]
                    and any(
                        c["execution_count"] is not None
                        for c in book["cells"]
                        if c["kind"] == "code"
                    )
                ),
                "Text notebook cells did not execute",
                timeout=45,
            )
            key("s", ("Control_L",))
            ui.layout(
                lambda s: (s.get("notebook") or {}).get("saved") is True,
                "Encoded save was not acknowledged",
            )
            assert source.read_text() == original, (
                "Saving outputs replaced text source or changed unedited chunks"
            )
            current = ui.layout()["notebook"]
            code_cell = next(c for c in current["cells"] if c["kind"] == "code")
            ui.click(f"notebook-cell:{code_cell['uid']}")
            ui.fill(f"notebook-cell:{code_cell['uid']}", "print('edited codec cell')")
            key("s", ("Control_L",))
            ui.layout(
                lambda s: (s.get("notebook") or {}).get("saved") is True,
                "Edited codec save was not acknowledged",
            )
            original = original.replace(
                "print('format codec execution')", "print('edited codec cell')"
            )
            # Native TextEdit leaves the changed cell without its original final newline.
            if not quarto:
                original = original.rstrip("\n")
            assert source.read_text() == original
            screenshot(ui.window, "text-notebook.png")
            # The format can disappear while a document remains open. Its next save
            # must fail safely instead of writing internal nbformat JSON to disk.
            key("x", ("Control_L", "Shift_L"))
            ui.fill("extension-filter", extension)
            ui.click(f"extension-toggle:{extension}")
            key("Escape")
            ui.command("Notebook: Run all cells")
            ui.layout(
                lambda s: (
                    (b := s.get("notebook"))
                    and not b["busy"]
                    and any(c["execution_count"] == 2 for c in b["cells"] if c["kind"] == "code")
                ),
                "Second run did not update outputs",
                timeout=45,
            )
            key("s", ("Control_L",))
            ui.notice(
                "The notebook's format extension is unavailable or the destination format does not match. Enable it, or Save As .ipynb.",
                first_line=True,
            )
            assert source.read_text() == original, "Disabled codec overwrote source"
            ui.dismiss_notice()
            ui.layout(
                lambda s: (s.get("notebook") or {}).get("saved") is False,
                "Disabled codec accepted a false save acknowledgement",
            )
            key("x", ("Control_L", "Shift_L"))
            ui.fill("extension-filter", extension)
            ui.click(f"extension-toggle:{extension}")
            key("Escape")
            key("s", ("Control_L",))
            ui.layout(
                lambda s: (s.get("notebook") or {}).get("saved") is True,
                "Re-enabled codec did not save",
            )
            assert source.read_text() == original
            if quarto and renderer:
                ui.command("Quarto: Render document as HTML")
                html = source.with_suffix(".html")
                ui.wait(
                    lambda: (
                        html.exists()
                        and "edited codec cell" in (body := html.read_text())
                        and body.rstrip().endswith("</html>")
                    ),
                    "Quarto did not render the open notebook",
                    timeout=60,
                )
            if not quarto:
                ui.command("Notebook codec: Run task")
                ui.wait(
                    (project / "extension-task.done").exists,
                    "Extension terminal task did not execute",
                )
            print(
                "Text notebook: direct cells, native execution, lossless source saves and disabled-codec protection passed."
            )


if __name__ == "__main__":
    run()
