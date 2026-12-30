#!/usr/bin/env python3
"""Read-only monitor scheduler discovery, resource semantics and failure recovery."""

import hashlib
import json
import os
import pwd
import shutil
import socket
from contextlib import ExitStack
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
remote = os.environ.get("RODE_MONITOR_UI_REMOTE") == "1"
label = "ssh" if remote else "local"
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/monitor-slurm-ui" / label)
from ui_fixture import native_session, project_args
from ui_harness import fixture_directory, fixture_environment, screenshot, write_python_launcher

with fixture_directory(prefix="rode-monitor-slurm-") as base, ExitStack() as cleanup:
    root = base / "project"
    root.mkdir()
    peers = root / "peers"
    peers.mkdir()
    tools = Path(os.environ["RODE_TEST_SSH_HOME"]) / ".local/bin" if remote else root / "tools"
    tools.mkdir(parents=True, exist_ok=True)
    queries = base / "queries"
    for program in ("squeue", "sinfo"):
        if remote:
            assert not (tools / program).exists(), "Keep other SSH fixture tools intact"
            cleanup.callback((tools / program).unlink, missing_ok=True)
        peer = peers / program
        shutil.copy2(ROOT / "tests/fixtures/slurm.py", peer)
        write_python_launcher(
            tools / program,
            "import os, sys\nfrom pathlib import Path\n"
            f"with Path({str(queries)!r}).open('a') as log: log.write({program!r} + '\\n')\n"
            f"os.execv(sys.executable, [sys.executable, {str(peer)!r}, *sys.argv[1:]])\n",
        )
    state = root / "slurm-state"
    state.mkdir()
    account_name = pwd.getpwuid(os.geteuid()).pw_name
    job = dict(id="4242", state="RUNNING", name="training", args=["--gpus=1"])
    (state / "job.json").write_text(json.dumps(job))
    driver = f"""import json, os, sys
from pathlib import Path
state = Path({str(state)!r})
program = Path(sys.argv[0]).name.removesuffix(".py")
if program == "nvidia-smi":
    if any(arg.startswith("--query-gpu=") for arg in sys.argv):
        print("0,GPU-a,00000000:03:00.0,NVIDIA fixture A,50,1024,81920,40,120")
        print("1,GPU-b,00000000:04:00.0,NVIDIA fixture B,60,2048,81920,45,130")
    elif "-x" in sys.argv:
        print('<nvidia_smi_log><gpu id="0000:03:00.0"><uuid>GPU-a</uuid><minor_number>3</minor_number></gpu><gpu id="0000:04:00.0"><uuid>GPU-b</uuid><minor_number>0</minor_number></gpu></nvidia_smi_log>')
    else:
        print("GPU-a,{os.getpid()},fixture-worker,256")
        print("GPU-b,4000000000,unreadable-worker,512")
elif program == "getent":
    assert sys.argv[1:] == ["passwd", str(os.geteuid())], sys.argv
    print({account_name!r} + f":x:{{os.geteuid()}}:{{os.getegid()}}:Fixture owner:/:/bin/sh")
elif program == "slurmd":
    assert sys.argv[1:] == ["-G"], sys.argv
    print("slurmd: Gres Name=gpu Type=fixture Count=1 Index=3 File=/dev/nvidia3")
    print("slurmd: Gres Name=gpu Type=fixture Count=1 Index=0 File=/dev/nvidia0")
else:
    assert sys.argv[1:] == ["--local", "--details", "show", "job", "4242"], sys.argv
    job = json.loads((state / "job.json").read_text())
    print(f"JobId=4242 UserId=person({{os.geteuid()}}) JobState={{job['state']}} NodeList={socket.gethostname()}")
    print(" Nodes={socket.gethostname()} CPU_IDs=0-3 GRES=gpu:fixture:1(IDX:0)")
"""
    # Keep host account lookup deterministic without requiring a directory service.
    for program in ("scontrol", "slurmd", "nvidia-smi", "getent"):
        if remote:
            assert not (tools / program).exists(), "Keep other SSH fixture tools intact"
            cleanup.callback((tools / program).unlink, missing_ok=True)
        write_python_launcher(tools / program, driver)
    editor_tools = tools
    if remote:
        # A local fallback must fail even when the SSH fixture lives on this machine.
        editor_tools = root / "editor-tools"
        editor_tools.mkdir()
        for program in ("squeue", "sinfo", "scontrol", "slurmd", "nvidia-smi", "getent"):
            write_python_launcher(
                editor_tools / program,
                "raise SystemExit('Monitoring query ran on the editor host instead of SSH')\n",
            )
    environment = fixture_environment(
        base,
        PATH=str(editor_tools) + os.pathsep + os.environ["PATH"],
        RODE_UI_TEST_STATE=str(base / "ui-state.json"),
    )
    with native_session(project_args(root, remote=remote), environment, root, label) as ui:

        def value(name, expected):
            target = name + ":" + hashlib.sha256(expected.encode()).hexdigest()
            ui.scroll_to_control(target, over="pane-Tools")
            ui.value(name, expected)

        def top_control(name):
            ui.scroll_to_control(name, over="pane-Tools", direction="up")
            ui.click(name)

        def gpu_processes():
            value("monitor-gpu-process-count", "2")
            ui.scroll_to_control(f"monitor-gpu-process:GPU-a:{os.getpid()}", over="pane-Tools")
            ui.value(
                f"monitor-gpu-process-owner:GPU-a:{os.getpid()}",
                account_name,
            )
            ui.click("monitor-gpu-only-mine")
            ui.value("monitor-gpu-process-count", "1")
            ui.click("monitor-gpu-only-mine")
            ui.value("monitor-gpu-process-count", "2")
            ui.scroll_to_control("monitor-gpu-process:GPU-b:4000000000", over="pane-Tools")
            ui.value("monitor-gpu-process-owner:GPU-b:4000000000", "Unknown")
            screenshot(ui.window, "gpu-processes.png")

        ui.command("System: Monitor")
        ui.click("monitor-view-slurm")
        ui.control("monitor-slurm-refresh", enabled=False)
        assert not queries.exists(), "Opening the monitor must not query the scheduler"
        ui.click("monitor-start")
        ui.value("monitor-slurm-overview-running", "4")
        ui.value("monitor-slurm-overview-queued", "12")
        ui.value("monitor-slurm-job-cpus:4242", "4 CPUs allocated")
        ui.value("monitor-slurm-job-gpus:4242", "1 GPU allocated")
        screenshot(ui.window, "queue-and-allocations.png")
        gpu_processes()
        top_control("monitor-view-host")
        value("monitor-gpu-owned:GPU-a", "Your job 4242 · 1 GPU process")
        screenshot(ui.window, "owned-gpu.png")
        top_control("monitor-view-slurm")
        ui.scroll_to_control("monitor-slurm-overview-partitions", over="pane-Tools")
        ui.click("monitor-slurm-overview-partitions")
        ui.control("monitor-slurm-overview-partitions-open")
        ui.click("monitor-slurm-overview-partitions")
        ui.control("monitor-slurm-overview-partitions-closed")
        ui.resize(800, 700)
        ui.control("monitor-slurm-job:4242")
        screenshot(ui.window, "narrow.png")
        ui.scroll_to_control("monitor-gpu-process:GPU-b:4000000000", over="pane-Tools")
        screenshot(ui.window, "narrow-processes.png")
        ui.scroll_to_control("monitor-slurm-refresh", over="pane-Tools", direction="up")

        # A failed scheduler refresh must retain the successful figures and live host reads.
        (state / "queue-error").touch()
        (state / "overview-error").touch()
        ui.click("monitor-slurm-refresh")
        ui.control("monitor-slurm-overview-error")
        ui.control("monitor-slurm-allocations-error")
        ui.value("monitor-slurm-overview-queued", "12")
        value("monitor-slurm-job-gpus:4242", "1 GPU allocated")
        (state / "queue-error").unlink()
        (state / "overview-error").unlink()
        job["state"] = "PENDING"
        (state / "job.json").write_text(json.dumps(job))
        top_control("monitor-slurm-refresh")
        ui.absent("monitor-slurm-overview-error")
        ui.absent("monitor-slurm-allocations-error")
        value("monitor-slurm-job-gpus:4242", "1 GPU requested")
        top_control("monitor-stop")
        ui.control("monitor-slurm-refresh", enabled=False)
        value("monitor-slurm-job-gpus:4242", "1 GPU requested")
        top_control("monitor-view-host")
        ui.control("monitor-sample")
        ui.control("monitor-start")

print(
    f"Slurm monitor: queue, allocations, explicit collection, refresh recovery and stopped caches passed ({label})."
)
