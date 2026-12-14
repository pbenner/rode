#!/usr/bin/env python3
"""Attach local images/documents, queue snapshots and inspect real protocol payloads."""

import hashlib
import json
import os
import shutil
import struct
import subprocess
import sys
import zlib
from pathlib import Path

os.environ["RODE_UI_ARTIFACTS"] = str(
    Path(__file__).resolve().parent.parent / "target/agent-attachments-ui"
)
from ui_fixture import project_args
from ui_harness import (
    ARTIFACTS,
    ROOT,
    NativeUI,
    close_window,
    fixture_directory,
    fixture_environment,
    focus_window,
    key,
    read_json_lines,
    screenshot,
    stop_fixture_agents,
    stop_process,
    wait_for_project,
    wait_for_window,
)

with fixture_directory(prefix="rode-attach-ui-") as base:
    project = base / "project"
    project.mkdir()
    fixture = (ROOT / "tests/fixtures/persistent_agent.py").read_text()
    fixture = fixture.replace(
        "    message = json.loads(line)\n",
        '    message = json.loads(line)\n    with (root / "agent-rpc.jsonl").open("a") as log:\n        log.write(json.dumps(message) + "\\n")\n',
    )
    (project / "agent.py").write_text(fixture)
    (project / "agent.py").chmod(0o755)
    # Attachments live outside the project, like images picked from the desktop for SSH chats.
    image = base / "image.png"

    def chunk(kind, data):
        return (
            struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
        )

    image.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(b"\x00\xff\x00\x00\xff"))
        + chunk(b"IEND", b"")
    )
    document = base / "notes.md"
    snapshot = "Native document snapshot λ\n" * 200000 + "COMPLETE-END"
    assert len(snapshot.encode()) > 4 * 1024 * 1024
    document.write_text(snapshot)
    queued = base / "queued.txt"
    queued.write_text("Queued snapshot")
    copied = base / "copied λ document.txt"
    copied.write_text("Copied file snapshot")
    binary = base / "unsupported.bin"
    binary.write_bytes(b"binary\x00contents")
    pdf = base / "pages.pdf"
    shutil.copy2(ROOT / "tests/fixtures/pages.pdf", pdf)
    environment = fixture_environment(base)
    config = base / "data/rode"
    config.mkdir(parents=True)
    remote = os.environ.get("RODE_AGENT_ATTACHMENTS_UI_REMOTE") == "1"
    profile = json.dumps(
        [
            "SSH rode-test" if remote else "LOCAL",
            str(project),
            os.environ["RODE_TEST_SSH_CONFIG"] if remote else "",
        ],
        separators=(",", ":"),
    )
    (config / "app.ron").write_text(
        json.dumps({"agent_preferences": json.dumps({profile: {"codex": "./agent.py"}})})
    )
    log_path = ARTIFACTS / "attachments.log"
    clipboard_owners = []
    with log_path.open("w") as log:
        process = subprocess.Popen(
            project_args(project, remote=remote), env=environment, stdout=log, stderr=log
        )
        window = None
        ui = None
        try:

            def turns():
                return [
                    call["params"]["input"]
                    for call in read_json_lines(project / "agent-rpc.jsonl")
                    if call.get("method") == "turn/start"
                ]

            def attachment(path):
                return "agent-attachment:" + hashlib.sha256(path.name.encode()).hexdigest()

            def clipboard(data, target):
                owner = subprocess.Popen(
                    ["xclip", "-selection", "clipboard", "-t", target, "-quiet"],
                    stdin=subprocess.PIPE,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                clipboard_owners.append(owner)
                owner.stdin.write(data)
                owner.stdin.close()

                def ready():
                    try:
                        return (
                            subprocess.check_output(
                                ["xclip", "-selection", "clipboard", "-t", target, "-o"],
                                timeout=3,
                                stderr=subprocess.DEVNULL,
                            )
                            == data
                        )
                    except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
                        return False

                ui.wait(
                    ready,
                    "Native clipboard contents were not ready",
                )

            def paste_files(*paths):
                clipboard(
                    ("\r\n".join(path.as_uri() for path in paths) + "\r\n").encode(),
                    "text/uri-list",
                )
                ui.click("agent-composer")
                key("v", ("Control_L",))

            def attach(path):
                ui.click("agent-attach")
                ui.fill_path(path)
                key("Return")
                ui.absent("file-dialog-path")
                ui.control(attachment(path))

            def send(message):
                ui.click("agent-composer")
                ui.fill("agent-composer", message)
                ui.control("agent-send")
                before = ui.layout()["pass"]
                key("Return")
                ui.control("agent-composer-empty", after_pass=before)

            window = wait_for_window(process, log_path)
            wait_for_project(window, process, log_path, project)
            focus_window(window)
            ui = NativeUI(window, process, log_path, base / "ui-state.json", project)
            key("a", ("Control_L", "Shift_L"))
            ui.control("agent-composer")
            # Plain copied paths and URLs remain text, rather than attaching
            # arbitrary files mentioned by a document or terminal selection.
            ui.click("agent-composer")
            literal = image.as_uri() + "\nordinary pasted text λ"
            clipboard(literal.encode(), "UTF8_STRING")
            key("v", ("Control_L",))
            ui.value("agent-composer-value", literal)
            key("a", ("Control_L",))
            key("BackSpace")
            ui.control("agent-composer-empty")
            for method in ("keyboard", "menu"):
                clipboard(image.read_bytes(), "image/png")
                if method == "keyboard":
                    key("v", ("Control_L",))
                else:
                    ui.click("agent-composer", mouse_button=3)
                    ui.click("text-menu-paste")
                    ui.absent("text-menu-paste")
                ui.control(attachment(Path("clipboard.png")))
                ui.control("agent-composer-empty")
                screenshot(ui.window, method + "-image-attached.png")
                ui.click("agent-attachment-remove:0")
                ui.absent(attachment(Path("clipboard.png")))
            attach(image)
            # A failed multi-file paste is atomic and retains the earlier image.
            paste_files(document, binary)
            ui.control("agent-attachment-error")
            ui.control(attachment(image))
            ui.absent(attachment(document))
            paste_files(document, copied)
            ui.control(attachment(document))
            ui.control(attachment(copied))
            ui.control("agent-composer-empty")
            document.write_text("Changed after attaching")
            screenshot(ui.window, "ready-to-send.png")
            send("Inspect these files")
            ui.wait(lambda: len(turns()) == 1, "Attached message did not reach the agent")
            first = turns()[0]
            assert first[0]["text"] == "Inspect these files"
            assert sum(block.get("type") == "image" for block in first) == 1
            assert any(block.get("text", "").endswith(snapshot) for block in first)
            assert any(block.get("text", "").endswith("Copied file snapshot") for block in first)
            root_ui = ui
            ui.click("workspace-detach-tab:Chat")
            ui = root_ui.child_window("RODE · Chat")
            ui.click("agent-composer")
            clipboard(image.read_bytes(), "image/png")
            key("v", ("Control_L",))
            ui.control(attachment(Path("clipboard.png")))
            attach(pdf)
            attach(queued)
            screenshot(ui.window, "queued-files-draft.png")
            send("Follow-up with documents")
            digest = hashlib.sha256(b"Follow-up with documents").hexdigest()
            ui.control("agent-queue-0-value:" + digest)
            queued.write_text("Changed after queuing")
            assert len(turns()) == 1, "Queued attachments interrupted the active turn"
            screenshot(ui.window, "queued-files.png")
            (project / "continue").write_text("")
            ui.wait(lambda: len(turns()) == 2, "Queued attachments did not dispatch")
            second = turns()[1]
            assert second[0]["text"] == "Follow-up with documents"
            assert any(block.get("text", "").endswith("Queued snapshot") for block in second)
            assert any("Attached document: pages.pdf" in block.get("text", "") for block in second)
            assert sum(block.get("type") == "image" for block in second) == 1
            assert not any("Changed after" in block.get("text", "") for block in second)
            ui.control("agent-idle")
            screenshot(ui.window, "sent-files.png")
            ui.click("workspace-reattach:Chat")
            ui = root_ui
            ui.click("agent-composer")
            clipboard(b"Paste after reattaching", "UTF8_STRING")
            key("v", ("Control_L",))
            ui.value("agent-composer-value", "Paste after reattaching")
            close_window(window, process)
            print(
                "Native attachments: clipboard images/files, text paste, atomic failures, detached/reattached Chat, picker/PDF payloads and immutable queued snapshots passed."
            )
        except BaseException:
            if window and process.poll() is None:
                screenshot(ui.window if ui is not None else window, "failure.png")
            raise
        finally:
            stop_process(process)
            for owner in clipboard_owners:
                if owner.poll() is None:
                    owner.terminate()
                    owner.wait(timeout=5)
            if not stop_fixture_agents(environment, project) and sys.exc_info()[0] is None:
                raise AssertionError("The fixture's agent service did not clean up")
