#!/usr/bin/env python3
"""Interactive HTML inside streamed agent replies, on local and SSH project hosts."""

import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/agent-visualizations-ui")
from test_capabilities import html_browser, skip
from ui_fixture import native_session, project_args
from ui_harness import (
    click,
    fixture_directory,
    fixture_environment,
    key,
    mouse_button,
    stop_fixture_agents,
    window_geometry,
)


def control(name, value):
    return name + ":" + hashlib.sha256(value.encode()).hexdigest()


def marker(path):
    return "\ue200visualize\ue202" + json.dumps({"path": str(path)}) + "\ue201"


HTML = """<!doctype html><link rel="stylesheet" href="plot.css">
<button id="count">Count 0</button><p>Interactive visualization</p>
<div style="height:1200px"></div>
<script>let n=0;function paint(){document.body.style.background=scrollY?'rgb(134,34,144)':n?'rgb(24,134,54)':'rgb(24,44,74)'};
count.onclick=()=>{count.textContent='Count '+(++n);paint()};addEventListener('scroll',paint);</script>"""


def run(provider, executable):
    remote = os.environ.get("RODE_AGENT_VISUALIZATIONS_REMOTE") == "1"
    label = provider.lower() + ("-ssh" if remote else "-local")
    with fixture_directory(prefix="rode-chat-visualizations-") as base:
        project = base / "project"
        folder = project / ".visualizations"
        folder.mkdir(parents=True)
        path = folder / "springs λ.html"
        missing = folder / "missing.html"
        path.write_text(HTML)
        (folder / "plot.css").write_text(
            "body{margin:20px;background:rgb(24,44,74);color:white;font:18px sans-serif}button{height:36px}"
        )
        shutil.copy2(ROOT / "tests/fixtures/agent.py", project / "agent.py")
        (project / "agent.py").chmod(0o700)
        source = (
            "Before the visualization.\n\n"
            + marker(path)
            + "\n\nAfter the visualization.\n\n"
            + marker(missing)
        )
        (project / "markdown-response.md").write_text(source)
        environment = fixture_environment(base)
        try:
            with native_session(
                project_args(project, remote=remote, sandbox=True), environment, project, label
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
                ready = control("agent-visualization-ready", str(path))
                ui.control(body)
                ui.control("agent-idle")
                ui.scroll_to_control(
                    control("agent-visualization-open", str(path)),
                    over="agent-transcript-scroll",
                    direction="up",
                )
                ui.control(ready)
                grip = control("agent-visualization-resize", str(path))
                start = ui.control(grip, hovered=True)
                end = (start[0], round(start[1] + 80 * ui.layout()["pixels_per_point"]))
                ui.layout(
                    lambda state: state.get("cursor") == "ResizeVertical",
                    "The visualization grip had no resize cursor",
                )
                mouse_button(*start, 1, True)
                try:
                    ui.control(control("agent-visualization-resize-active", str(path)))
                    ui.move_pointer(*end)
                    ui.layout(
                        lambda state: (
                            abs(
                                next(
                                    b["rect"][3] - b["rect"][1]
                                    for b in state["buttons"]
                                    if b["name"] == ready
                                )
                                - 420
                            )
                            < 2.0
                        ),
                        "Dragging did not resize the visualization's layout box",
                    )
                finally:
                    mouse_button(*end, 1, False)
                ui.press(grip, "Home")
                ui.value("agent-visualization-height", f"{path}\n340")
                ui.press(grip, "Down")
                ui.value("agent-visualization-height", f"{path}\n360")
                ui.click(control("agent-visualization-reload", str(path)))
                ui.control(ready)
                ui.value("agent-visualization-height", f"{path}\n360")
                ui.wait_pixels(
                    "inline.png",
                    ready,
                    lambda image: (
                        sum(
                            count
                            for (r, g, b), count in image.colors().items()
                            if r < 50 and 25 < g < 70 and b > 55
                        )
                        > image.width * image.height // 3
                    ),
                    "The inline HTML and its linked CSS did not render",
                )
                rect = next(
                    b["rect"] for b in ui.layout()["buttons"] if b["name"] == "html-preview"
                )
                origin = window_geometry(ui.window)[:2]
                scale = ui.layout()["pixels_per_point"]
                click(
                    round(origin[0] + (rect[0] + 45) * scale),
                    round(origin[1] + (rect[1] + 35) * scale),
                )

                def copied_count():
                    subprocess.run(
                        ["xclip", "-selection", "clipboard"],
                        input="Waiting for visualization selection",
                        text=True,
                        check=True,
                        timeout=5,
                    )
                    key("a", ("Control_L",))
                    key("c", ("Control_L",))
                    ui.wait(
                        lambda: "Count 1" in (ui.clipboard() or ""),
                        "Inline JavaScript or selection did not work",
                    )

                copied_count()
                before = next(b["rect"][1] for b in ui.layout()["buttons"] if b["name"] == ready)
                point = ui.control("html-preview", hovered=True)
                click(*point, button=5)
                ui.wait_pixels(
                    "scrolled.png",
                    ready,
                    lambda image: (
                        sum(
                            count
                            for (r, g, b), count in image.colors().items()
                            if r > 100 and g < 70 and b > 100
                        )
                        > image.width * image.height // 3
                    ),
                    "Wheel input did not scroll the embedded document",
                )
                ui.layout(
                    lambda state: (
                        abs(
                            next(b["rect"][1] for b in state["buttons"] if b["name"] == ready)
                            - before
                        )
                        < 1.0
                    ),
                    "Scrolling the visualization moved the outer transcript",
                )
                click(*point, button=4)
                ui.wait_pixels(
                    "restored.png",
                    ready,
                    lambda image: (
                        sum(
                            count
                            for (r, g, b), count in image.colors().items()
                            if r < 50 and g > 100 and b < 90
                        )
                        > image.width * image.height // 3
                    ),
                    "The embedded document did not scroll back",
                )
                ui.click("workspace-tab:Terminal")
                ui.click("workspace-tab:Chat")
                ui.control(ready)
                ui.click("html-preview")
                copied_count()
                ui.value("agent-visualization-height", f"{path}\n360")
                for width in (640, 1380):
                    ui.resize(width, 900)
                    ui.scroll_to_control(
                        control("agent-visualization-open", str(path)),
                        over="agent-transcript-scroll",
                        direction="up",
                    )
                    ui.control(ready)
                    ui.value("agent-visualization-height", f"{path}\n360")
                    ui.layout(
                        lambda state: (
                            next(b["rect"][2] for b in state["buttons"] if b["name"] == ready)
                            <= state["size"][0]
                        ),
                        "Inline visualization overflowed the chat",
                    )
                ui.scroll_to_control(grip, over="agent-transcript-scroll")
                click(*ui.control(grip, hovered=True), count=2)
                ui.value("agent-visualization-height", f"{path}\n340")
                failed = control("agent-visualization-error", str(missing))
                ui.scroll_to_control(failed, over="agent-transcript-scroll")
                ui.layout(
                    lambda state: (
                        next(b["rect"][2] for b in state["buttons"] if b["name"] == failed)
                        >= next(b["rect"][2] for b in state["buttons"] if b["name"] == body) - 2
                    ),
                    "The visualization error frame did not fill its reserved width",
                )
                shutil.copy2(path, missing)
                ui.click(control("agent-visualization-reload", str(missing)))
                ui.control(control("agent-visualization-ready", str(missing)))
                ui.scroll_to_control(
                    control("agent-copy-response", source),
                    over="agent-transcript-scroll",
                    direction="up",
                )
                ui.click(control("agent-copy-response", source))
                ui.wait(
                    lambda: ui.clipboard() == source, "Copy response lost visualization references"
                )
                ui.scroll_to_control(
                    control("agent-visualization-open", str(path)),
                    over="agent-transcript-scroll",
                    direction="up",
                )
                ui.click(control("agent-visualization-open", str(path)))
                ui.control(control("active-document", str(path)))
                ui.control("html-ready")
        finally:
            if not stop_fixture_agents(environment, project) and sys.exc_info()[0] is None:
                raise AssertionError("The visualization fixture's agent did not stop")
    print(
        f"{label}: inline HTML, interaction, retained page state, resize, reload and copy passed.",
        flush=True,
    )


if html_browser():
    for provider, executable in [
        ("Codex", "agent-codex-executable"),
        ("Claude", "agent-claude-executable"),
    ]:
        run(provider, executable)
else:
    skip(
        "html-browser",
        "Set RODE_HTML_BROWSER or install Chromium to exercise inline HTML visualizations",
        test="agent_visualizations",
    )
