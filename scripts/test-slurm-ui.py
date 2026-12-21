#!/usr/bin/env python3
"""Shared allocation panel, shell steps, independent lifetimes and confirmed release."""

import hashlib
import json
import os
import shutil
import subprocess
from pathlib import Path

os.environ["RODE_UI_ARTIFACTS"] = str(Path(__file__).resolve().parent.parent / "target/slurm-ui")
from ui_fixture import capture_failure, project_ui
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
    for name in ["salloc", "srun", "squeue", "scancel", "sinfo"]:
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
            ui.value("slurm-overview-running", "4")
            ui.value("slurm-overview-queued", "12")
            ui.click("slurm-overview-partitions")
            ui.control("slurm-overview-partitions-open")
            screenshot(window, "queue-overview.png")
            ui.click("slurm-overview-partitions")
            ui.control("slurm-overview-partitions-closed")
            ui.resize(850, 560)
            ui.value("slurm-overview-queued", "12")
            ui.control("slurm-own-allocations")
            screenshot(window, "compact-queue-overview.png")
            ui.resize(1380, 900)
            ui.click("menu-view")
            ui.click("submenu:Interface scale: 100%")
            ui.click("interface-scale-125")
            ui.layout(
                lambda layout: abs(layout["pixels_per_point"] - 1.25) < 0.01,
                "Interface scale was not applied",
            )
            ui.control("slurm-own-allocations")
            screenshot(window, "scaled-queue-overview.png")
            ui.click("menu-view")
            ui.click("submenu:Interface scale: 125%")
            ui.click("interface-scale-100")
            ui.layout(
                lambda layout: abs(layout["pixels_per_point"] - 1.0) < 0.01,
                "Interface scale was not restored",
            )
            ui.click("workspace-detach-tab:Slurm")
            detached = ui.child_window("RODE · Slurm")
            detached.resize(640, 520)
            detached.value("slurm-overview-queued", "12")
            detached.control("slurm-own-allocations")
            screenshot(detached.window, "detached-queue-overview.png")
            detached.click("workspace-reattach:Slurm")
            ui.control("slurm-new")
            # Capacity discovery is independent of counts and allocation controls.
            state = root / "slurm-state"
            (state / "overview-error").touch()
            ui.hint("Refresh")
            key("Return")
            ui.control("slurm-overview-warning")
            ui.value("slurm-overview-running", "4")
            screenshot(window, "partial-queue-overview.png")
            (state / "overview-error").unlink()
            ui.hint("Refresh")
            key("Return")
            ui.absent("slurm-overview-warning")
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

            def resource_counts_are_adjacent(layout):
                rectangles = {control["name"]: control["rect"] for control in layout["buttons"]}
                cpus = rectangles.get("slurm-cpus")
                gpus = rectangles.get("slurm-gpus")
                return (
                    cpus is not None
                    and gpus is not None
                    and cpus[2] < gpus[0]
                    and max(cpus[1], gpus[1]) < min(cpus[3], gpus[3])
                )

            ui.layout(
                resource_counts_are_adjacent,
                "CPU and GPU counts did not become adjacent after resizing",
            )
            # A saved GRES override must be visible and explicitly removable.
            ui.click("slurm-advanced")
            ui.hint("GRES per node")
            key("a", ("Control_L",))
            text("gpu:a100:2")
            key("Return")
            ui.click("slurm-advanced")
            ui.control("slurm-gpus", enabled=False)
            ui.control("slurm-gres-override")
            ui.click("slurm-use-gpu-total")
            ui.control("slurm-gpus")
            ui.absent("slurm-gres-override")
            # CPU and GPU counts are available with Advanced collapsed.
            # Focusing DragValue already opens its numeric text editor.
            ui.hint("CPUs per node")
            key("a", ("Control_L",))
            text("4")
            key("Return")
            ui.hint("GPUs (total)")
            key("a", ("Control_L",))
            text("2")
            key("Return")
            ui.click("slurm-create")
            ui.absent("slurm-create")
            info = ui.wait(
                lambda: next((i for i in rpc("list") if i.get("allocation")), None),
                "Allocation form did not create an owner",
                timeout=18,
            )
            assert not info["persistent"]
            assert info["mode"] == "NORMAL MODE", info
            assert any(i["id"] == original["id"] and i["alive"] for i in rpc("list"))
            ui.wait(lambda: (state / "job.json").exists(), "No pending allocation", timeout=18)
            assert json.loads((state / "job.json").read_text())["state"] == "PENDING"
            args = json.loads((state / "job.json").read_text())["args"]
            assert "--gpus=2" in args and "--time=2:00:00" in args and "--mem=80G" in args, args
            assert "--cpus-per-task=4" in args and "--ntasks-per-node=1" in args, args
            ui.control("slurm-job:4242:PENDING")
            ui.control("slurm-job-status:4242:PENDING")
            ui.value("slurm-job-name:4242", info["name"])
            ui.value("slurm-job-cpus:4242", "4 CPUs requested")
            ui.value("slurm-job-gpus:4242", "2 GPUs requested")
            screenshot(window, "pending.png")
            (state / "grant").touch()
            ui.wait(
                lambda: json.loads((state / "job.json").read_text())["state"] == "RUNNING",
                "Allocation did not start",
                timeout=18,
            )
            ui.control("slurm-job:4242:RUNNING")
            ui.control("slurm-job-status:4242:RUNNING")
            ui.value("slurm-job-cpus:4242", "4 CPUs allocated")
            ui.value("slurm-job-gpus:4242", "2 GPUs allocated")
            screenshot(window, "active.png")
            ui.resize(850, 560)
            gpu_label = "slurm-job-gpus:4242:" + hashlib.sha256(b"2 GPUs allocated").hexdigest()
            ui.scroll_to_control(gpu_label, over="slurm-own-allocations")

            def allocation_resources_fit(layout):
                labels = [
                    button["rect"]
                    for button in layout["buttons"]
                    if button["name"].startswith(("slurm-job-cpus:4242:", "slurm-job-gpus:4242:"))
                ]
                if len(labels) != 2:
                    return False
                title = next(
                    (
                        button["rect"]
                        for button in layout["buttons"]
                        if button["name"].startswith("slurm-job-name:4242:")
                    ),
                    None,
                )
                cancel = next(
                    (
                        button["rect"]
                        for button in layout["buttons"]
                        if button["name"] == "slurm-job-cancel:4242"
                    ),
                    None,
                )
                cpu, gpu = labels
                return (
                    title is not None
                    and cancel is not None
                    and title[3] <= cpu[1]
                    and cpu[2] <= gpu[0]
                    and max(cpu[1], gpu[1]) < min(cpu[3], gpu[3])
                    and all(
                        0 <= r[0] < r[2] <= layout["size"][0]
                        and 0 <= r[1] < r[3] <= layout["size"][1]
                        for r in [*labels, title, cancel]
                    )
                )

            ui.layout(
                allocation_resources_fit, "CPU and GPU counts overlap or leave the compact view"
            )
            ui.move_pointer(*ui.value("slurm-job-cpus:4242", "4 CPUs allocated"))
            screenshot(window, "compact-resources.png")
            ui.resize(1380, 900)
            # GPU requests remain visible when the cluster does not account for GPUs.
            (state / "gpu-accounting-omitted").touch()
            ui.hint("Refresh")
            key("Return")
            ui.value("slurm-job-gpus:4242", "2 GPUs requested")
            ui.value("slurm-job-cpus:4242", "4 CPUs allocated")
            screenshot(window, "gpu-request-without-accounting.png")
            (state / "gpu-accounting-omitted").unlink()
            ui.hint("Refresh")
            key("Return")
            ui.value("slurm-job-gpus:4242", "2 GPUs allocated")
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
            command("Terminal: Manage terminals")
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
            ui.hint("Cancel allocation")
            key("Return")
            ui.control("session-confirm")
            screenshot(window, "release-confirmation.png")
            assert (state / "job.json").exists(), "Clicking Cancel skipped confirmation"
            key("Return", ("Alt_L",))
            ui.wait(
                lambda: (
                    not (state / "job.json").exists()
                    and not any(
                        i.get("allocation") == info["allocation"] and i["alive"]
                        for i in rpc("list")
                    )
                ),
                "Confirmed allocation cancellation did not stop its owner and consumers",
                timeout=18,
            )
            assert not (state / "cancelled").exists(), (
                "Owned allocation cancellation invoked scancel"
            )
            ui.layout(
                lambda layout: (
                    not any(b["name"].startswith("slurm-job:4242:") for b in layout["buttons"])
                ),
                "Released allocation stayed listed",
            )
            screenshot(window, "released.png")

            # The owner remains cancellable when squeue fails and supplies no
            # job ID. Cancellation must still require confirmation, then end
            # the exact native owner without calling scancel by an invented ID.
            (state / "ended").unlink(missing_ok=True)
            (state / "cancelled").unlink(missing_ok=True)
            (state / "queue-error").touch()
            ui.click("slurm-new")
            # Opening the form refreshes the scheduler. Await its rendered
            # error so the form has finished resizing before locating Create.
            ui.control("slurm-scheduler-error")
            ui.click("slurm-create")
            ui.absent("slurm-create")
            unavailable = ui.wait(
                lambda: next(
                    (i for i in rpc("list") if i.get("allocation") and i["id"] != info["id"]),
                    None,
                ),
                "No allocation owner during scheduler outage",
                timeout=18,
            )
            cancel = "slurm-owner-cancel:" + unavailable["id"]
            ui.control(cancel)
            ui.wait(lambda: (state / "job.json").exists(), "No unreported allocation", timeout=18)
            screenshot(window, "scheduler-unavailable.png")
            ui.click(cancel)
            ui.control("session-confirm")
            ui.hint("Cancel")
            key("Return")
            ui.absent("session-confirm")
            assert (state / "job.json").exists(), "Dismissing confirmation cancelled the allocation"
            assert any(i["id"] == unavailable["id"] and i["alive"] for i in rpc("list"))
            ui.click(cancel)
            ui.click("session-confirm")
            ui.wait(
                lambda: (
                    not (state / "job.json").exists()
                    and not any(i["id"] == unavailable["id"] and i["alive"] for i in rpc("list"))
                ),
                "Confirmed cancellation did not stop the unreported allocation",
                timeout=18,
            )
            assert not (state / "cancelled").exists(), (
                "Unreported owner cancellation invoked scancel"
            )
            ui.absent(cancel)
            screenshot(window, "scheduler-cancelled.png")
            close_window(window, process)
            print(
                "Slurm queue overview and partial failure handling, shared allocations, shell steps, scheduler environment, persistence and confirmed cancellation passed."
            )
        except Exception:
            if process:
                capture_failure(
                    "native",
                    process,
                    window,
                    files=((environment["RODE_UI_TEST_STATE"], ".json"), (log.name, ".log")),
                    observations=(("sessions", lambda: rpc("list")),),
                )
            raise
        finally:
            if process and process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
            for info in rpc("list") or []:
                rpc("end", id=info["id"], policy=info["policy"])
