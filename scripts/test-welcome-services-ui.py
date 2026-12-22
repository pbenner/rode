#!/usr/bin/env python3
"""Welcome discovers live host work across projects without taking its ownership."""

import json
import os
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
POLICY = "f" * 64
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/welcome-services-ui")
from fixture_support import cleanup_fixture_agents
from ui_fixture import native_session, project_args
from ui_harness import (
    BINARY,
    fixture_directory,
    fixture_environment,
    key,
    screenshot,
)


def rpc(environment, action, **values):
    reply = json.loads(
        subprocess.check_output(
            [str(BINARY), "--session-service", "request"],
            input=json.dumps(dict(action=action, **values)),
            text=True,
            env=environment,
            timeout=10,
        )
    )
    assert reply["kind"] != "error", reply
    return reply.get("data")


def check_layout(ui, width, height, *, empty=False):
    ui.resize(width, height)
    ui.scroll_to_control("welcome-screen", over="welcome-page-scroll", direction="up")
    controls = {button["name"]: button["rect"] for button in ui.layout()["buttons"]}
    for name in (
        "welcome-screen",
        "welcome-connect",
        "welcome-open-project",
        "editor-empty-new",
        "editor-empty-open",
        "welcome-shortcuts",
    ):
        assert name in controls, f"{width}×{height}: {name} was pushed offscreen"
    actions = [
        controls[name]
        for name in (
            "welcome-connect",
            "welcome-open-project",
            "editor-empty-new",
            "editor-empty-open",
        )
    ]
    for previous, following in zip(actions, actions[1:]):
        assert previous[3] <= following[1], "Welcome actions should stay in one vertical stack"
        assert abs(previous[0] - following[0]) <= 1 and abs(previous[2] - following[2]) <= 1
    title = controls["welcome-screen"]
    center = (title[0] + title[2]) / 2
    assert abs((actions[0][0] + actions[0][2]) / 2 - center) <= 1, "Keep Welcome centered"
    screenshot(ui.window, f"welcome-{width}x{height}.png")
    ui.scroll_to_control("welcome-services-heading", over="welcome-page-scroll")
    controls = {button["name"]: button["rect"] for button in ui.layout()["buttons"]}
    assert controls["welcome-shortcuts"][3] + 16 <= controls["welcome-services-heading"][1], (
        "Running services should follow the complete original Welcome section"
    )
    ui.scroll_to_control("welcome-services-terminal", over="welcome-page-scroll")
    ui.control("welcome-services-ready")
    controls = {button["name"]: button["rect"] for button in ui.layout()["buttons"]}
    services = controls["welcome-services-panel"]
    # The shorter page may lose its scrollbar after a resize. Compare geometry
    # from this same frame rather than the earlier title's cached center.
    page = controls["welcome-page-content"]
    assert abs((services[0] + services[2]) - (page[0] + page[2])) <= 4, (
        "Keep the list centered in the visible page"
    )
    for name in ("welcome-services-refresh", "welcome-services-chat", "welcome-services-slurm"):
        assert name in controls, f"{width}×{height}: {name} was pushed offscreen"
    refresh = controls["welcome-services-refresh"]
    assert abs(refresh[2] - services[2]) <= 2, "Refresh should align with the list's right edge"
    bounds = controls["welcome-services-list"]
    if empty:
        assert bounds[3] - bounds[1] < 140, "An empty list should not reserve a large blank panel"
    else:
        assert bounds[3] - bounds[1] >= 90, "The service list must remain usable in short windows"
        rows = [rect for name, rect in controls.items() if name.startswith("welcome-service-row:")]
        assert len(rows) >= 4, "The list should show several services, not two oversized cards"
        names, statuses = [], []
        for name, rect in controls.items():
            if not name.startswith("welcome-service:"):
                continue
            identity = name.split(":", 1)[1]
            kind = controls["welcome-service-kind:" + identity]
            status = controls["welcome-service-status:" + identity]
            assert kind[2] <= rect[0] and rect[2] <= status[0], "Service columns overlap"
            assert abs((rect[1] + rect[3]) - (status[1] + status[3])) <= 2, (
                "Names and statuses should share a row"
            )
            project = controls.get("welcome-service-project:" + identity)
            if project:
                assert abs(project[0] - rect[0]) <= 1, "Project paths should align with names"
            names.append(rect[0])
            statuses.append(status[2])
        assert max(names) - min(names) <= 1 and max(statuses) - min(statuses) <= 1, (
            "All service rows should use the same columns"
        )
    screenshot(ui.window, f"{'empty' if empty else 'services'}-{width}x{height}.png")


SIZES = ((1380, 900), (1100, 700), (850, 560), (640, 560), (640, 900))


with fixture_directory(prefix="rode-welcome-ui-") as base:
    project = base / "project"
    project.mkdir()
    other = base / "another project with a long descriptive folder name and Unicode λ"
    other.mkdir()
    shutil.copy2(ROOT / "tests/fixtures/agent.py", project / "agent.py")
    (project / "agent.py").chmod(0o700)
    environment = fixture_environment(base, RODE_SESSION_DIR=str(base / "sessions"))
    sessions = []
    try:
        with native_session(project_args(project), environment, project, "welcome") as ui:
            ui.scroll_to_control("welcome-services-ready", over="welcome-page-scroll")
            ui.control("welcome-services-count:0")
            for width, height in SIZES:
                check_layout(ui, width, height, empty=True)
            ui.resize(1380, 900)
            for index in range(8):
                session = f"s-{index + 1:032x}"
                rpc(
                    environment,
                    "create",
                    id=session,
                    name=f"Terminal {index}"
                    + (" — a long session name for layout checks and λ" if index == 1 else ""),
                    root=str(other),
                    policy=POLICY,
                    mode="NORMAL MODE",
                    argv=["/bin/cat"],
                    initial_input="",
                    env={},
                    persistent=True,
                    allocation=f"rode-allocation-{session}" if index == 0 else None,
                )
                sessions.append(session)
            ui.click("welcome-services-refresh")
            ui.control("welcome-services-count:8")
            ui.scroll_to_control("welcome-services-terminal", over="welcome-page-scroll")
            layout = ui.layout()
            bounds = next(
                button["rect"]
                for button in layout["buttons"]
                if button["name"] == "welcome-services-list"
            )
            assert bounds[3] - bounds[1] >= 200, "The inventory should show several rows at once"
            ui.scroll_to_control("welcome-service:" + sessions[1], over="welcome-services-list")
            # Scroll the inventory, not the page, to reach a service below its viewport.
            ui.scroll_to_control("welcome-service:" + sessions[0], over="welcome-services-list")
            screenshot(ui.window, "slurm-owner.png")
            top = next(
                b["rect"][1]
                for b in ui.layout()["buttons"]
                if b["name"] == "welcome-services-heading"
            )
            ui.scroll_to_control(
                "welcome-service:" + sessions[7], over="welcome-services-list", direction="up"
            )
            ui.scroll_to_control("welcome-service:" + sessions[0], over="welcome-services-list")
            after = next(
                b["rect"][1]
                for b in ui.layout()["buttons"]
                if b["name"] == "welcome-services-heading"
            )
            assert abs(after - top) <= 1, "Scrolling services moved the outer Welcome page"
            ui.click("welcome-services-terminal")
            listed = ui.layout(
                lambda state: any(
                    button["name"].startswith("session-attach:") for button in state["buttons"]
                ),
                "Manage terminals did not open the terminal inventory",
            )
            assert all(
                not button["enabled"]
                for button in listed["buttons"]
                if button["name"].startswith("session-attach:")
            ), "Welcome must not bypass the original project and sandbox policy"
            key("Escape")
            ui.scroll_to_control("welcome-screen", over="welcome-page-scroll", direction="up")

            # A real fixture-backed chat appears alongside terminals from another project.
            key("a", ("Control_L", "Shift_L"))
            ui.control("agent-composer")
            ui.click("agent-settings")
            ui.edit("agent-codex-executable", "./agent.py")
            ui.click("agent-settings")
            ui.edit("agent-composer", "hello")
            ui.press("agent-composer", "Return")

            def active_chat():
                return next(
                    (
                        info
                        for info in rpc(environment, "agents")
                        if info["alive"] and not info["history_browser"]
                    ),
                    None,
                )

            chat = ui.wait(active_chat, "The fixture chat did not start its native controller")
            ui.click("welcome-home")
            ui.scroll_to_control("welcome-services-ready", over="welcome-page-scroll")
            ui.control("welcome-services-count:9")
            ui.scroll_to_control(
                "welcome-service:" + chat["id"], over="welcome-services-list", direction="up"
            )
            for width, height in SIZES:
                check_layout(ui, width, height)
            ui.command("Theme: Monokai Vibrant")
            for width, height in ((1380, 900), (640, 560)):
                check_layout(ui, width, height)
            ui.resize(1380, 900)

            # Acknowledged termination is reflected without reopening the project.
            for session in sessions:
                rpc(environment, "end", id=session, policy=POLICY)
            ui.wait(lambda: not rpc(environment, "list"), "Ended terminals remained live")
            ui.click("welcome-services-refresh")
            ui.control("welcome-services-count:1")
            ui.control("welcome-service:" + chat["id"])
    finally:
        errors = []
        try:
            for info in rpc(environment, "list") or []:
                try:
                    rpc(environment, "end", id=info["id"], policy=info["policy"])
                except Exception as error:
                    errors.append(f"Could not end terminal {info['id']}: {error}")
        except Exception as error:
            errors.append(f"Could not discover fixture terminals: {error}")
        try:
            cleanup_fixture_agents(base, [environment], lambda env, request: rpc(env, **request))
        except Exception as error:
            errors.append(str(error))
        if errors:
            raise RuntimeError("Welcome fixture cleanup failed:\n" + "\n".join(errors))

print(
    "Welcome lists live chats, terminals and Slurm owners across projects and scrolls at narrow sizes."
)
