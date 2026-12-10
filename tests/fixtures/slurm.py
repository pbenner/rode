#!/usr/bin/python3
"""Deterministic Slurm peer: explicit grant/cancel files, no scheduler or GPU access.

Copy this executable as salloc/srun/squeue/scancel/sinfo into a fixture's tools directory.
The parent project contains slurm-state; grant releases the pending request and
expire revokes it. Revocation signals the command only with --kill-command=TERM,
matching salloc rather than hiding a missing launcher lifetime option.
"""

import json
import os
import signal
import subprocess
import sys
import time
from pathlib import Path

state = Path(__file__).parent.parent / "slurm-state"
state.mkdir(exist_ok=True)
record = state / "job.json"
program = Path(sys.argv[0]).name


def write_job(job):
    temporary = record.with_suffix(".tmp")
    temporary.write_text(json.dumps(job))
    temporary.replace(record)


def run():
    if program == "salloc":
        arguments = sys.argv[1:]
        index = next(i for i, value in enumerate(arguments) if not value.startswith("--"))
        options, command = arguments[:index], arguments[index:]
        assert "SLURM_JOB_ID" not in os.environ
        assert "SLURM_STEP_GPUS" not in os.environ
        assert "SLURM_CLUSTERS" not in os.environ
        assert not any(key.startswith(("SALLOC_", "SRUN_")) for key in os.environ)
        job = dict(
            id="4242",
            state="PENDING",
            name=next(
                value.split("=", 1)[1] for value in options if value.startswith("--job-name=")
            ),
            args=options,
            pid=os.getpid(),
        )
        cancelled = False

        def stop(_signal, _frame):
            raise SystemExit(1)

        def cancel(_signal, _frame):
            nonlocal cancelled
            cancelled = True

        signal.signal(signal.SIGTERM, stop)
        signal.signal(signal.SIGHUP, stop)
        signal.signal(signal.SIGINT, stop)
        signal.signal(signal.SIGUSR1, cancel)
        write_job(job)
        child = None
        try:
            deadline = time.monotonic() + 120
            while not (state / "grant").exists():
                if cancelled or (state / "expire").exists():
                    return 1
                assert time.monotonic() < deadline, "Fixture allocation was never granted"
                time.sleep(0.05)
            job["state"] = "RUNNING"
            write_job(job)
            env = dict(
                os.environ,
                SLURM_JOB_ID="4242",
                SLURM_JOBID="4242",
                SLURM_JOB_GPUS="0,1",
                SLURM_JOB_NODELIST="gpu-test",
                SLURM_CPUS_PER_TASK="4",
            )
            child = subprocess.Popen(command, env=env)
            pending_pid = state / "command.pid.tmp"
            pending_pid.write_text(str(child.pid))
            pending_pid.replace(state / "command.pid")
            print(f"salloc: Granted job allocation {job['id']}", flush=True)
            revoked = False
            while child.poll() is None:
                if not revoked and (cancelled or (state / "expire").exists()):
                    record.unlink(missing_ok=True)
                    revoked = True
                    if "--kill-command=TERM" in options:
                        child.send_signal(signal.SIGTERM)
                time.sleep(0.05)
            return child.returncode
        finally:
            if child and child.poll() is None:
                child.send_signal(signal.SIGHUP)
                try:
                    child.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()
            record.unlink(missing_ok=True)
            (state / "ended").write_text("released")
    if program == "srun":
        args = sys.argv[1:]
        terminal = args[0] == "--pty"
        if terminal:
            args = args[1:]
        assert args[:5] == [
            "--jobid=4242",
            "--overlap",
            "--export=ALL",
            "--nodes=1",
            "--ntasks=1",
        ]
        assert record.exists() and json.loads(record.read_text())["state"] == "RUNNING"
        assert "SLURM_JOB_ID" not in os.environ
        assert not any(key.startswith(("SALLOC_", "SRUN_")) for key in os.environ)
        (state / "step.json").write_text(json.dumps(args[:5]))
        command = args[5:]
        os.environ.update(
            SLURM_JOB_ID="4242",
            SLURM_JOBID="4242",
            SLURM_JOB_GPUS="0,1",
            SLURM_STEP_ID="0",
            SLURM_STEP_GPUS="0,1",
            SLURM_GPUS_ON_NODE="2",
            CUDA_VISIBLE_DEVICES="0,1",
        )
        child = subprocess.Popen(command, start_new_session=True)

        def exited():
            # Keep the leader waitable until the entire simulated Slurm step
            # has been signalled. Popen.poll() reaps it and can leave an engine
            # child alive when the compute worker exits on a startup failure.
            return os.waitid(os.P_PID, child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT) is not None

        def end_step(_signal=None, _frame=None):
            try:
                os.killpg(child.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass

        signal.signal(signal.SIGTERM, end_step)
        signal.signal(signal.SIGHUP, end_step)
        try:
            while not exited() and record.exists():
                time.sleep(0.05)
        finally:
            # No handler may address this group after wait() releases its ID.
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            signal.signal(signal.SIGHUP, signal.SIG_IGN)
            end_step()
            deadline = time.monotonic() + 3
            while not exited() and time.monotonic() < deadline:
                time.sleep(0.01)
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.wait()
        return child.returncode
    if program == "squeue":
        if (state / "queue-error").exists():
            print("Fixture scheduler unavailable", file=sys.stderr)
            return 1
        if "--user" not in sys.argv:
            assert sys.argv[sys.argv.index("--format") + 1] == "%P|%T|%K"
            assert "--local" in sys.argv
            for row in [
                "gpu|RUNNING|N/A",
                "gpu|RUNNING|N/A",
                "cpu|RUNNING|N/A",
                "debug|RUNNING|N/A",
                "gpu|PENDING|[0-7%2]",
                "cpu|PENDING|N/A",
                "cpu|PENDING|N/A",
                "cpu|PENDING|N/A",
                "gpu,debug|PENDING|N/A",
            ]:
                print(row)
            return 0
        assert sys.argv[sys.argv.index("--user") + 1] == str(os.geteuid())
        if record.exists():
            job = json.loads(record.read_text())
            if "--jobs" in sys.argv:
                assert sys.argv[sys.argv.index("--jobs") + 1] == job["id"]
                print(f"{job['id']}|{job['state']}|{job['name']}")
            else:
                options = job.get("args", ["--gpus=2"])

                def option(name, default):
                    return next(
                        (
                            value.split("=", 1)[1]
                            for value in options
                            if value.startswith(name + "=")
                        ),
                        default,
                    )

                total = option("--gpus", "0")
                gres = option("--gres", "")
                per_job = "gres/gpu:" + total if total != "0" else "N/A"
                per_node = (
                    ",".join("gres/" + resource for resource in gres.split(",")) if gres else "N/A"
                )
                nodes = option("--nodes", "1")
                accounting = "cpu=4,mem=80G,node=1"
                if job["state"] == "RUNNING" and not (state / "gpu-accounting-omitted").exists():
                    gpu_count = (
                        sum(
                            int(resource.rsplit(":", 1)[1])
                            for resource in gres.split(",")
                            if resource.startswith("gpu:")
                        )
                        * int(nodes)
                        if gres
                        else int(total)
                    )
                    if gpu_count:
                        accounting += f",gres/gpu={gpu_count}"
                print(
                    f"{job['id']}|{job['state']}|0:00|1:00:00|gpu-test|{accounting}|"
                    f"{per_job}|{per_node}|cpu=4|N/A|{nodes}|{nodes}|*|{job['name']}"
                )
        return 0
    if program == "sinfo":
        if (state / "overview-error").exists():
            print("Fixture capacity restricted", file=sys.stderr)
            return 1
        assert "--Node" in sys.argv and "--local" in sys.argv
        for row in [
            "gpu|n1|24/8/0/32|mixed|gpu:a100:4(S:0-1)|gpu:a100:3(IDX:0,1,2)|up",
            "debug|n1|24/8/0/32|mixed|gpu:a100:4(S:0-1)|gpu:a100:3(IDX:0,1,2)|up",
            "gpu|n2|16/16/0/32|mixed+drain|gpu:4|gpu:1(IDX:0)|up",
            "cpu|n3|0/64/0/64|idle|(null)|(null)|up",
        ]:
            print(row)
        return 0
    if program == "scancel":
        assert sys.argv[1:] == ["--user", str(os.geteuid()), "--", "4242"]
        job = json.loads(record.read_text())
        os.kill(job["pid"], signal.SIGUSR1)
        (state / "cancelled").write_text(job["id"])
        return 0
    raise AssertionError(program)


sys.exit(run())
