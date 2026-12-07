#!/usr/bin/env python3
"""Encrypted-project UI fails closed and preserves dirty local/SSH buffers."""

import hashlib
import json
import os
import shlex
import shutil
import subprocess
from functools import partial
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/vaults-ui")
from ui_fixture import project_ui
from ui_harness import (
    ARTIFACTS,
    BINARY,
    close_window,
    fixture_directory,
    fixture_environment,
    key,
    request_close,
    screenshot,
    text,
    wait_for_effect,
    wait_for_window,
)

wait_for = partial(wait_for_effect, timeout=15)


def cleanup_result(cipher, remote, environment):
    """Check the fixture's real host lock result; namespace restrictions must fail closed."""
    command = [str(BINARY), "--vault-helper"]
    if remote:
        command = [
            "ssh",
            "-F",
            os.environ["RODE_TEST_SSH_CONFIG"],
            "-T",
            "rode-test",
            shlex.join(
                [
                    str(
                        Path(
                            os.environ.get(
                                "RODE_TEST_SESSION_HELPER", BINARY.parent / "rode-sessiond"
                            )
                        ).resolve()
                    ),
                    "--vault-helper",
                ]
            ),
        ]
    request = dict(
        settings=dict(cipherdir=str(cipher), program="/usr/bin/true", unmount_program=""),
        password="",
        create=False,
        lock_only=True,
    )
    result = subprocess.run(
        command,
        input=json.dumps(request) + "\n",
        text=True,
        capture_output=True,
        env=environment,
        timeout=15,
        check=True,
    )
    reply = json.loads(result.stdout)
    assert reply["kind"] == "closed", reply
    if not reply["locked"]:
        assert reply["message"].startswith("Cannot verify other mount namespaces"), reply
    return reply


def run(remote=False):
    label = "ssh" if remote else "local"
    with fixture_directory(prefix="rode-vault-ui-") as base:
        project, cipher = base / "plain-project", base / "encrypted"
        project.mkdir()
        cipher.mkdir()
        mountpoint = base / "decrypted-mount"
        mountpoint.mkdir()
        shortcut = project / "encrypted-from-explorer"
        shortcut.mkdir()
        (cipher / "gocryptfs.conf").write_text("fixture")
        source = project / "main.txt"
        source.write_text("keep the existing project\n" + "\n" * 8)
        environment = fixture_environment(
            base,
            XDG_CONFIG_HOME=str(base / "config"),
            XDG_DATA_HOME=str(base / "data"),
            RODE_SESSION_DIR=str(base / "sessions"),
        )
        if not remote:
            environment["RODE_VAULT_DIR"] = str(base / "vault-runtime")
        args = [str(BINARY), "--theme", "carbon"]
        if remote:
            tools = base / "tools"
            tools.mkdir()
            wrapper = tools / "ssh"
            wrapper.write_text(
                "#!/usr/bin/python3\nimport os,sys\n"
                + f"binary={shutil.which('ssh')!r}\n"
                + "os.execv(binary,[binary]+['-T' if arg=='-tt' else arg for arg in sys.argv[1:]])\n"
            )
            wrapper.chmod(0o755)
            environment["PATH"] = str(tools) + os.pathsep + os.environ["PATH"]
            args += [
                "--ssh",
                "rode-test",
                "--ssh-config",
                os.environ["RODE_TEST_SSH_CONFIG"],
                "--remote-path",
                str(project),
            ]
        else:
            args.append(str(project))
        with (ARTIFACTS / f"{label}.log").open("w") as log:
            process = subprocess.Popen(args, env=environment, stdout=log, stderr=log)
            window = None
            try:
                window = wait_for_window(process, log.name)
                ui = project_ui(process, environment, project, log.name, window=window)
                command = ui.command
                if not any(
                    control["name"] == "pane-Explorer" for control in ui.layout()["buttons"]
                ):
                    ui.click("workspace-explorer")
                ui.control("pane-Explorer")
                ui.click("explorer-row:" + str(shortcut), mouse_button=3)
                ui.click("explorer-open-encrypted")
                ui.value("project-dialog-path-value", str(shortcut))
                ui.click("vault-cancel")
                ui.open_file("main.txt")
                ui.click("source-editor")
                key("End", ("Control_L",))
                text("\nunsaved-vault-marker")
                ui.source(source.read_text() + "\nunsaved-vault-marker")
                command("Project: Open encrypted project")
                ui.control("project-dialog-path", focused=True)
                ui.control("project-dialog-ready")
                # Encryption uses the same browser and sandbox form as ordinary projects.
                ui.click("project-dialog-up")
                ui.value("project-dialog-path-value", str(base))
                ui.control("project-dialog-ready")
                ui.resize(850, 560)
                screenshot(window, label + "-folder-browser.png")
                ui.edit("project-dialog-path", str(cipher))
                ui.click("project-dialog-browse")
                ui.control("project-dialog-ready")
                ui.resize(1380, 900)
                # Choose a decrypted destination through the same host browser,
                # then cancel a second browse without losing either path.
                ui.scroll_to_control("vault-mount-browse", over="project-dialog-encrypted")
                ui.click("vault-mount-browse")
                ui.control("vault-mount-ready")
                ui.value("project-dialog-path-value", str(cipher.parent))
                ui.edit("project-dialog-path", str(mountpoint))
                ui.click("project-dialog-browse")
                ui.control("vault-mount-ready")
                screenshot(window, label + "-mount-picker.png")
                ui.click("vault-mount-select")
                ui.control("project-dialog-ready")
                ui.value("project-dialog-path-value", str(cipher))
                ui.scroll_to_control("vault-mountpoint", over="project-dialog-encrypted")
                ui.value("vault-mountpoint-value", str(mountpoint))
                ui.click("vault-mount-browse")
                ui.control("vault-mount-ready")
                key("Escape")
                ui.control("project-dialog-ready")
                ui.scroll_to_control("vault-mountpoint", over="project-dialog-encrypted")
                ui.value("vault-mountpoint-value", str(mountpoint))
                ui.absent("vault-password")
                screenshot(window, label + "-form.png")
                ui.scroll_to_control("vault-advanced", over="project-dialog-encrypted")
                ui.click("vault-advanced")
                ui.scroll_to_control("vault-program", over="vault-advanced")
                ui.edit("vault-program", "/usr/bin/true")
                ui.click("project-dialog-open")
                ui.control("vault-password", focused=True)
                ui.absent("project-dialog-path")
                # Enter belongs to the focused Cancel button, not the default
                # unlock action. Reopen through the retained nonsecret recipe.
                ui.dismiss("vault-password-cancel", label="Cancel", also_absent=("vault-password",))
                command("Project: Open encrypted project")
                ui.control("project-dialog-ready")
                ui.click("project-dialog-open")
                ui.control("vault-password", focused=True)
                text("RODEUiSecret4821")
                ui.resize(850, 560)
                screenshot(window, label + "-password.png")
                key("Return")
                ui.control("vault-operation-complete")
                screenshot(window, label + "-refused-plaintext.png")
                ui.click("vault-password-back")
                ui.control("project-dialog-ready")
                ui.resize(1380, 900)
                # The protected empty folder must still work in the host picker
                # after a failed mount, without repairing permissions in the test.
                ui.scroll_to_control("vault-mount-browse", over="project-dialog-encrypted")
                ui.click("vault-mount-browse")
                ui.control("vault-mount-ready")
                ui.value("project-dialog-path-value", str(mountpoint))
                ui.click("vault-mount-select")
                ui.control("project-dialog-ready")
                assert "unsaved-vault-marker" not in source.read_text()
                assert "plain-project" in subprocess.check_output(
                    ["xwininfo", "-id", hex(window)], text=True
                )
                ui.resize(850, 560)
                screenshot(window, label + "-compact.png")
                key("Escape")
                ui.resize(1380, 900)
                ui.click("source-editor")
                ui.document(source)
                key("s", ("Control_L",))
                wait_for(
                    lambda: "unsaved-vault-marker" in source.read_text(),
                    "Unlock failure lost the dirty source buffer",
                )
                # An ordinary failed mount still requires verified cleanup.
                # Hardened hosts can deny /proc namespace inspection; only that
                # explicit refusal permits expecting the exit guard here.
                cleanup = cleanup_result(cipher, remote, environment)
                (ARTIFACTS / f"{label}-cleanup.json").write_text(json.dumps(cleanup, indent=2))
                if cleanup["locked"]:
                    close_window(window, process)
                else:
                    request_close(window)
                    try:
                        process.wait(timeout=2)
                    except subprocess.TimeoutExpired:
                        pass
                    else:
                        raise AssertionError("RODE exited without verified encrypted cleanup")
                    screenshot(window, label + "-cleanup-blocked.png")
                    print(label + ": namespace inspection refused; close correctly stayed blocked.")
                for path in (base / "data").rglob("*"):
                    if path.is_file():
                        assert b"RODEUiSecret4821" not in path.read_bytes(), path
                print(
                    label
                    + ": rejected an ordinary directory, reused the protected mount folder, preserved dirty buffers, saved no password, and compact dialog passed."
                )
            except Exception:
                if window is not None and process.poll() is None:
                    screenshot(window, label + "-failure.png")
                raise
            finally:
                if process.poll() is None:
                    process.terminate()
                    process.wait(timeout=5)
                runtime = (
                    Path(environment["RODE_VAULT_DIR"])
                    / hashlib.sha256(str(cipher).encode()).hexdigest()
                )
                point = runtime / "plain"
                if point.exists():
                    point.rmdir()
                    for name in ("operation.lock", "views.lock"):
                        (runtime / name).unlink(missing_ok=True)
                    runtime.rmdir()


if os.environ.get("RODE_VAULT_UI_REMOTE_ONLY") != "1":
    run()
if os.environ.get("RODE_TEST_SSH_CONFIG"):
    run(remote=True)
