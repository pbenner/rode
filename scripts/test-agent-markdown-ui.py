#!/usr/bin/env python3
"""Verify selectable Markdown through every agent backend at native pane sizes."""

import hashlib
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/agent-markdown-ui")
from ui_fixture import native_session, project_args
from ui_harness import (
    display,
    fixture_directory,
    fixture_environment,
    key,
    move_pointer,
    screenshot,
    stop_fixture_agents,
    x11,
    xtest,
)

source = (ROOT / "tests/fixtures/agent-markdown.md").read_text()
expected = (ROOT / "tests/fixtures/agent-markdown.txt").read_text().removesuffix("\n")
equations = [
    (ROOT / "tests/fixtures" / name).read_text().rstrip()
    for name in ("flow-matching-equation.md", "modulo-equation.md")
]
source = source.rstrip() + "\n\n" + "\n\n".join(equations)
expected += "\n\n" + "\n\n".join(equations)
copy_button = "agent-copy-response:" + hashlib.sha256(source.encode()).hexdigest()
body = "agent-response:" + hashlib.sha256(source.encode()).hexdigest()
math_artwork = ["agent-math-ready:" + hashlib.sha256(eq.encode()).hexdigest() for eq in equations]


def run(provider, executable):
    with fixture_directory(prefix=f"rode-md-{provider.lower()}-") as base:
        project = base / "project"
        project.mkdir()
        shutil.copy2(ROOT / "tests/fixtures/agent.py", project / "agent.py")
        (project / "agent.py").chmod(0o700)
        (project / "markdown-response.md").write_text(source)
        environment = fixture_environment(base)
        try:
            with native_session(
                project_args(project), environment, project, provider.lower()
            ) as ui:
                key("a", ("Control_L", "Shift_L"))
                ui.control("agent-composer")
                if provider != "Codex":
                    ui.click("agent-provider-menu")
                    ui.click("agent-provider-" + provider)
                if provider in ("Codex", "Claude", "Local"):
                    ui.click("agent-settings")
                ui.edit(executable, "./agent.py")
                if provider == "Local":
                    ui.scroll_to_control("agent-local-model", over=executable)
                    ui.edit("agent-local-model", "fixture-local-model")
                ui.click("agent-settings")
                ui.absent(executable)
                ui.absent("agent-sign-in")
                ui.edit("agent-composer", "markdown-tables")
                ui.press("agent-composer", "Return")
                ui.control(body)
                ui.control("agent-idle")
                ui.absent("agent-sign-in")
                if provider in ("Codex", "Claude"):
                    ui.click("agent-settings")
                    ui.scroll_to_control("agent-sign-in", over="agent-settings-panel")
                    ui.control("agent-sign-in")
                    ui.click("agent-settings")
                    ui.absent("agent-sign-in")
                for width in (1380, 900, 640, 1380):
                    ui.resize(width, 900)
                    # A previous size's successful copy must not satisfy this one.
                    sentinel = f"Markdown clipboard pending at {width}px"
                    subprocess.run(
                        ["xclip", "-selection", "clipboard"],
                        input=sentinel,
                        text=True,
                        check=True,
                        timeout=5,
                    )
                    ui.wait(
                        lambda: ui.clipboard() == sentinel, "Clipboard sentinel was not installed"
                    )
                    # Reflow can move the reply header above the viewport.
                    ui.scroll_to_control(copy_button, over=body, direction="up")
                    ui.click(copy_button)
                    ui.wait(lambda: ui.clipboard() == expected, "Rendered Markdown copy changed")
                    move_pointer(*ui.control("menu-file"))
                    screenshot(ui.window, f"{provider.lower()}-markdown-{width}.png")
                    if width == 640:
                        ui.control(body, hovered=True)
                        before = ui.layout()["pass"]
                        for _ in range(16):
                            xtest.XTestFakeButtonEvent(display, 7, 1, 0)
                            xtest.XTestFakeButtonEvent(display, 7, 0, 0)
                        x11.XFlush(display)
                        ui.control(body, after_pass=before)
                        move_pointer(*ui.control("menu-file"))
                        screenshot(ui.window, f"{provider.lower()}-markdown-640-right.png")
                for artwork in math_artwork:
                    ui.scroll_to_control(artwork, over=body, direction="down")
                move_pointer(*ui.control("menu-file"))
                screenshot(ui.window, f"{provider.lower()}-markdown-display-math.png")
        finally:
            if not stop_fixture_agents(environment, project) and sys.exc_info()[0] is None:
                raise AssertionError("The Markdown fixture's agent did not stop")
    print(f"{provider}: streamed Markdown renders and copies correctly.", flush=True)


for provider, executable in [
    ("Codex", "agent-codex-executable"),
    ("Local", "agent-codex-executable"),
    ("Claude", "agent-claude-executable"),
    ("Acp", "agent-acp-executable"),
]:
    run(provider, executable)

print(
    "Agent Markdown: Codex, Codex local, Claude and ACP render streamed tables, inline styles, math, code and lists at wide and narrow window sizes."
)
