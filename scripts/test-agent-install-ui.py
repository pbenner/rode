#!/usr/bin/env python3
"""Exercise explicit rootless runtime setup through native controls, without external requests.

A loopback HTTPS proxy holds/rejects CONNECT before TLS, so the normal test cannot
reach GitHub. RODE_TEST_CODEX_BUNDLE / RODE_TEST_CLAUDE_BUNDLE optionally supply the actual pinned runtime
to exercise verified reuse and successful publication too; no agent/model is started.
Controls are located through opt-in layout snapshots, then clicked with native X11 input.
"""

import ctypes
import fcntl
import http.server
import json
import os
import platform
import shutil
import subprocess
import threading
import time
from pathlib import Path

PROVIDER = os.environ.get("RODE_INSTALL_UI_PROVIDER", "codex")
assert PROVIDER in {"codex", "claude"}
NAME = "Codex" if PROVIDER == "codex" else "Claude Code"
PROGRAM = "codex" if PROVIDER == "codex" else "claude-agent-acp"
BUNDLE_ENV = f"RODE_TEST_{PROVIDER.upper()}_BUNDLE"

os.environ["RODE_UI_ARTIFACTS"] = str(
    Path(__file__).resolve().parent.parent / f"target/{PROVIDER}-install-ui"
)
from ui_harness import (
    ARTIFACTS,
    BINARY,
    ROOT,
    click_button,
    close_window,
    display,
    fixture_directory,
    fixture_environment,
    focus_window,
    key,
    screenshot,
    wait_for_button,
    wait_for_project,
    wait_for_ui_state,
    wait_for_window,
    x11,
)

x11.XResizeWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_uint, ctypes.c_uint]


def wait_for(check, message):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(0.05)
    raise AssertionError(message)


class Proxy(http.server.BaseHTTPRequestHandler):
    requests = 0
    release = threading.Event()

    def do_CONNECT(self):
        Proxy.requests += 1
        Proxy.release.wait()
        try:
            self.send_error(503, "Controlled test proxy: no external connection")
        except (BrokenPipeError, ConnectionResetError):
            pass  # A cancelled request may close before the controlled rejection.

    def log_message(self, *_args):
        pass


def idle(base):
    """Observe completion via the shared lock, without changing installer state."""
    try:
        with (base / ".install.lock").open("rb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return True
    except (FileNotFoundError, BlockingIOError):
        return False


with fixture_directory(prefix=f"rode-{PROVIDER}-install-ui-") as directory:
    version = json.loads((ROOT / f"packaging/{PROVIDER}.json").read_text())["version"]
    root = Path(directory)
    # A developer checkout may have a prepared runtime beside target/debug.
    # Exercise a fresh installation without discovering that unrelated bundle.
    binary = root / "bin/rode"
    binary.parent.mkdir()
    try:
        os.link(BINARY, binary)
    except OSError:
        shutil.copy2(BINARY, binary)
    project = root / "project"
    project.mkdir()
    auth = root / "codex-config"
    auth.mkdir()
    marker = auth / "config.toml"
    marker.write_text("# User configuration must stay unchanged\n")
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Proxy)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    proxy = f"http://127.0.0.1:{server.server_port}"
    environment = fixture_environment(
        root,
        XDG_CONFIG_HOME=str(root / "config"),
        XDG_DATA_HOME=str(root / "data"),
        CODEX_HOME=str(auth),
        CLAUDE_CONFIG_DIR=str(auth),
        HTTPS_PROXY=proxy,
        https_proxy=proxy,
        ALL_PROXY=proxy,
        all_proxy=proxy,
        NO_PROXY="",
        no_proxy="",
        RODE_UI_TEST_STATE=str(ARTIFACTS / "widgets.json"),
    )
    environment.pop("RODE_CODEX_BUNDLE", None)
    environment.pop("RODE_CLAUDE_BUNDLE", None)
    # Test first-time setup even when the developer has a separately installed
    # CLI. The child uses the private XDG and Codex directories above; neither
    # PATH nor the ~/.local/bin fallback should discover the developer's CLI.
    environment["PATH"] = os.pathsep.join(
        path for path in os.get_exec_path(environment) if not (Path(path) / PROGRAM).is_file()
    )
    # The private HOME has no ~/.local/bin fallback; removing HOME would make
    # platform directory discovery consult the invoking account again.
    base = root / f"data/rode/{PROVIDER}"
    # Only the application's preference directory is repairable; the user's
    # data-directory ancestor must already be protected under any caller umask.
    (root / "data").mkdir(mode=0o700, exist_ok=True)
    base.parent.mkdir(parents=True)
    base.parent.chmod(0o775)  # An older preferences directory with a shared umask.
    preferences_marker = base.parent / "unrelated-settings"
    preferences_marker.write_text("preserve existing settings")
    window = None
    log_path = ARTIFACTS / "install.log"
    state_path = Path(environment["RODE_UI_TEST_STATE"])
    state_path.unlink(missing_ok=True)
    with log_path.open("w") as log:
        process = subprocess.Popen(
            [str(binary), str(project)], env=environment, stdout=log, stderr=log
        )
        try:
            window = wait_for_window(process, log_path)
            wait_for_project(window, process, log_path, project)
            focus_window(window)
            key("a", ("Control_L", "Shift_L"))
            if PROVIDER == "claude":
                click_button(window, process, log_path, state_path, "agent-provider-menu")
                click_button(window, process, log_path, state_path, "agent-provider-Claude")
            wait_for_button(window, process, log_path, state_path, f"Install {NAME}")
            state = json.loads(state_path.read_text())
            controls = {item["name"]: item for item in state["buttons"]}
            assert (
                "agent-codex-executable" not in controls
                and "agent-claude-executable" not in controls
            ), "Setup required opening settings"
            bounds = controls["agent-runtime-viewport"]["rect"]
            button = controls[f"Install {NAME}"]["rect"]
            assert abs((button[0] + button[2]) / 2 - (bounds[0] + bounds[2]) / 2) < 3, (
                button,
                bounds,
            )
            middle = (button[1] + button[3]) / 2
            assert (
                bounds[1] + (bounds[3] - bounds[1]) * 0.2
                < middle
                < bounds[1] + (bounds[3] - bounds[1]) * 0.8
            ), (button, bounds)
            screenshot(window, "before-install.png")
            assert Proxy.requests == 0 and not base.exists(), "Opening chat initiated setup"
            click_button(window, process, log_path, state_path, f"Install {NAME}")
            wait_for(
                lambda: Proxy.requests == 1, f"Install {NAME} did not start the explicit request"
            )
            screenshot(window, "downloading.png")
            click_button(window, process, log_path, state_path, f"Cancel {NAME} installation")
            Proxy.release.set()
            wait_for(lambda: idle(base), "Cancelled installation did not release its lock")
            assert not (base / "manifest.json").exists(), "Cancelled install selected a runtime"
            screenshot(window, "cancelled.png")
            click_button(window, process, log_path, state_path, f"Install {NAME}")
            wait_for(lambda: Proxy.requests == 2, "Failed/cancelled setup could not be retried")
            wait_for(lambda: idle(base), "Rejected download did not finish")
            screenshot(window, "download-error.png")

            if source := os.environ.get(BUNDLE_ENV):
                source = Path(source)
                manifest = json.loads((source / "manifest.json").read_text())
                destination = base / manifest["version"] / platform.machine()
                destination.mkdir(mode=0o700, parents=True, exist_ok=True)
                destination.chmod(0o700)
                executables = {PROGRAM} | set(
                    manifest["targets"][platform.machine()].get("helpers", {})
                )
                for name in (
                    list(executables) + ["manifest.json"] + [n["file"] for n in manifest["notices"]]
                ):
                    try:
                        os.link(source / name, destination / name)
                    except OSError:
                        shutil.copy2(source / name, destination / name)
                click_button(window, process, log_path, state_path, f"Install {NAME}")
                wait_for(
                    lambda: (base / "manifest.json").exists(),
                    "Install action did not publish the verified cached runtime",
                )
                wait_for(lambda: idle(base), "Cached setup did not finish")
                assert (base / "manifest.json").read_bytes() == (
                    source / "manifest.json"
                ).read_bytes()
                assert Proxy.requests == 2, "Cached runtime triggered a download"
                wait_for_ui_state(
                    process,
                    log_path,
                    state_path,
                    lambda state: all(
                        item["name"] != f"Install {NAME}" for item in state["buttons"]
                    ),
                    "Successful installation did not remove the missing-agent setup panel",
                )
                screenshot(window, "installed.png")

            assert marker.read_text() == "# User configuration must stay unchanged\n"
            assert preferences_marker.read_text() == "preserve existing settings"
            assert base.parent.stat().st_mode & 0o022 == 0
            assert sorted(p.name for p in auth.iterdir()) == ["config.toml"]
            assert list(project.iterdir()) == [], "Setup touched project files or started an agent"
            x11.XResizeWindow(display, window, 850, 560)
            x11.XFlush(display)
            screenshot(window, "minimum-install.png")
            if not os.environ.get(BUNDLE_ENV):
                x11.XResizeWindow(display, window, 1380, 900)
                x11.XFlush(display)
                Proxy.release.clear()
                click_button(window, process, log_path, state_path, f"Install {NAME}")
                wait_for(lambda: Proxy.requests == 3, "Close-during-install fixture did not start")
            close_window(window, process)
            window = None
            if not os.environ.get(BUNDLE_ENV):
                assert sorted(p.name for p in base.iterdir()) == [".install.lock", version]
                assert list((base / version).iterdir()) == []
            print(
                f"Native {NAME} setup: explicit start, cancellation, retry, private paths and untouched credentials passed."
            )
        except BaseException:
            if window:
                screenshot(window, "failure.png")
            raise
        finally:
            Proxy.release.set()
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=8)
            server.shutdown()
