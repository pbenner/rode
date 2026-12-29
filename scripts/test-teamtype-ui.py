#!/usr/bin/env python3
"""Native Teamtype edits, autosave checkpoints, cursor rendering and failure recovery."""

import json
import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/teamtype-ui")
from fixture_events import release_gate
from ui_fixture import native_session, project_args
from ui_harness import (
    BINARY,
    fixture_directory,
    fixture_environment,
    key,
    read_json_lines,
    screenshot,
    text,
    write_python_launcher,
)

REMOTE = os.environ.get("RODE_TEAMTYPE_UI_REMOTE") == "1"


def run():
    with fixture_directory(prefix="rode-teamtype-ui-") as base:
        env = fixture_environment(base)
        project = base / "project"
        project.mkdir()
        source = project / "sample.txt"
        original = "initial\n"
        source.write_text(original)
        (project / "other.txt").write_text("other\n")
        program = project / "teamtype-fixture"
        write_python_launcher(program, (ROOT / "tests/fixtures/teamtype.py").read_text())
        manifest = base / "config/rode/extensions/pbenner.teamtype.json"
        manifest.parent.mkdir(parents=True)
        manifest.write_bytes(
            subprocess.check_output([BINARY.with_name("rode-teamtype"), "--manifest"], timeout=10)
        )
        preferences = base / "data/rode/app.ron"
        preferences.parent.mkdir(parents=True)
        preferences.write_text(
            json.dumps(
                dict(
                    extension_preferences=json.dumps(
                        {
                            "pbenner.teamtype": dict(
                                enabled=True, settings=dict(teamtype=str(program))
                            )
                        }
                    )
                )
            )
        )
        calls = project / "teamtype-rpc.jsonl"

        def commands():
            return read_json_lines(calls)

        with release_gate(project / "teamtype-events") as peer:
            with native_session(
                project_args(project, remote=REMOTE), env, project, "ssh" if REMOTE else "local"
            ) as ui:
                ui.open_file(source.name)
                ui.source(original)
                ui.command("Teamtype: Collaboration")
                ui.click("collaboration-connect")
                ui.control("collaboration-ready")
                ui.wait(
                    lambda: any(call.get("method") == "open" for call in commands()),
                    "Source was not opened in Teamtype",
                )
                ui.command("Navigation: Focus editor")
                ui.document(source)
                ui.value("collaboration-peer-name", "Partner")
                key("End", ("Control_L",))
                text("local change\n")
                expected = original + "local change\n"
                ui.source(expected)
                ui.wait(
                    lambda: source.read_text() == expected,
                    "Local edit did not reach Teamtype's disk copy",
                )
                ui.control("source-editor-saved")
                key("s", ("Control_L",))
                ui.control("source-editor-saved")
                replacement = "peer λ 😀\n" + expected
                peer.write(
                    (
                        json.dumps(dict(action="replace", uri=source.as_uri(), content=replacement))
                        + "\n"
                    ).encode()
                )
                ui.source(replacement)
                ui.control("source-editor-saved")
                key("z", ("Control_L",))
                ui.source(replacement)
                assert source.read_text() == replacement, "Undo reverted a peer's changes"
                peer.write(
                    (json.dumps(dict(action="hold-close", uri=source.as_uri())) + "\n").encode()
                )
                ui.wait(
                    lambda: any(call.get("method") == "hold-close" for call in commands()),
                    "Fixture did not arm the close acknowledgement gate",
                )
                key("w", ("Control_L",))
                ui.wait(
                    lambda: any(call.get("method") == "close" for call in commands()),
                    "Closed source remained attached to Teamtype",
                )
                ui.open_file(source.name)
                ui.source(replacement)
                ui.command("Teamtype: Collaboration")
                ui.control("collaboration-ready")
                assert sum(call.get("method") == "open" for call in commands()) == 1
                peer.write(
                    (json.dumps(dict(action="release-close", uri=source.as_uri())) + "\n").encode()
                )
                ui.wait(
                    lambda: sum(call.get("method") == "open" for call in commands()) == 2,
                    "Reopened source did not attach after the close acknowledgement",
                )
                ui.command("Navigation: Focus editor")
                ui.source(replacement)
                ui.resize(640, 900)
                ui.command("Teamtype: Collaboration")
                ui.control("collaboration-ready")
                screenshot(ui.window, "collaboration-compact.png")
                ui.resize(1380, 900)
                screenshot(ui.window, "collaboration-wide.png")
                ui.click("collaboration-disconnect")
                ui.control("collaboration-offline")
                ui.command("Navigation: Focus editor")
                ui.source(replacement)
                assert source.read_text() == replacement
                ui.command("Teamtype: Collaboration")
                ui.click("collaboration-connect")
                ui.control("collaboration-ready")
                ui.wait(
                    lambda: sum(call.get("method") == "open" for call in commands()) == 3,
                    "Reconnect reused stale document state",
                )
                peer.write(b'{"action":"exit"}\n')
                ui.control("collaboration-offline")
                ui.control("notice-dismiss")
                ui.click("notice-dismiss")
                ui.command("Navigation: Focus editor")
                ui.source(replacement)
                ui.absent("notice-dismiss")
                assert source.read_text() == replacement
        print(
            "Teamtype UI: edits, checkpoints, cursors, undo boundary, close/reopen ordering, resizing, reconnect and daemon failure passed."
        )


if __name__ == "__main__":
    run()
