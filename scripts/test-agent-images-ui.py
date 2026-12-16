#!/usr/bin/env python3
"""Inline project-host images in Codex/Claude replies, including errors and reload."""

import hashlib
import os
import shutil
import struct
import subprocess
import sys
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/agent-images-ui")
from ui_fixture import native_session, project_args
from ui_harness import fixture_directory, fixture_environment, key, stop_fixture_agents


def control(name, value):
    return name + ":" + hashlib.sha256(value.encode()).hexdigest()


def png(path):
    def chunk(kind, value):
        return (
            struct.pack(">I", len(value))
            + kind
            + value
            + struct.pack(">I", zlib.crc32(kind + value))
        )

    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", 240, 120, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress((b"\0" + b"\xe0\x28\x40\xff" * 240) * 120))
        + chunk(b"IEND", b"")
    )


def run(provider, executable):
    remote = os.environ.get("RODE_AGENT_IMAGES_REMOTE") == "1"
    label = provider.lower() + ("-ssh" if remote else "-local")
    with fixture_directory(prefix="rode-chat-images-") as base:
        project = base / "project"
        (project / "plots").mkdir(parents=True)
        image = project / "plots/result λ.png"
        missing = project / "missing.png"
        png(image)
        shutil.copy2(ROOT / "tests/fixtures/agent.py", project / "agent.py")
        (project / "agent.py").chmod(0o700)
        source = "Before the plot.\n\n![Plot λ](plots/result%20%CE%BB.png)\n\nAfter the plot.\n\n![Missing](missing.png)"
        (project / "markdown-response.md").write_text(source)
        environment = fixture_environment(base)
        try:
            with native_session(
                project_args(project, remote=remote), environment, project, label
            ) as ui:
                key("a", ("Control_L", "Shift_L"))
                ui.control("agent-composer")
                if provider != "Codex":
                    ui.click("agent-provider-menu")
                    ui.click("agent-provider-" + provider)
                ui.click("agent-settings")
                ui.edit(executable, "./agent.py")
                ui.click("agent-settings")
                ui.edit("agent-composer", "markdown-tables")
                ui.press("agent-composer", "Return")
                body = control("agent-response", source)
                ready = control("agent-image-ready", str(image))
                failed = control("agent-image-error", str(missing))
                ui.control(body)
                ui.control("agent-idle")
                for width in (1380, 640, 1380):
                    ui.resize(width, 900)
                    ui.scroll_to_control(
                        control("agent-image", str(image)), over=body, direction="up"
                    )
                    ui.control(ready)

                    def painted():
                        pixels = ui.pixels(label + "-picture.png", ready)
                        return (
                            sum(
                                rgb == (224, 40, 64)
                                for rgb in zip(pixels.rgb[::3], pixels.rgb[1::3], pixels.rgb[2::3])
                            )
                            > 100
                        )

                    ui.wait(painted, "The reply's image pixels did not appear")
                ui.scroll_to_control(failed, over=body)
                shutil.copy2(image, missing)
                ui.click(failed, mouse_button=3)
                ui.click("agent-image-reload")
                ui.control(control("agent-image-ready", str(missing)))
                copy = control("agent-copy-response", source)
                ui.scroll_to_control(copy, over=body, direction="up")
                sentinel = f"Waiting for {label} image reply copy"
                subprocess.run(
                    ["xclip", "-selection", "clipboard"],
                    input=sentinel,
                    text=True,
                    check=True,
                    timeout=5,
                )
                ui.wait(lambda: ui.clipboard() == sentinel, "Clipboard sentinel was not installed")
                ui.click(copy)
                ui.wait(
                    lambda: ui.clipboard() == source,
                    "Copy response lost picture links or surrounding text",
                )
                ui.scroll_to_control(ready, over=body)
                ui.click(ready)
                ui.control("image-preview")
                ui.control(control("active-document", str(image)))
        finally:
            if not stop_fixture_agents(environment, project) and sys.exc_info()[0] is None:
                raise AssertionError("The image fixture's agent did not stop")
    print(
        f"{label}: inline pictures, resizing, copy, failed reads, reload and image viewer passed.",
        flush=True,
    )


for provider, executable in [
    ("Codex", "agent-codex-executable"),
    ("Claude", "agent-claude-executable"),
]:
    run(provider, executable)
