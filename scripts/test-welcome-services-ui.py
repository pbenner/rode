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
    ui.control("welcome-services-ready")
    controls = {button["name"]: button["rect"] for button in ui.layout()["buttons"]}
    for name in (
        "welcome-screen",
        "welcome-connect",
        "welcome-open-project",
        "editor-empty-new",
        "editor-empty-open",
        "welcome-services-refresh",
        "welcome-services-chat",
        "welcome-services-terminal",
        "welcome-services-slurm",
        "welcome-shortcuts",
    ):
        assert name in controls, f"{width}×{height}: {name} was pushed offscreen"
    actions = controls["welcome-actions"]
    services = controls["welcome-services-panel"]
    if width >= 1100:
        assert actions[2] + 16 <= services[0], "Wide windows should use separate columns"
        assert abs(actions[1] - services[1]) <= 1, "Both sections should align at the top"
        left, right = controls["welcome-actions-heading"], controls["welcome-services-heading"]
        assert abs((left[1] + left[3]) - (right[1] + right[3])) <= 2, (
            "Section headings should align"
        )
    else:
        assert actions[3] + 8 <= services[1], "Stacked sections should have clear spacing"
        connect, folder = controls["welcome-connect"], controls["welcome-open-project"]
        new, opened = controls["editor-empty-new"], controls["editor-empty-open"]
        assert abs(connect[1] - folder[1]) <= 1 and abs(new[1] - opened[1]) <= 1
        assert abs(connect[0] - new[0]) <= 1 and abs(folder[0] - opened[0]) <= 1
        assert connect[2] + 8 <= folder[0] and new[2] + 8 <= opened[0], (
            "Action columns must not overlap"
        )
    refresh = controls["welcome-services-refresh"]
    assert abs(refresh[2] - services[2]) <= 2, "Refresh should align with the list's right edge"
    bounds = controls["welcome-services-list"]
    if empty:
        assert bounds[3] - bounds[1] < 140, "An empty list should not reserve a large blank panel"
    else:
        assert bounds[3] - bounds[1] >= 90, "The service list must remain usable in short windows"
    screenshot(ui.window, f"{'empty' if empty else 'services'}-{width}x{height}.png")


SIZES = ((1380, 900), (1100, 700), (850, 560), (640, 560), (640, 900))


with fixture_directory(prefix="rode-welcome-ui-") as base:
    project = base / "project"
    project.mkdir()
    other = base / "other-project"
    other.mkdir()
    shutil.copy2(ROOT / "tests/fixtures/agent.py", project / "agent.py")
    (project / "agent.py").chmod(0o700)
    environment = fixture_environment(base, RODE_SESSION_DIR=str(base / "sessions"))
    sessions = []
    try:
        with native_session(project_args(project), environment, project, "welcome") as ui:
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
                    name=f"Terminal {index}",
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
            ui.click("welcome-services-terminal")
            listed = ui.layout(
                lambda state: any(
                    button["name"].startswith("session-attach:") for button in state["buttons"]
                ),
                "Manage sessions did not open the terminal inventory",
            )
            assert all(
                not button["enabled"]
                for button in listed["buttons"]
                if button["name"].startswith("session-attach:")
            ), "Welcome must not bypass the original project and sandbox policy"
            key("Escape")
            ui.control("welcome-screen")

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
