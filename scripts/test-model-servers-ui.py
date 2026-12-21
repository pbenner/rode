#!/usr/bin/env python3
"""Managed model profiles, native Slurm relay, agent selection and scoped stop."""

import hashlib
import json
import os
import shutil
import signal
import subprocess
from pathlib import Path

os.environ["RODE_UI_ARTIFACTS"] = str(
    Path(__file__).resolve().parent.parent / "target/model-servers-ui"
)
from fixture_support import fixture_directory, fixture_environment, read_preferences
from ui_fixture import native_session
from ui_harness import BINARY, ROOT, key, screenshot

with fixture_directory(prefix="rode-model-servers-ui-") as base:
    root = base / "project"
    tools = root / "tools"
    tools.mkdir(parents=True)
    model = root / "model"
    model.mkdir()
    for name in ["salloc", "squeue", "srun", "scancel", "sinfo"]:
        shutil.copy2(ROOT / "tests/fixtures/slurm.py", tools / name)
        (tools / name).chmod(0o700)
    (root / "slurm-state").mkdir()
    (root / "slurm-state/job.json").write_text(
        json.dumps({"id": "4242", "state": "RUNNING", "name": "existing-model-job"})
    )
    program = tools / "model-peer"
    shutil.copy2(ROOT / "tests/fixtures/model_server.py", program)
    program.chmod(0o700)
    # The peer records visibility without accessing devices. Give GPU profiles a
    # deterministic inherited set; CPU profiles must hide it only in their child.
    environment = fixture_environment(
        base,
        PATH=str(tools) + os.pathsep + os.environ["PATH"],
        CUDA_VISIBLE_DEVICES="0,1",
        CLAUDE_CODE_FILE_READ_MAX_OUTPUT_TOKENS="25000",
        MAX_MCP_OUTPUT_TOKENS="25000",
        BASH_MAX_OUTPUT_LENGTH="30000",
    )
    preferences = Path(environment["XDG_DATA_HOME"]) / "rode/app.ron"

    def saved_profiles():
        projects = json.loads(read_preferences(preferences).get("project_preferences", "{}"))
        return [profile for project in projects.values() for profile in project["model_profiles"]]

    def host_profiles():
        return json.loads(read_preferences(preferences).get("model_host_profiles", "{}"))

    def choose_path(ui, control, path):
        ui.click(control + "-browse")
        ui.click("file-picker-row:" + hashlib.sha256(str(path).encode()).hexdigest())
        ui.click("model-path-use")
        ui.value(control + "-value", str(path))

    def rpc(action):
        result = subprocess.run(
            [str(BINARY), "--session-service", "request"],
            input=json.dumps({"action": action}),
            text=True,
            capture_output=True,
            env=environment,
            timeout=10,
            check=True,
        )
        reply = json.loads(result.stdout)
        assert reply["kind"] != "error", reply
        return reply.get("data")

    with native_session([str(BINARY), str(root)], environment, root, "native") as ui:
        ui.dismiss_notice()
        assert not rpc("runtimes"), "Opening RODE must not start a model server"
        key("a", ("Control_L", "Shift_L"))
        ui.control("agent-composer")
        ui.click("agent-provider-menu")
        ui.click("agent-provider-Local")
        ui.absent("agent-settings-panel")
        ui.control("agent-local-url")
        ui.control("agent-local-model")
        ui.control("agent-manage-model-servers")
        ui.click("agent-provider-menu")
        ui.click("agent-provider-ClaudeLocal")
        ui.absent("agent-settings-panel")
        ui.absent("agent-sign-in")
        ui.control("agent-model-server")
        ui.click("agent-manage-model-servers")
        ui.absent("slurm-new")
        # Direct CPU and GPU choices are independent of any scheduler target.
        for backend, processor, flag in [
            ("colibri", "cpu", "none"),
            ("colibri", "gpu", "auto"),
            ("vllm", "cpu", "none"),
            ("vllm", "gpu", "auto"),
            ("ollama", "cpu", "none"),
            ("ollama", "gpu", "auto"),
        ]:
            ui.click("model-server-new")
            if backend == "colibri" and processor == "cpu":
                ui.absent("model-profile")
                screenshot(ui.window, "model-engine-without-profiles.png")
            else:
                ui.control("model-profile")
            if backend == "colibri" and processor == "gpu":
                ui.click("model-backend")
                ui.click("model-backend-ollama")
                ui.edit("model-profile-name", "Unsaved changes")
                ui.click("model-profile")
                ui.click("model-profile-choice:Direct colibri cpu")
                ui.value("model-backend-value", "Colibri")
                ui.value("model-profile-name-value", "Direct colibri cpu")
                ui.value("model-folder-value", str(model))
                screenshot(ui.window, "model-profile-and-engine.png")
            ui.click("model-backend")
            ui.click("model-backend-" + backend)
            if backend == "colibri":
                if processor == "cpu":
                    ui.value("model-thinking-value", "Server default")
                else:
                    ui.value("model-thinking-value", "Off")
                ui.click("model-thinking-" + ("off" if processor == "cpu" else "on"))
                ui.value("model-thinking-value", "Off" if processor == "cpu" else "On")
                screenshot(ui.window, "colibri-thinking-" + processor + ".png")
                if processor == "cpu":
                    ui.resize(850, 560)
                    ui.scroll_to_control("model-thinking-off", over="model-backend")
                    screenshot(ui.window, "colibri-thinking-compact.png")
                    ui.resize(1380, 900)
            else:
                ui.absent("model-thinking-on")
            ui.edit("model-profile-name", "Direct " + backend + " " + processor)
            ui.edit("model-program", str(program))
            ui.edit("model-folder", "fixture:latest" if backend == "ollama" else str(model))
            if backend == "colibri" and processor == "cpu":
                choose_path(ui, "model-program", program)
                ui.click("model-folder-browse")
                ui.resize(850, 560)
                ui.control("model-path-use")
                screenshot(ui.window, "model-folder-picker-compact.png")
                ui.click("model-path-use")
                ui.value("model-folder-value", str(model))
                ui.resize(1380, 900)
            if backend == "vllm" and processor == "cpu":
                # vLLM supports either a local file/folder or a typed Hub ID.
                weights = model / "model.safetensors"
                weights.touch()
                ui.edit("model-folder", str(weights))
                choose_path(ui, "model-folder", weights)
                ui.edit("model-folder", str(model))
            if backend == "ollama":
                ui.edit("model-ollama-store", str(model))
                ui.click("model-ollama-store-browse")
                ui.click("model-path-use")
                ui.value("model-ollama-store-value", str(model))
                ui.value("model-folder-value", "fixture:latest")
            ui.edit("model-id", "direct-" + backend + "-" + processor)
            ui.click("model-device-" + processor)
            if backend == "ollama":
                screenshot(ui.window, "ollama-" + processor + "-form.png")
                if processor == "gpu":
                    ui.resize(850, 560)
                    ui.control("model-profile")
                    ui.control("model-backend")
                    screenshot(ui.window, "model-selectors-compact.png")
                    ui.scroll_to_control("model-ollama-store", over="model-backend")
                    screenshot(ui.window, "ollama-compact-form.png")
                    ui.resize(1380, 900)
            if backend == "vllm":
                ui.edit("model-vllm-tool-parser", "hermes")
                ui.click("model-vllm-settings")
                ui.scroll_to_control("model-vllm-reasoning-parser", over="model-vllm-settings")
                ui.edit("model-vllm-reasoning-parser", "deepseek_r1")
                screenshot(ui.window, "vllm-" + processor + "-form.png")
                ui.scroll_to_control(
                    "model-vllm-settings", over="model-vllm-reasoning-parser", direction="up"
                )
                ui.click("model-vllm-settings")
            ui.value("model-target-value", "host")
            ui.value("model-server-start-destination", "project host")
            failed_gpu = None
            if backend == "colibri" and processor == "gpu":
                (model / "no-gpu").touch()
                ui.click("model-server-start")
                ui.control("model-server-status:Failed")
                failed = next(item for item in rpc("runtimes") if item["kind"] == "inference")
                failed_gpu = failed["id"]
                ui.wait(
                    lambda: any(
                        item["id"] == failed["id"] and not item["alive"] for item in rpc("runtimes")
                    ),
                    "GPU fallback did not stop the model worker",
                )
                worker = json.loads((model / "worker.json").read_text())
                for pid in (worker["pid"], worker["child_pid"]):
                    ui.wait(
                        lambda pid=pid: not Path(f"/proc/{pid}").exists(),
                        "CPU fallback process survived",
                    )
                ui.value("model-server-target:" + failed["id"], "Project host")
                screenshot(ui.window, "colibri-gpu-unavailable.png")
                (model / "no-gpu").unlink()
                ui.click("model-server-edit:" + failed["id"])
                ui.value("model-server-start-destination", "project host")
            if backend == "colibri" and processor == "cpu":
                (model / "no-gpu").touch()
            ui.click("model-server-start")
            ui.control("model-server-status:Ready")
            if failed_gpu:
                ui.click("model-server-dismiss:" + failed_gpu)
                ui.wait(
                    lambda: all(item["id"] != failed_gpu for item in rpc("runtimes")),
                    "Failed GPU server did not dismiss",
                )
                # Host removal precedes the UI catalog update. Its remaining
                # card can still move the next server's Stop button.
                ui.absent("model-server-dismiss:" + failed_gpu)
            (model / "no-gpu").unlink(missing_ok=True)
            direct = next(item for item in rpc("runtimes") if item["kind"] == "inference")
            assert direct.get("target") is None, direct
            ui.value("model-server-target:" + direct["id"], "Project host")
            worker = json.loads((model / "worker.json").read_text())
            assert worker["job"] is None and worker["gpu"] == flag, worker
            assert worker["backend"] == backend, worker
            if backend == "ollama":
                assert worker["visible"] == ("-1" if processor == "cpu" else "0,1"), worker
                load = json.loads((model / "load.json").read_text())
                assert load["options"]["num_ctx"] == 32768, load
            if backend == "vllm":
                assert worker["visible"] == ("" if processor == "cpu" else "0,1"), worker
                assert worker["args"]["tool_call_parser"] == "hermes", worker
                assert worker["args"]["reasoning_parser"] == "deepseek_r1", worker
            if backend == "colibri" and processor == "cpu":
                # Deleting the only preset must persist without losing the form
                # or stopping the server that was launched from that preset.
                ui.wait(lambda: len(saved_profiles()) == 1, "First profile was not saved")
                original = saved_profiles()
                ui.click("model-server-new")
                ui.edit("model-profile-name", "Unsaved changes")
                ui.control("model-profile-delete", enabled=False)
                ui.click("model-profile")
                ui.click("model-profile-choice:Direct colibri cpu")
                ui.click("model-profile-delete")
                ui.absent("model-profile")
                ui.value("model-profile-name-value", "Direct colibri cpu")
                ui.value("model-program-value", str(program))
                ui.value("model-folder-value", str(model))
                ui.value("model-target-value", "host")
                ui.value("model-thinking-value", "Off")
                ui.wait(lambda: saved_profiles() == [], "Deleted profile remained in preferences")
                running = next(item for item in rpc("runtimes") if item["id"] == direct["id"])
                assert running["alive"] and Path(f"/proc/{worker['pid']}").exists(), running
                ui.click("model-server-form-close")
            ui.click("model-server-stop:" + direct["id"])
            ui.click("model-server-stop-confirm")
            ui.wait(lambda: not rpc("runtimes"), "Direct server did not stop")
            ui.wait(lambda: not Path(f"/proc/{worker['pid']}").exists(), "Direct worker survived")
            ui.wait(
                lambda: not Path(f"/proc/{worker['child_pid']}").exists(),
                "Model engine child survived",
            )
            if backend == "colibri" and processor == "cpu":
                ui.click("model-server-edit:" + direct["id"])
                ui.value("model-backend-value", "Colibri")
                ui.value("model-profile-name-value", "Direct colibri cpu")
                ui.value("model-program-value", str(program))
                ui.value("model-folder-value", str(model))
                ui.value("model-target-value", "host")
                ui.value("model-thinking-value", "Off")
                ui.absent("model-profile")
                ui.click("model-profile-save")
                ui.wait(
                    lambda: saved_profiles() == original, "Deleted profile could not be saved again"
                )
                ui.control("model-profile-delete")
                ui.click("model-server-form-close")
            ui.click("model-server-dismiss:" + direct["id"])
            ui.absent("model-server-dismiss:" + direct["id"])
        (model / "worker.json").unlink()
        ui.command("Slurm: Manage allocations")
        # Discovery inserts the capacity overview above the allocation rows.
        # Observe its final layout before clicking a row that can move during loading.
        ui.value("slurm-overview-queued", "12")
        ui.click("model-server-for-job:4242")
        ui.absent("slurm-new")
        ui.edit("model-profile-name", "Qwen fixture")
        missing_program = tools / "colibri-not-installed"
        ui.edit("model-program", str(missing_program))
        ui.edit("model-folder", str(model))
        ui.edit("model-id", "fixture-colibri")
        ui.click("model-thinking-on")
        ui.value("model-thinking-value", "On")
        ui.value("model-target-value", "4242")
        ui.value("model-server-start-destination", "Slurm 4242")
        ui.click("model-server-start")
        ui.control("model-server-status:Failed")
        failed = next(item for item in rpc("runtimes") if item["kind"] == "inference")
        assert not failed["alive"] and not failed["busy"], failed
        assert (root / "slurm-state/job.json").exists(), "Missing Colibri cancelled the allocation"
        assert not (model / "worker.json").exists(), "A different engine was started"
        screenshot(ui.window, "colibri-unavailable.png")
        ui.click("model-server-edit:" + failed["id"])
        ui.value("model-target-value", "4242")
        ui.value("model-program-value", str(missing_program))
        ui.edit("model-program", str(program))
        ui.click("model-server-start")
        ui.control("model-server-status:Ready")
        ui.click("model-server-dismiss:" + failed["id"])
        ui.wait(
            lambda: all(item["id"] != failed["id"] for item in rpc("runtimes")),
            "Dismissing the failed server left retained state",
        )
        ui.absent("model-server-dismiss:" + failed["id"])
        runtimes = rpc("runtimes")
        server = next(item for item in runtimes if item["kind"] == "inference")
        assert server["target"]["id"] == "4242", server
        ui.value("model-server-target:" + server["id"], "Slurm allocation 4242")
        ui.value("model-server-thinking:" + server["id"], "On")
        assert not server["persistent"], server
        worker = json.loads((model / "worker.json").read_text())
        assert worker["job"] == "4242" and worker["visible"] == "0,1", worker
        screenshot(ui.window, "managed-server.png")
        ui.click("model-server-new")
        ui.value("model-target-value", "host")
        ui.value("model-folder-value", str(model))
        ui.click("model-server-form-close")
        ui.layout(
            lambda state: all(button["name"] != "model-folder" for button in state["buttons"]),
            "Model profile form did not close",
        )
        # Changing the provider and selecting the native server must require no wrapper or API key.
        key("a", ("Control_L", "Shift_L"))
        ui.control("agent-composer")
        ui.click("agent-provider-menu")
        ui.click("agent-provider-ClaudeLocal")
        ui.click("agent-settings")
        ui.edit("agent-claude-executable", str(program))
        ui.click("agent-settings")
        ui.absent("agent-settings-panel")
        ui.absent("agent-sign-in")
        ui.control("agent-manage-model-servers")
        ui.click("agent-model-server")
        ui.click("agent-model-server-choice:" + server["id"])
        ui.resize(900, 700)
        ui.control("agent-composer")
        ui.control("agent-model-server")
        screenshot(ui.window, "claude-local-server-selection.png")
        ui.resize(1380, 900)
        # The same selected server also works for Codex without copying URLs or keys.
        ui.click("agent-provider-menu")
        ui.click("agent-provider-Local")
        ui.absent("agent-local-url")
        ui.absent("agent-sign-in")
        ui.click("agent-settings")
        ui.edit("agent-codex-executable", str(program))
        ui.click("agent-settings")
        ui.edit("agent-composer", "Use the managed model with Codex")
        ui.press("agent-composer", "Return")
        ui.value("agent-response", "MANAGED_CODEX_OK")
        ui.control("agent-idle")
        ui.click("agent-model-menu")
        ui.control("agent-reasoning-custom")
        key("Escape")
        ui.click("agent-provider-menu")
        ui.click("agent-provider-ClaudeLocal")
        ui.edit("agent-composer", "Use the managed model")
        ui.press("agent-composer", "Return")
        ui.value("agent-response", "MANAGED_MODEL_OK")
        ui.control("agent-idle")
        request = json.loads((model / "request.json").read_text())["body"]
        assert request["thinking"] == {"type": "enabled"}
        assert request["output_config"] == {"effort": "xhigh"}
        ui.click("agent-model-menu")
        ui.control("agent-managed-reasoning-help")
        key("Escape")
        ui.absent("agent-managed-reasoning-help")
        agent_environment = json.loads((root / "model-agent-used.json").read_text())
        assert agent_environment["permission_mode"] == "default", agent_environment
        assert agent_environment["context"] == "32768", agent_environment
        assert agent_environment["file_read_tokens"] == "4096", agent_environment
        assert agent_environment["mcp_output_tokens"] == "4096", agent_environment
        assert agent_environment["bash_output_characters"] == "16384", agent_environment
        ui.click("agent-access-menu")
        ui.click("agent-acp-option-mode")
        ui.control("agent-acp-choice-mode-auto", enabled=False)
        ui.control("agent-acp-choice-mode-default")
        key("Escape")
        key("Escape")
        assert (
            json.loads((root / "model-agent-used.json").read_text())["model"] == "fixture-colibri"
        )
        ui.wait(
            lambda: "fixture-colibri" in json.dumps(read_preferences(preferences)),
            "Model profile was not saved",
        )
        ui.command("Models: Manage model servers")
        # Kill only this fixture GUI's log attachment. The native agent retains
        # inference; reconnect must claim the existing server without respawning it.
        pending = [ui.process.pid]
        bridges = []
        while pending:
            parent = pending.pop()
            try:
                children = set()
                for task in Path(f"/proc/{parent}/task").iterdir():
                    try:
                        children.update((task / "children").read_text().split())
                    except FileNotFoundError:
                        continue
            except FileNotFoundError:
                continue
            for child in children:
                pending.append(int(child))
                try:
                    arguments = Path(f"/proc/{child}/cmdline").read_bytes().split(b"\0")
                except FileNotFoundError:
                    continue
                if b"attach-runtime" in arguments and server["id"].encode() in arguments:
                    bridges.append(int(child))
        assert len(bridges) == 1, ("Expected one owned model log attachment", bridges)
        os.kill(bridges[0], signal.SIGKILL)
        ui.control("model-server-reconnect:" + server["id"])
        ui.wait(
            lambda: any(
                item["id"] == server["id"] and not item["attached"] for item in rpc("runtimes")
            ),
            "Lost log attachment retained ownership",
        )
        ui.click("model-server-reconnect:" + server["id"])
        ui.wait(
            lambda: any(
                item["id"] == server["id"] and item["attached"] for item in rpc("runtimes")
            ),
            "Model log did not reattach",
        )
        ui.absent("model-server-reconnect:" + server["id"])
        assert json.loads((model / "worker.json").read_text())["pid"] == worker["pid"]
        ui.click("model-server-stop:" + server["id"])
        ui.click("model-server-stop-confirm")
        ui.wait(
            lambda: all(item["id"] != server["id"] for item in rpc("runtimes")),
            "Confirmed model stop was not acknowledged",
        )
        assert (root / "slurm-state/job.json").exists(), "Stopping a model cancelled the allocation"
        ui.wait(
            lambda: not Path(f"/proc/{worker['pid']}").exists(), "Stopped model process survived"
        )
        # A cached Ready snapshot must never advertise an explicitly stopped
        # server, nor silently replace it with a provider connection.
        key("a", ("Control_L", "Shift_L"))
        ui.control("agent-composer")
        ui.control("agent-model-server-unavailable")
        ui.click("agent-model-server")
        ui.control("agent-model-server-choice:" + server["id"], enabled=False)
        ui.click("agent-model-server-default")
        ui.absent("agent-model-server-unavailable")
        # The existing allocation form returns to this tool with the draft intact.
        # Only the exact newly created owner can resolve the queued selection.
        ui.command("Models: Manage model servers")
        ui.click("model-server-dismiss:" + server["id"])
        ui.absent("model-server-dismiss:" + server["id"])
        ui.click("model-server-new")
        ui.click("model-backend")
        ui.click("model-backend-vllm")
        ui.edit("model-vllm-tool-parser", "hermes")
        ui.edit("model-profile-name", "New allocation model")
        ui.edit("model-program", str(program))
        ui.edit("model-folder", str(model))
        ui.edit("model-id", "new-allocation-model")
        ui.click("model-device-cpu")
        ui.click("model-target")
        ui.click("model-new-allocation")
        ui.click("slurm-close")
        ui.value("model-id-value", "new-allocation-model")
        ui.value("model-target-value", "host")
        ui.click("model-target")
        ui.click("model-new-allocation")
        (root / "slurm-state/job.json").unlink()
        ui.click("slurm-create")
        ui.control("model-allocation-waiting")
        ui.scroll_to_control("model-server-form-close", over="model-allocation-waiting")
        ui.control("model-server-start", enabled=False)
        ui.wait(
            lambda: (root / "slurm-state/job.json").exists(),
            "Allocation was not submitted",
        )
        assert json.loads((root / "slurm-state/job.json").read_text())["state"] == "PENDING"
        (root / "slurm-state/grant").touch()
        ui.value("model-target-value", "4242")
        ui.control("model-server-start")
        ui.absent("model-allocation-waiting")
        ui.value("model-id-value", "new-allocation-model")
        ui.click("model-server-start")
        ui.control("model-server-status:Ready")
        allocated = next(item for item in rpc("runtimes") if item["kind"] == "inference")
        assert allocated["target"]["id"] == "4242", allocated
        worker = json.loads((model / "worker.json").read_text())
        assert worker["job"] == "4242" and worker["gpu"] == "none", worker
        assert worker["backend"] == "vllm", worker
        screenshot(ui.window, "new-allocation-model.png")
        ui.click("model-server-stop:" + allocated["id"])
        ui.click("model-server-stop-confirm")
        ui.wait(
            lambda: all(item["id"] != allocated["id"] for item in rpc("runtimes")),
            "Allocation model did not stop",
        )
        assert (root / "slurm-state/job.json").exists(), "Model stop cancelled the new allocation"
        owner = next(item for item in rpc("list") if item.get("allocation"))
        ui.command("Slurm: Manage allocations")
        ui.click("slurm-owner-cancel:" + owner["id"])
        ui.click("session-confirm")
        ui.wait(lambda: not (root / "slurm-state/job.json").exists(), "Allocation did not cancel")
        ui.command("Models: Manage model servers")
        ui.click("model-server-new")
        ui.click("model-profile-host")
        ui.edit("model-profile-name", "Host-wide model")
        ui.scroll_to_control("model-profile-save", over="model-profile-name")
        ui.click("model-profile-save")
        ui.wait(lambda: len(host_profiles()) == 1, "Host profile did not persist")
        assert all(p["name"] != "Host-wide model" for p in saved_profiles())
        screenshot(ui.window, "host-profile.png")
        ui.click("model-server-form-close")
    # A host preset is available from another project, without copying project presets.
    another = base / "another-project"
    another.mkdir()
    with native_session([str(BINARY), str(another)], environment, another, "host-profile") as ui:
        ui.dismiss_notice()
        ui.command("Models: Manage model servers")
        assert not rpc("runtimes"), "Loading a host preset started a model server"
        ui.click("model-server-new")
        ui.value("model-profile-name-value", "Host-wide model")
        ui.value("model-program-value", str(program))
        ui.click("model-profile-delete")
        ui.wait(lambda: not host_profiles(), "Deleted host profile remained saved")
        ui.absent("model-profile")
        ui.value("model-profile-name-value", "Host-wide model")
        ui.scroll_to_control("model-server-form-close", over="model-profile-name")
        ui.click("model-server-form-close")
    print(
        "Model servers: Colibri/vLLM/Ollama, direct CPU/GPU, new and existing allocations, profile repair, streamed chat, log reattachment and independent shutdown passed."
    )
