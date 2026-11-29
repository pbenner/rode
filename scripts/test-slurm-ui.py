#!/usr/bin/env python3
"""Shared allocation panel, shell steps, independent lifetimes and confirmed release."""

import json
import os
import shutil
import subprocess
from pathlib import Path

os.environ["RODE_UI_ARTIFACTS"] = str(Path(__file__).resolve().parent.parent / "target/slurm-ui")
from ui_fixture import project_ui
from ui_harness import (
    ARTIFACTS,
    BINARY,
    ROOT,
    close_window,
    fixture_directory,
    fixture_environment,
    key,
    read_preferences,
    screenshot,
    text,
    theme,
)

with fixture_directory(prefix="rode-slurm-ui-") as base:
    root = base / "project"
    tools = root / "tools"
    tools.mkdir(parents=True)
    for name in ["salloc", "srun", "squeue", "scancel"]:
        shutil.copy2(ROOT / "tests/fixtures/slurm.py", tools / name)
        (tools / name).chmod(0o755)
    shell = tools / "shell"
    shell.write_text("#!/bin/sh\nexec /bin/bash --noprofile --norc\n")
    shell.chmod(0o755)
    environment = fixture_environment(
        base,
        PATH=str(tools) + os.pathsep + os.environ["PATH"],
        SHELL=str(shell),
        SALLOC_NO_SHELL="1",
        SRUN_EXPORT_ENV="NONE",
        SLURM_STEP_GPUS="stale",
        XDG_CONFIG_HOME=str(base / "config"),
        XDG_DATA_HOME=str(base / "data"),
        RODE_SESSION_DIR=str(base / "runtime"),
    )

    def rpc(action, **values):
        result = json.loads(
            subprocess.check_output(
                [str(BINARY), "--session-service", "request"],
                input=json.dumps(dict(action=action, **values)).encode(),
                env=environment,
                timeout=15,
            )
        )
        assert result["kind"] != "error", result
        return result.get("data")

    process = None
    window = None
    with (ARTIFACTS / "native.log").open("w") as log:

        def launch():
            global process, window, ui, command
            process = subprocess.Popen(
                [str(BINARY), "--theme", "carbon", str(root)],
                env=environment,
                stdout=log,
                stderr=log,
            )
            ui = project_ui(process, environment, root, log.name)
            window = ui.window
            command = ui.command
            ui.resize(1380, 900)

        try:
            launch()
            command("Terminal: New terminal")
            ui.wait(lambda: rpc("list"), "No initial terminal", timeout=18)
            original = rpc("list")[0]
            ui.navigate("t")
            ui.terminal_input()
            text("TOKEN=untouched\n")
            command("Slurm: Manage allocations")
            ui.click("slurm-new")
            ui.control("slurm-create")
            ui.layout(
                lambda layout: (
                    not any(
                        button["name"].startswith(("slurm-mode-", "slurm-execution-mode:"))
                        for button in layout["buttons"]
                    )
                ),
                "Allocation form still exposes a sandbox choice",
            )
            ui.resize(850, 560)
            for name in ("slurm-create", "slurm-close"):
                ui.control(name)
            screenshot(window, "compact-form.png")
            ui.resize(1380, 900)
            screenshot(window, "form.png")
            # Request two GPUs through the real number field and form action.
            # Focusing DragValue already opens its numeric text editor.
            ui.hint("GPUs (total)")
            key("a", ("Control_L",))
            text("2")
            key("Return")
            ui.click("slurm-create")
            ui.wait(
                lambda: any(info.get("allocation") for info in rpc("list")),
                "Allocation form did not create an owner",
                timeout=18,
            )
            info = next(info for info in rpc("list") if info.get("allocation"))
            assert not info["persistent"]
            assert info["mode"] == "NORMAL MODE", info
            assert any(i["id"] == original["id"] and i["alive"] for i in rpc("list"))
            state = root / "slurm-state"
            ui.wait(lambda: (state / "job.json").exists(), "No pending allocation", timeout=18)
            assert json.loads((state / "job.json").read_text())["state"] == "PENDING"
            args = json.loads((state / "job.json").read_text())["args"]
            assert "--gpus=2" in args and "--time=2:00:00" in args and "--mem=80G" in args, args
            ui.control("slurm-job:4242:PENDING")
            screenshot(window, "pending.png")
            (state / "grant").touch()
            ui.wait(
                lambda: json.loads((state / "job.json").read_text())["state"] == "RUNNING",
                "Allocation did not start",
                timeout=18,
            )
            ui.control("slurm-job:4242:RUNNING")
            screenshot(window, "active.png")
            theme("phosphor", ui=ui)
            ui.control("slurm-job:4242:RUNNING")
            screenshot(window, "active-phosphor.png")
            theme("carbon", ui=ui)
            # Creating a shell step must not replace the allocation owner.
            ui.click("workspace-tab:Terminal")
            ui.terminal_input()
            before = {item["id"] for item in rpc("list")}
            ui.click("terminal-new-menu")
            ui.click("terminal-target:4242")
            ui.value("terminal-target-value", "4242")
            screenshot(window, "new-terminal-menu.png")
            assert {item["id"] for item in rpc("list")} == before, (
                "Selecting a target must not create a terminal"
            )
            key("Escape")
            ui.layout(
                lambda layout: (
                    not any(
                        button["name"] == "terminal-target:host" for button in layout["buttons"]
                    )
                ),
                "Cancelling New terminal did not close its target draft",
            )
            assert {item["id"] for item in rpc("list")} == before
            ui.click("terminal-new-menu")
            ui.value("terminal-target-value", "host")
            ui.click("terminal-target:4242")
            ui.click("terminal-new-host")
            ui.terminal_input()
            assert len({item["id"] for item in rpc("list")} - before) == 1
            text(
                'printf \'%s:%s:%s:%s\' "$SLURM_JOB_ID" "$SLURM_STEP_ID" "$SLURM_STEP_GPUS" "$CUDA_VISIBLE_DEVICES" > allocation.env\n'
            )
            ui.wait(
                lambda: (root / "allocation.env").read_text() == "4242:0:0,1:0,1",
                "Shell step did not publish the complete scheduler environment",
                timeout=18,
            )
            step = next(
                i
                for i in rpc("list")
                if i.get("allocation") == info["allocation"] and i["id"] != info["id"]
            )
            text("exit\n")
            ui.wait(
                lambda: not any(i["id"] == step["id"] and i["alive"] for i in rpc("list")),
                "Shell step did not finish",
                timeout=18,
            )
            assert (state / "job.json").exists(), "Closing a shell released its shared allocation"
            command("Slurm: Manage allocations")
            ui.click("slurm-keep:" + info["id"])
            ui.wait(
                lambda: any(i["id"] == info["id"] and i["persistent"] for i in rpc("list")),
                "Could not persist the allocation",
                timeout=18,
            )
            ui.resize(850, 560)
            screenshot(window, "compact-active.png")
            close_window(window, process)
            assert any(i["id"] == info["id"] for i in rpc("list"))
            preferences = read_preferences(base / "data/rode/app.ron")
            projects = json.loads(preferences["project_preferences"])
            saved = projects[json.dumps([None, str(root)], separators=(",", ":"))]
            assert "slurm_sandbox" not in saved, saved
            assert saved.get("terminal_sandbox", True) is False, saved
            launch()
            command("Slurm: Manage allocations")
            ui.control("slurm-job:4242:RUNNING")
            screenshot(window, "retained-allocation.png")
            # Persistent allocation owners remain separate from interactive shell tabs.
            command("Terminal: Manage sessions")
            ui.layout(
                lambda layout: (
                    not any(b["name"] == "session-attach:" + info["id"] for b in layout["buttons"])
                ),
                "Allocation owner appeared as an interactive terminal",
            )
            key("Escape")
            ui.click("workspace-tab:Terminal")
            ui.terminal_input()
            before = {item["id"] for item in rpc("list")}
            ui.click("terminal-new-menu")
            ui.click("terminal-target:4242")
            ui.value("terminal-target-value", "4242")
            assert {item["id"] for item in rpc("list")} == before, (
                "Selecting a target must not create a terminal"
            )
            ui.click("terminal-new-host")
            ui.navigate("t")
            ui.terminal_input()
            text("printf '%s' \"$SLURM_JOB_ID\" > reattached.env\n")
            ui.wait(
                lambda: (root / "reattached.env").read_text() == "4242",
                "Reattached shell did not publish its allocation identity",
                timeout=18,
            )
            command("Slurm: Manage allocations")
            screenshot(window, "release.png")
            assert not (state / "cancelled").exists()
            ui.hint("Release allocation")
            key("Return")
            ui.control("session-confirm")
            screenshot(window, "release-confirmation.png")
            assert not (state / "cancelled").exists(), "Clicking Release skipped confirmation"
            key("Return", ("Alt_L",))
            ui.wait(
                lambda: (state / "cancelled").exists(),
                "Confirmed allocation release did not run",
                timeout=18,
            )
            ui.layout(
                lambda layout: (
                    not any(b["name"].startswith("slurm-job:4242:") for b in layout["buttons"])
                ),
                "Released allocation stayed listed",
            )
            screenshot(window, "released.png")
            close_window(window, process)
            print(
                "Shared Slurm allocations, shell steps, scheduler environment, independent lifetimes, persistence and confirmed release passed."
            )
        except Exception:
            if process and process.poll() is None and window:
                screenshot(window, "failure.png")
            raise
        finally:
            if process and process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
            for info in rpc("list") or []:
                rpc("end", id=info["id"], policy=info["policy"])
