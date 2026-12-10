#!/usr/bin/env python3
"""Reserve through native controls, select a Slurm notebook target and change it."""

import json
import os
import shutil
import subprocess
from pathlib import Path

os.environ["RODE_UI_ARTIFACTS"] = str(
    Path(__file__).resolve().parent.parent / "target/slurm-notebook-ui"
)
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
    wait_for_effect,
)


def save_completed(ui, source):
    state = ui.layout(
        lambda state: state.get("notebook") is not None and not state["notebook"]["busy"],
        "Kernel run did not finish",
    )
    expected = state["notebook"]["cells"][0]["execution_count"]
    key("s", ("Control_L",))
    ui.layout(
        lambda state: (state.get("notebook") or {}).get("saved") is True,
        "Notebook save was not acknowledged",
    )
    ui.wait(
        lambda: json.loads(source.read_text())["cells"][0]["execution_count"] == expected,
        "Completed notebook output did not save",
    )


with fixture_directory(prefix="rode-slurm-notebook-ui-") as base:
    root = base / "project"
    tools = root / "tools"
    tools.mkdir(parents=True)
    python = Path(os.environ["RODE_TEST_JUPYTER"]).absolute()
    (root / ".venv").symlink_to(python.parent.parent)
    for name in ["salloc", "srun", "squeue", "scancel", "sinfo"]:
        shutil.copy2(ROOT / "tests/fixtures/slurm.py", tools / name)
        (tools / name).chmod(0o755)
    state = root / "slurm-state"
    state.mkdir()
    (state / "grant").touch()
    book = json.loads((ROOT / "tests/fixtures/notebook.ipynb").read_text())
    book["cells"] = [
        dict(
            cell_type="code",
            metadata={},
            outputs=[],
            execution_count=None,
            source="import json, os\nfrom pathlib import Path\n"
            "counter = globals().get('counter', 0) + 1\n"
            "ready = Path('executed.json')\n"
            "pending = ready.with_suffix('.pending')\n"
            "pending.write_text(json.dumps(dict(job=os.environ.get('SLURM_JOB_ID'), "
            "gpu=os.environ.get('CUDA_VISIBLE_DEVICES'), counter=counter)))\n"
            "pending.replace(ready)\nprint(counter)",
        )
    ]
    (root / "demo.ipynb").write_text(json.dumps(book))
    env = fixture_environment(
        base,
        PATH=str(tools) + os.pathsep + os.environ["PATH"],
        XDG_CONFIG_HOME=str(base / "config"),
        XDG_DATA_HOME=str(base / "data"),
        RODE_SESSION_DIR=str(base / "runtime"),
    )

    def rpc(action, **values):
        result = json.loads(
            subprocess.check_output(
                [str(BINARY), "--session-service", "request"],
                input=json.dumps(dict(action=action, **values)).encode(),
                env=env,
                timeout=15,
            )
        )
        assert result["kind"] != "error", result
        return result.get("data")

    owner = None
    process, window = None, None
    with (ARTIFACTS / "native.log").open("w") as log:
        try:
            process = subprocess.Popen(
                [str(BINARY), str(root), "--theme", "carbon"], env=env, stdout=log, stderr=log
            )

            ui = project_ui(process, env, root, log.name)
            window = ui.window
            command = ui.command
            command("Slurm: Manage allocations")
            ui.click("slurm-new")
            ui.click("slurm-keep")
            screenshot(window, "reserve-form.png")
            ui.click("slurm-create")
            ui.wait(
                lambda: (state / "job.json").exists(), "Reserve button did not submit", timeout=30
            )
            ui.wait(
                lambda: json.loads((state / "job.json").read_text())["state"] == "RUNNING",
                "Reservation was not granted",
                timeout=30,
            )
            owner = next(info for info in rpc("list") if info.get("allocation"))
            assert owner["persistent"]
            assert owner["mode"] == "NORMAL MODE", owner
            screenshot(window, "reserved.png")
            ui.open_file("demo.ipynb")
            screenshot(window, "notebook.png")
            ui.click("notebook-settings")
            ui.click("notebook-refresh-targets")
            ui.control("notebook-targets-ready")
            ui.click("notebook-target")
            screenshot(window, "targets.png")
            ui.click("notebook-target:4242")
            ui.value("notebook-target-value", "4242")
            command("Notebook: Run all cells")
            marker = root / "executed.json"
            # The kernel publishes a complete record by rename, so existence
            # acknowledges the data rather than merely opening the output file.
            ui.wait(marker.exists, "Notebook did not execute on selected target", timeout=30)
            result = json.loads(marker.read_text())
            assert result == dict(job="4242", gpu="0,1", counter=1), result
            screenshot(window, "compute-kernel.png")
            # Toggle persistence on the existing kernel, then destroy the entire desktop.
            ui.click("notebook-persistence")
            ui.wait(
                lambda: any(i["persistent"] for i in rpc("runtimes")),
                "Kernel persistence was not acknowledged",
                timeout=30,
            )
            kernel = next(i for i in rpc("runtimes") if i["persistent"])
            save_completed(ui, root / "demo.ipynb")
            close_window(window, process)
            wait_for_effect(
                lambda: any(i["id"] == kernel["id"] and not i["attached"] for i in rpc("runtimes")),
                "Kernel did not detach",
                timeout=30,
            )
            # Reattach with a different UI interpreter selection. The retained
            # kernel must keep its captured interpreter and Python variables.
            preferences = base / "data/rode/app.ron"
            storage = read_preferences(preferences)
            saved = json.loads(storage.get("project_preferences", "{}"))
            profile = json.dumps([None, str(root)], separators=(",", ":"))
            saved.setdefault(profile, {})["python"] = str(python)
            storage["project_preferences"] = json.dumps(saved)
            preferences.write_text(json.dumps(storage, ensure_ascii=False))
            process = subprocess.Popen(
                [str(BINARY), str(root), "--theme", "carbon"], env=env, stdout=log, stderr=log
            )
            window = None
            ui = project_ui(process, env, root, log.name)
            window = ui.window
            command = ui.command
            ui.open_file("demo.ipynb")
            screenshot(window, "before-reattach.png")
            # A newly opened view starts compact; reveal its lifetime controls.
            ui.click("notebook-settings")
            ui.click("notebook-reattach")
            ui.wait(
                lambda: any(i["id"] == kernel["id"] and i["attached"] for i in rpc("runtimes")),
                "Kernel did not reattach",
                timeout=30,
            )
            ui.layout(
                lambda state: state.get("notebook") is not None and not state["notebook"]["busy"],
                "Reattached kernel did not become ready",
            )
            marker.unlink()
            command("Notebook: Run all cells")
            ui.wait(marker.exists, "Reattached kernel did not execute", timeout=30)
            result = json.loads(marker.read_text())
            assert result == dict(job="4242", gpu="0,1", counter=2), result
            screenshot(window, "reattached-kernel.png")
            # Restart a persistent compute kernel without releasing its allocation.
            save_completed(ui, root / "demo.ipynb")
            marker.unlink()
            previous = next(i for i in rpc("runtimes") if i["alive"])
            command("Notebook: Restart kernel")
            restarted = ui.wait(
                lambda: next(
                    (i for i in rpc("runtimes") if i["alive"] and i["id"] != previous["id"]),
                    None,
                ),
                "Restart did not replace the compute kernel",
                timeout=30,
            )
            ui.control("notebook-kernel-ready", timeout=30)
            restarted = next(i for i in rpc("runtimes") if i["id"] == restarted["id"])
            assert restarted["target"] == previous["target"], restarted
            assert restarted["python"] == previous["python"], restarted
            assert restarted["persistent"], restarted
            assert not marker.exists(), "Restart executed a cell automatically"
            assert any(info["id"] == owner["id"] for info in rpc("list"))
            command("Notebook: Run all cells")
            ui.wait(marker.exists, "Restarted compute kernel did not execute", timeout=30)
            assert json.loads(marker.read_text()) == dict(job="4242", gpu="0,1", counter=1)
            # Changing to the host stops the old kernel and resets its live variables.
            marker.unlink()
            ui.click("notebook-target")
            ui.click("notebook-target:host")
            ui.value("notebook-target-value", "4242")
            ui.click("notebook-execution-confirm")
            ui.value("notebook-target-value", "host")
            command("Notebook: Run all cells")
            ui.wait(marker.exists, "Host kernel did not start after changing target", timeout=30)
            result = json.loads(marker.read_text())
            assert result["job"] is None and result["counter"] == 1, result
            host_kernel = next(i for i in rpc("runtimes") if i["alive"] and i["target"] is None)
            assert host_kernel["python"] == str(python), host_kernel
            assert (state / "job.json").exists(), "Changing kernels released the reservation"
            assert any(info["id"] == owner["id"] for info in rpc("list"))
            screenshot(window, "host-kernel.png")
            save_completed(ui, root / "demo.ipynb")
            close_window(window, process)
        except Exception:
            if process and process.poll() is None and window:
                screenshot(window, "failure.png")
            raise
        finally:
            if process and process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
            for info in rpc("runtimes") or []:
                rpc("end_runtime", id=info["id"], policy=info["policy"])
            for info in rpc("list") or []:
                rpc("end", id=info["id"], policy=info["policy"])
            wait_for_effect(
                lambda: not rpc("runtimes") and not rpc("list"),
                "Notebook fixture services did not stop",
                timeout=30,
            )
            if owner is not None:
                wait_for_effect(
                    (state / "ended").exists,
                    "Allocation fixture did not finish shutting down",
                    timeout=30,
                )
print(
    "Notebook reservation, compute execution, desktop restart, kernel reattachment and target restart passed"
)
