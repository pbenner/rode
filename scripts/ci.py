#!/usr/bin/env python3
"""CI suite manifest, bounded execution, timings and build-artifact publication."""

import argparse
import json
import os
import platform
import shlex
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
from pathlib import Path

from fixture_support import (
    fixture_directory,
    fixture_environment,
    private_directory,
    temporary_root,
)
from test_capabilities import inventory, read_skip_records

ROOT = Path(__file__).resolve().parent.parent
PROGRESS_INTERVAL = 30
FAILURE_PREFIX = "CI FAILURE: "
FAST = ["workspace", "agents", "terminals", "ssh"]
EXTENDED = ["tools", "documents", "remote", "runtimes", "sandbox", "landlock"]
TEST_BINARIES = {
    "transfers",
    "files",
    "runtimes",
    "ssh_roundtrip",
    "ssh_kerberos",
    "native_host",
    "debugger",
    "notebooks",
    "project",
    "languages",
    "sandbox",
    "landlock",
    "private_tmp",
    "agents",
    "background_agents",
    "sessions",
}
# Record reproducible runner/fixture settings without copying arbitrary host
# variables, credentials, tokens or user project values into public artifacts.
CONTEXT_ENV = (
    "GITHUB_SHA",
    "RUNNER_OS",
    "RUNNER_ARCH",
    "DISPLAY",
    "RODE_XVFB_SCREEN",
    "LIBGL_ALWAYS_SOFTWARE",
    "__GLX_VENDOR_LIBRARY_NAME",
    "__EGL_VENDOR_LIBRARY_FILENAMES",
    "RODE_TEST_BINARY",
    "RODE_TEST_TMPDIR",
    "RODE_TEST_SESSION_HELPER",
    "RODE_SESSION_HELPER",
    "RODE_HOST_HELPER",
    "RODE_TEST_LLDB",
    "RODE_TEST_DEBUGPY",
    "RODE_TEST_JUPYTER",
    "RODE_TEST_RUFF",
    "RODE_TEST_PRETTIER",
    "RODE_TEST_MISE",
    "RODE_TEST_REQUIRE_SANDBOX",
    "RODE_TEST_REQUIRE_LANDLOCK",
    "RODE_TEST_SANDBOX_BACKEND",
    "RODE_PROJECT_UI_CASE",
    "RODE_WORKBENCH_UI_CASE",
    "RODE_WORKBENCH_UI_SCENARIO",
    "RODE_FILE_BROWSER_UI_CASE",
    "RODE_FILE_BROWSER_UI_SCENARIO",
    "RODE_GIT_IDENTITY_UI_REMOTE",
    "RODE_GIT_REPOSITORY_UI_CASE",
    "RODE_GIT_AUTH_UI_REMOTE",
    "RODE_EXECUTION_UI_REMOTE",
    "RODE_MONITOR_UI_REMOTE",
    "RODE_TEAMTYPE_UI_REMOTE",
    "RODE_SSH_RUN_TRANSPORT",
    "RODE_SSH_TEST_FILTER",
    "RODE_SSH_TEST_NO_PYTHON",
    "RODE_SSH_TEST_NO_BWRAP",
    "RODE_SSH_TEST_X11",
    "RODE_TEST_REQUIRE_X11",
    "RODE_TEST_REQUIRED_CAPABILITIES",
    "RODE_TEST_AWKWARD_PATHS",
    "RODE_TEST_SLOW_UI",
    "RODE_TEST_JOBS",
    "RUST_TEST_THREADS",
    "RODE_INSTALL_UI_PROVIDER",
    "RODE_PPTX_UI_CASE",
    "RODE_DOCX_UI_CASE",
    "RODE_HTML_UI_CASE",
    "RODE_HTML_BROWSER",
    "RODE_AGENT_VISUALIZATIONS_REMOTE",
    "RODE_AGENT_REOPEN_UI_REMOTE",
    "RODE_SPREADSHEETS_UI_CASE",
    "RODE_NOTEBOOK_FORMAT_CASE",
)


def ui(name, **env):
    """Describe one isolated native UI command, its environment overrides and 240-second deadline."""
    return ([sys.executable, f"scripts/test-{name}-ui.py"], env, 240)


def rust(name, **env):
    """Describe one prebuilt integration-test executable and its 300-second deadline."""
    return (
        [
            sys.executable,
            "scripts/rust_tests.py",
            "--runner",
            f"target/ci/tests/{name}",
            "--nocapture",
        ],
        env,
        300,
    )


def remote(group, transport=False):
    """Wrap a suite in the private SSH fixture, explicitly selecting whether transport tests run."""
    return (
        ["bash", "scripts/test-ssh.sh", sys.executable, "scripts/ci.py", "run", group],
        {
            "RODE_SSH_RUN_TRANSPORT": "1" if transport else "0",
            **({"RODE_TEST_REQUIRE_X11": "1"} if transport else {}),
        },
        900,
    )


# Each top-level suite runs in its own job/display. Remote subgroups share only
# their job's private sshd. Local and remote variants are deliberately separate.
SUITES = {
    "workspace": [
        ([sys.executable, "scripts/test-ui-display.py"], {}, 30),
        ([sys.executable, "scripts/test-ui-harness.py"], {}, 30),
        ([sys.executable, "scripts/test-ui-fixture.py"], {}, 30),
        ui("ssh-auth"),
        ([sys.executable, "scripts/test-readiness-ui.py"], {}, 90),
        ui("project", RODE_PROJECT_UI_CASE="failure"),
        ui("welcome-services"),
        ui("monitor-slurm"),
        ([sys.executable, "scripts/test-ui.py"], {}, 180),
        ui("workspace"),
        ui("navigation"),
        ui("navigation-areas"),
        ui("keyboard-controls"),
        ui("text-edit"),
        ui("teamtype"),
        ui("transparency"),
        ui("extension-panels"),
        ui("extension-charts"),
        ui("explorer"),
        ui("git-identity"),
        ui("git-repositories"),
        ui("git-gutter"),
        ui("git-auth"),
        ui("shortcut-styles"),
        ui("terminal-keys"),
        ui("multiprocess"),
    ],
    "agents": [
        ui("agent"),
        ui("agent-skills"),
        ui("agent-auth"),
        ui("agent-account"),
        ui("agent-markdown"),
        ui("agent-images"),
        ui("agent-visualizations"),
        ui("agent-questions"),
        ui("agent-file-only"),
        ui("agent-history"),
        ui("agent-reopen"),
        ui("agent-queue"),
        ui("agent-attachments"),
        ui("agent-persistence"),
        ui("desktop-lifetime"),
        ui("agent-undo"),
    ],
    "terminals": [
        ui("sessions"),
        ui("slurm"),
        ui("agent-install"),
        ui("agent-install", RODE_INSTALL_UI_PROVIDER="claude"),
    ],
    "ssh": [
        rust("native_host"),
        (
            [sys.executable, "scripts/test-kerberos.py"],
            {"RODE_KERBEROS_TEST_BINARY": "target/ci/tests/ssh_kerberos"},
            180,
        ),
        remote("remote-smoke", transport=True),
        (
            ["bash", "scripts/test-ssh.sh", sys.executable, "scripts/test-execution-modes-ui.py"],
            {
                "RODE_SSH_RUN_TRANSPORT": "0",
                "RODE_SSH_TEST_NO_BWRAP": "1",
                "RODE_EXECUTION_UI_REMOTE": "1",
            },
            300,
        ),
        (
            ["bash", "scripts/test-ssh.sh"],
            {
                "RODE_SSH_TEST_FILTER": "x11_forwarding",
                "RODE_SSH_TEST_X11": "no",
                "RODE_TEST_REQUIRE_X11": "1",
            },
            180,
        ),
        (
            ["bash", "scripts/test-ssh.sh"],
            {
                "RODE_SSH_TEST_FILTER": "native_generic_operations",
                "RODE_SSH_TEST_NO_PYTHON": "1",
                "RODE_SSH_TEST_NO_BWRAP": "1",
            },
            180,
        ),
    ],
    "remote-smoke": [
        ui("agent-skills", RODE_AGENT_SKILLS_UI_REMOTE="1"),
        ui("agent-reopen", RODE_AGENT_REOPEN_UI_REMOTE="1"),
        ui("monitor-slurm", RODE_MONITOR_UI_REMOTE="1"),
        ui("agent-visualizations", RODE_AGENT_VISUALIZATIONS_REMOTE="1"),
        ui("agent-images", RODE_AGENT_IMAGES_REMOTE="1"),
        ui("agent-undo", RODE_AGENT_UNDO_REMOTE="1"),
        ui("agent-undo", RODE_AGENT_UNDO_REMOTE="1", RODE_AGENT_UNDO_SSH_BACKEND="openssh"),
        ui("agent-auth", RODE_AGENT_AUTH_CASE="russh"),
        ui("agent-auth", RODE_AGENT_AUTH_CASE="openssh"),
        ui("shared-folders"),
        ui("transfers"),
        ui("execution-modes", RODE_EXECUTION_UI_REMOTE="1"),
        ui("git-identity", RODE_GIT_IDENTITY_UI_REMOTE="1"),
        ui("git-repositories", RODE_GIT_REPOSITORY_UI_CASE="russh"),
        ui("git-repositories", RODE_GIT_REPOSITORY_UI_CASE="openssh"),
        ui("git-gutter", RODE_GIT_GUTTER_UI_REMOTE="1"),
        ui("project", RODE_PROJECT_UI_CASE="ssh"),
        ui("explorer", RODE_EXPLORER_UI_REMOTE="1"),
        ui("git-auth", RODE_GIT_AUTH_UI_REMOTE="1"),
        ui("large-files", RODE_LARGE_FILES_UI_REMOTE="1"),
    ],
    "tools": [
        ui("execution-modes"),
        ui("mise"),
        ui("environment"),
        ui("layout"),
        ui("languages"),
        ui("syntax-themes"),
        ui("terminal-colors", RODE_TERMINAL_COLORS_UI_PROMPT_ONLY="1"),
        ui("project", RODE_PROJECT_UI_CASE="sandbox"),
        ui("project", RODE_PROJECT_UI_CASE="fallback"),
        (
            [
                sys.executable,
                "scripts/ui_display.py",
                "--screen",
                "3200x2200x24",
                "--",
                sys.executable,
                "scripts/test-scale-ui.py",
            ],
            {},
            240,
        ),
    ],
    "documents": [
        ui("binary"),
        ui("large-files"),
        *[
            ui("workbench", RODE_WORKBENCH_UI_CASE="local", RODE_WORKBENCH_UI_SCENARIO=scenario)
            for scenario in ("tools", "git", "settings")
        ],
        *[
            ui(
                "file-browser",
                RODE_FILE_BROWSER_UI_CASE="local",
                RODE_FILE_BROWSER_UI_SCENARIO=scenario,
            )
            for scenario in ("navigation", "previews")
        ],
        ui("images", RODE_IMAGES_UI_CASE="local"),
        # Keep ordinary timing and forced batching required in every document run.
        *[
            ui("markdown", RODE_MARKDOWN_UI_CASE="local", RODE_TEST_SLOW_UI=batched)
            for batched in ("0", "1")
        ],
        ui("pdf", RODE_PDF_UI_CASE="local"),
        ui("html", RODE_HTML_UI_CASE="local"),
        ui("pptx", RODE_PPTX_UI_CASE="local"),
        ui("docx", RODE_DOCX_UI_CASE="local"),
        ui("spreadsheets", RODE_SPREADSHEETS_UI_CASE="local"),
        ui("marp"),
        ui("latex"),
        ui("vaults"),
    ],
    "remote": [remote("remote-documents")],
    "remote-documents": [
        *[
            ui("workbench", RODE_WORKBENCH_UI_CASE="ssh", RODE_WORKBENCH_UI_SCENARIO=scenario)
            for scenario in ("tools", "git", "settings")
        ],
        *[
            ui(
                "file-browser",
                RODE_FILE_BROWSER_UI_CASE="ssh",
                RODE_FILE_BROWSER_UI_SCENARIO=scenario,
            )
            for scenario in ("navigation", "previews")
        ],
        ui("images", RODE_IMAGES_UI_CASE="ssh"),
        *[
            ui("markdown", RODE_MARKDOWN_UI_CASE="ssh", RODE_TEST_SLOW_UI=batched)
            for batched in ("0", "1")
        ],
        ui("pdf", RODE_PDF_UI_CASE="ssh"),
        ui("html", RODE_HTML_UI_CASE="ssh"),
        ui("pptx", RODE_PPTX_UI_CASE="ssh"),
        ui("docx", RODE_DOCX_UI_CASE="ssh"),
        ui("spreadsheets", RODE_SPREADSHEETS_UI_CASE="ssh"),
        ui("marp", RODE_MARP_UI_REMOTE_ONLY="1"),
        ui("latex", RODE_LATEX_UI_REMOTE_ONLY="1"),
        ui("vaults", RODE_VAULT_UI_REMOTE_ONLY="1"),
    ],
    "runtimes": [
        rust("runtimes"),
        ui("model-servers"),
        rust("debugger"),
        rust("notebooks"),
        rust("sessions"),
        rust("project"),
        rust("languages"),
        ui("debugger"),
        ui("notebooks"),
        ui("notebook-formats"),
        ui("notebook-formats", RODE_NOTEBOOK_FORMAT_CASE="quarto"),
        ui("slurm-notebooks"),
        remote("remote-runtimes", transport=True),
    ],
    "remote-runtimes": [
        ui("teamtype", RODE_TEAMTYPE_UI_REMOTE="1"),
        ui("debugger", RODE_DEBUGGER_UI_REMOTE_ONLY="1"),
        ui("notebooks", RODE_NOTEBOOK_UI_REMOTE_ONLY="1"),
        ui("notebook-formats", RODE_NOTEBOOK_FORMAT_REMOTE="1"),
        ui("notebook-formats", RODE_NOTEBOOK_FORMAT_REMOTE="1", RODE_NOTEBOOK_FORMAT_CASE="quarto"),
    ],
    "sandbox": [
        rust("private_tmp", RODE_TEST_REQUIRE_SANDBOX="1"),
        rust("transfers", RODE_TEST_REQUIRE_SANDBOX="1"),
        ui("git-gutter", RODE_TEST_SANDBOX_BACKEND="bwrap", RODE_TEST_REQUIRE_SANDBOX="1"),
        ui("execution-modes", RODE_TEST_SANDBOX_BACKEND="bwrap", RODE_TEST_REQUIRE_SANDBOX="1"),
        rust("native_host", RODE_TEST_REQUIRE_SANDBOX="1"),
        rust("files", RODE_TEST_REQUIRE_SANDBOX="1"),
        rust("sandbox", RODE_TEST_REQUIRE_SANDBOX="1"),
        rust("agents"),
        rust("background_agents"),
        rust("sessions"),
    ],
    # Namespace denial must not suppress independent Landlock enforcement coverage.
    "landlock": [
        rust("private_tmp", RODE_TEST_REQUIRE_LANDLOCK="1"),
        rust("transfers", RODE_TEST_REQUIRE_LANDLOCK="1"),
        rust("landlock"),
        rust("agents"),
        rust("background_agents"),
        rust("sessions"),
        ui("git-gutter", RODE_TEST_SANDBOX_BACKEND="landlock", RODE_TEST_REQUIRE_LANDLOCK="1"),
        ui("execution-modes", RODE_TEST_SANDBOX_BACKEND="landlock", RODE_TEST_REQUIRE_LANDLOCK="1"),
    ],
    # Small independent cases plus one complete workbench journey. Repeated
    # stress runs need not repeat every document format and external runtime.
    "reliability": [
        ([sys.executable, "scripts/test-readiness-ui.py"], {}, 90),
        ui("workbench", RODE_WORKBENCH_UI_CASE="local"),
        *[
            ui(
                "file-browser",
                RODE_FILE_BROWSER_UI_CASE="local",
                RODE_FILE_BROWSER_UI_SCENARIO=scenario,
            )
            for scenario in ("navigation", "previews")
        ],
    ],
}


def extended_suites(paths, full=False):
    """Shared execution changes require every extended suite; docs alone do not."""
    if full:
        return EXTENDED
    selected = set()
    for path in paths:
        if path.startswith(
            ("src/", "crates/", "tests/", ".github/", "xtask/", ".cargo/")
        ) or path in {
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "mise.toml",
            "mise.lock",
            "scripts/ci.py",
            "scripts/ci-deps.sh",
            "scripts/test-ci.py",
            "scripts/ui_harness.py",
            "scripts/test-ssh.sh",
        }:
            return EXTENDED
        if path.startswith("scripts/test-"):
            matched = False
            for group in EXTENDED:
                entries = SUITES[group]
                if group == "remote":
                    entries = SUITES["remote-documents"]
                elif group == "runtimes":
                    entries = entries + SUITES["remote-runtimes"]
                if any(path in command for command, _, _ in entries):
                    selected.add(group)
                    matched = True
            if not matched and not any(
                path in command for group in FAST for command, _, _ in SUITES[group]
            ):
                return EXTENDED
        elif path.startswith("scripts/"):
            return EXTENDED
    return [name for name in EXTENDED if name in selected]


def failure_output(logfile, limit=12000):
    """Put failed child targets and assertions ahead of buffered startup output.

    Nested runners replay these same headlines, so deduplicate them. Prefer
    panic/traceback excerpts to libtest's captured stdout, which can itself be
    large enough to hide the assertion. Every buffer and the final excerpt are
    bounded; the artifact retains the complete original output.
    """
    headlines, summaries, diagnostics, libtest, pending = (bytearray() for _ in range(5))
    seen_headlines, seen_summaries, seen_diagnostics = set(), set(), set()
    capture_libtest = False
    diagnostic = None
    truncated = set()
    prefix = FAILURE_PREFIX.encode()

    def append(target, line, kind, capacity=limit):
        remaining = max(0, capacity - len(target))
        target.extend(line[:remaining])
        if len(line) > remaining:
            truncated.add(kind)

    def finish_diagnostic():
        nonlocal diagnostic
        block = bytes(pending).rstrip(b"\n")
        # Traceback headings are identical across Python errors, and Rust can
        # panic twice at the same location with different assertion values.
        if block and block not in seen_diagnostics:
            if len(diagnostics) < limit:
                seen_diagnostics.add(block)
            append(diagnostics, (b"\n" if diagnostics else b"") + block + b"\n", "diagnostics")
        pending.clear()
        diagnostic = None

    with logfile.open("rb") as output:
        for line in output:
            if line.startswith(prefix):
                finish_diagnostic()
                if line not in seen_headlines:
                    append(headlines, line, "headlines", limit // 3)
                    if "headlines" not in truncated:
                        seen_headlines.add(line)
                continue
            if line.strip() == b"failures:":
                capture_libtest = True
            if capture_libtest:
                append(libtest, line, "libtest")
                if line.startswith(b"test result:"):
                    capture_libtest = False
            panic = line.startswith(b"thread ") and b" panicked at " in line
            traceback = line.startswith(b"Traceback (most recent call last):")
            if panic or traceback:
                finish_diagnostic()
                diagnostic = "traceback" if traceback else "panic"
            elif (
                line.startswith((b"test result:", b"---- ", b"::", b"rust-tests ["))
                or line.strip() == b"failures:"
                or (line.startswith(b"test ") and b" ... " in line)
            ):
                finish_diagnostic()
            if diagnostic:
                append(pending, line, "diagnostics")
                # The final Python exception starts in column zero. Rust panic
                # messages may have several unindented assertion/detail lines.
                if (
                    diagnostic == "traceback"
                    and not traceback
                    and line.strip()
                    and not line[:1].isspace()
                ):
                    # Exception chaining can put a long capture/decode stack
                    # ahead of the actual failed UI condition in CI's excerpt.
                    summary = b"Python failure: " + line[:1024].rstrip(b"\n") + b"\n"
                    if summary not in seen_summaries:
                        append(summaries, summary, "summaries", limit // 4)
                        if "summaries" not in truncated:
                            seen_summaries.add(summary)
                    finish_diagnostic()
    finish_diagnostic()
    kind = "diagnostics" if diagnostics else "libtest"
    result = headlines + (b"\n" if headlines and not headlines.endswith(b"\n") else b"")
    result += summaries
    if summaries and not summaries.endswith(b"\n"):
        result += b"\n"
    result += diagnostics or libtest
    clipped = len(result) > limit or bool(truncated & {"headlines", "summaries", kind})
    return bytes(result[:limit]) + (
        b"\n... further failure details are in the log artifact ...\n" if clipped else b""
    )


def results_root():
    """Select the explicit result directory or the repository's default target directory."""
    return Path(os.environ.get("RODE_CI_RESULTS_DIR", ROOT / "target/ci-results"))


def last_progress(logfile):
    """Surface bounded lifecycle markers while keeping arbitrary child output in its log."""
    try:
        with logfile.open("rb") as output:
            output.seek(0, os.SEEK_END)
            output.seek(max(0, output.tell() - 16384))
            lines = output.read(16384).splitlines()
    except OSError:
        return ""
    for line in reversed(lines):
        if line.startswith((b"rust-tests [", b"Active jobs:")):
            return line[:1024].decode(errors="replace")
    return ""


def process_snapshot(root_pid, proc=Path("/proc")):
    """Describe only the owned process tree, without argv, environment or file contents.

    Scan stat files first so children started by worker threads and nested process
    groups are included. Processes may exit during inspection; diagnostics must
    never prevent the command's original timeout or cleanup from being reported.
    """
    records = {}
    try:
        directories = list(proc.iterdir())
    except OSError:
        return []
    for directory in directories:
        if not directory.name.isdecimal():
            continue
        try:
            stat = (directory / "stat").read_text()
            begin, end = stat.index("("), stat.rindex(")")
            fields = stat[end + 2 :].split()
            records[int(directory.name)] = dict(
                pid=int(directory.name),
                name=stat[begin + 1 : end],
                state=fields[0],
                parent=int(fields[1]),
                group=int(fields[2]),
                session=int(fields[3]),
                cpu_ticks=int(fields[11]) + int(fields[12]),
                threads=int(fields[17]),
            )
        except (OSError, ValueError, IndexError):
            continue
    owned = {root_pid}
    pending = [root_pid]
    children = {}
    for pid, record in records.items():
        children.setdefault(record["parent"], []).append(pid)
    while pending and len(owned) < 256:
        for child in children.get(pending.pop(), []):
            if child not in owned and len(owned) < 256:
                owned.add(child)
                pending.append(child)
    result = []
    for pid in sorted(owned & records.keys()):
        record = records[pid]
        try:
            record["wait_channel"] = (proc / str(pid) / "wchan").read_text().strip()
        except OSError:
            record["wait_channel"] = "unavailable"
        result.append(record)
    return result


def measure(
    label,
    command,
    env=None,
    timeout=300,
    group="commands",
    *,
    umask=None,
    cancel=None,
    console_file=None,
    cwd=None,
):
    """Retain failure logs and timings, and stop a timed-out command's children."""

    def emit(*args, **kwargs):
        print(*args, file=console_file, **kwargs)

    def replay(data):
        # Child group markers would hide diagnostics in collapsed Actions
        # headings. Flatten both excerpts and ordinary replay, keeping raw logs.
        console = data.decode(errors="replace").replace("::group::", "").replace("::endgroup::", "")
        emit(console.rstrip("\n"), flush=True)

    directory = results_root() / group
    directory.mkdir(parents=True, exist_ok=True)
    environment = dict(os.environ if env is None else env)
    skip_directory = directory / (label + "-skips")
    # Never reuse skip reports from a previous invocation of this command.
    if skip_directory.exists():
        shutil.rmtree(skip_directory)
    skip_directory.mkdir()
    environment["RODE_TEST_SKIP_DIR"] = str(skip_directory.resolve())
    logfile = directory / f"{label}.log"
    snapshot_path = directory / f"{label}-processes.json"
    snapshot_path.unlink(missing_ok=True)
    invocation = shlex.join(command)
    title = invocation.replace("\r", r"\r").replace("\n", r"\n")
    emit(f"::group::{label}: {title}", flush=True)
    start = time.monotonic()
    code = 1
    state = "failed"
    with logfile.open("w") as output:
        try:
            process = subprocess.Popen(
                command,
                cwd=cwd or ROOT,
                env=environment,
                stdout=output,
                stderr=subprocess.STDOUT,
                start_new_session=True,
                **({"umask": umask} if umask is not None else {}),
            )
        except OSError as error:
            output.write(f"Could not start {command[0]}: {error}\n")
            code = 127
        else:

            def terminate(_signum, _frame):
                raise KeyboardInterrupt

            main_thread = threading.current_thread() is threading.main_thread()
            previous = signal.signal(signal.SIGTERM, terminate) if main_thread else None
            try:
                deadline = time.monotonic() + timeout
                next_progress = time.monotonic() + PROGRESS_INTERVAL
                while True:
                    # The scheduler owns signals on the main thread. Workers
                    # observe its cancellation without installing signal handlers.
                    if cancel is not None and cancel.is_set():
                        raise KeyboardInterrupt
                    now = time.monotonic()
                    remaining = deadline - now
                    if remaining <= 0:
                        raise subprocess.TimeoutExpired(command, timeout)
                    if now >= next_progress:
                        progress = last_progress(logfile)
                        emit(
                            f"{label}: still running after {now - start:.0f}s (pid {process.pid})"
                            + (f"; {progress}" if progress else ""),
                            flush=True,
                        )
                        next_progress = now + PROGRESS_INTERVAL
                    interval = min(
                        0.1 if cancel is not None else PROGRESS_INTERVAL,
                        remaining,
                        max(0.01, next_progress - now),
                    )
                    try:
                        code = process.wait(timeout=interval)
                        break
                    except subprocess.TimeoutExpired:
                        pass
                state = "passed" if code == 0 else "failed"
            except (subprocess.TimeoutExpired, KeyboardInterrupt) as error:
                state = "timeout" if isinstance(error, subprocess.TimeoutExpired) else "interrupted"
                # Inspect before signalling: a dead child cannot explain which
                # process was blocked, or whether Cargo discovery ever finished.
                snapshot = dict(root_pid=process.pid, processes=process_snapshot(process.pid))
                try:
                    snapshot_path.write_text(json.dumps(snapshot, indent=2) + "\n")
                except OSError as snapshot_error:
                    emit(f"{label}: could not save process snapshot: {snapshot_error}", flush=True)
                emit(
                    f"{label}: {state}; process snapshot before cleanup ({snapshot_path}): "
                    f"{json.dumps(snapshot)}",
                    flush=True,
                )
                try:
                    os.killpg(process.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    pass
                # Descendants may remain even if the immediate parent has exited.
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                process.wait()
                code = 124 if state == "timeout" else 130
            finally:
                if main_thread:
                    signal.signal(signal.SIGTERM, previous)
    elapsed = round(time.monotonic() - start, 2)
    skipped, metadata_errors = [], []
    for path, record, error in read_skip_records(skip_directory.glob("*.json")):
        if error:
            metadata_errors.append(dict(report=str(path), error=error))
            message = f"Invalid coverage metadata in {path}: {error}\n"
            with logfile.open("a") as output:
                output.write(message)
        else:
            skipped.append(record)
    if metadata_errors and not code:
        code, state = 1, "failed"
    if code:
        emit(
            f"{FAILURE_PREFIX}{label}; {state}; exit {code}; elapsed {elapsed}s; log: {logfile}",
            flush=True,
        )
        if failures := failure_output(logfile):
            replay(failures)
    with logfile.open("rb") as output:
        start_output = output.read(12000)
        rest = output.read(12001)
        if len(rest) > 12000:
            output.seek(-12000, os.SEEK_END)
            rest = b"\n... middle omitted; full output is in the log artifact ...\n" + output.read()
        replay(start_output + rest)
    if not code and skipped:
        state = "passed-with-skips"
        for omitted in skipped:
            emit(
                f"Skipped coverage: {omitted['test']} [{omitted['capability']}]: {omitted['reason']}"
            )
    emit(
        f"{label}: {state} in {elapsed}s; exit {code}; deadline {timeout}s (log: {logfile})",
        flush=True,
    )
    emit("::endgroup::", flush=True)
    record = dict(
        name=label,
        status=state,
        seconds=elapsed,
        command=command,
        invocation=invocation,
        cwd=str(cwd or ROOT),
        exit_code=code,
        timeout_seconds=timeout,
        python=dict(executable=sys.executable, version=platform.python_version()),
        platform=platform.platform(),
        environment={key: environment[key] for key in CONTEXT_ENV if key in environment},
        skipped=skipped,
        metadata_errors=metadata_errors,
        umask=umask,
    )
    (directory / f"{label}.json").write_text(json.dumps(record, indent=2) + "\n")
    with (directory / "timings.jsonl").open("a") as output:
        output.write(json.dumps(record) + "\n")
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a") as output:
            output.write(
                f"- `{group}/{label}`: **{state}**, {elapsed}s; exit {code}; deadline {timeout}s. "
                f"Log: `{logfile}`; context: `{directory}/{label}.json`.\n"
            )
            if code:
                output.write(
                    f"\nRun from the repository root with the same toolchain/fixture:\n\n```sh\n{invocation}\n```\n\n"
                )
    if code:
        raise SystemExit(code)
    return record


def suite_environment(name):
    """Validate the selected bundle tools, isolate host-specific settings and run each command with timing/deadline logs."""
    env = dict(os.environ)
    env.setdefault("RODE_TEST_BINARY", str(ROOT / "target/ci/rode"))
    env.setdefault("RODE_TEST_SSH_CLIENT", env["RODE_TEST_BINARY"])
    env.setdefault("RODE_SSH_TEST_BINARY", str(ROOT / "target/ci/tests/ssh_roundtrip"))
    env.setdefault("RODE_TEST_SESSION_HELPER", str(ROOT / "target/ci/rode-sessiond-static"))
    # Transferred Rust tests live in tests/, away from the bundled helper.
    # Service-backed agents/history use application discovery, while direct
    # transport fixtures use RODE_TEST_SESSION_HELPER. Both need the same build.
    env.setdefault("RODE_SESSION_HELPER", env["RODE_TEST_SESSION_HELPER"])
    env.setdefault("RODE_TEST_RUFF", str(ROOT / "target/ci/tools/ruff"))
    env.setdefault("RODE_SESSION_DIR", str(results_root() / name / "sessions"))
    env.setdefault("RODE_CI_SSH_LOG_DIR", str(results_root() / name))
    if name in FAST + EXTENDED + ["reliability"]:
        # Enforcement belongs to a lane, not to the shell that launched it.
        for key in (
            "RODE_TEST_REQUIRE_SANDBOX",
            "RODE_TEST_REQUIRE_LANDLOCK",
            "RODE_TEST_REQUIRED_CAPABILITIES",
        ):
            env.pop(key, None)
    if name in ("agents", "documents", "remote", "remote-documents"):
        env["RODE_TEST_REQUIRED_CAPABILITIES"] = "html-browser"
    if name in ("runtimes", "remote-runtimes"):
        env["RODE_TEST_REQUIRED_CAPABILITIES"] = "jupyter,debugpy,lldb"
    if name in ("ssh", "remote-smoke"):
        env["RODE_TEST_REQUIRED_CAPABILITIES"] = "fuse,html-browser"
    if name == "sandbox":
        env["RODE_TEST_REQUIRED_CAPABILITIES"] = "bwrap"
    if name == "landlock":
        env["RODE_TEST_REQUIRE_LANDLOCK"] = "1"
        env["RODE_TEST_REQUIRED_CAPABILITIES"] = "landlock"
    required = ["RODE_TEST_BINARY", "RODE_TEST_SESSION_HELPER"]
    if name in {
        "documents",
        "remote",
        "remote-documents",
        "runtimes",
        "remote-runtimes",
        "reliability",
    }:
        required.append("RODE_TEST_RUFF")
    if "RODE_SESSION_HELPER" in env:
        required.append("RODE_SESSION_HELPER")
    if any("scripts/test-ssh.sh" in command for command, _, _ in SUITES[name]):
        if any(overrides.get("RODE_SSH_RUN_TRANSPORT") == "1" for _, overrides, _ in SUITES[name]):
            required.append("RODE_SSH_TEST_BINARY")
    for variable in required:
        if not os.access(env[variable], os.X_OK):
            raise SystemExit(
                f"Missing executable {variable}={env[variable]}; build the CI bundle first"
            )
    if name == "workspace":
        stocks = Path(env["RODE_TEST_BINARY"]).with_name("rode-stocks")
        if not os.access(stocks, os.X_OK):
            raise SystemExit(
                f"Missing executable Stocks provider {stocks}; build the CI bundle first"
            )
    if name in {"workspace", "remote-runtimes"}:
        teamtype = Path(env["RODE_TEST_BINARY"]).with_name("rode-teamtype")
        if not os.access(teamtype, os.X_OK):
            raise SystemExit(
                f"Missing executable Teamtype provider {teamtype}; build the CI bundle first"
            )
    if name in {"runtimes", "remote-runtimes"}:
        quarto = Path(env["RODE_TEST_BINARY"]).with_name("rode-quarto")
        if not os.access(quarto, os.X_OK):
            raise SystemExit(
                f"Missing executable Quarto provider {quarto}; build the CI bundle first"
            )
    # Do not accidentally add remote cases to a local-only shard.
    if name in FAST + EXTENDED + ["reliability"]:
        env.pop("RODE_TEST_SSH_CONFIG", None)
    return env


def suite_cases(name):
    """Keep case identities shared by execution and repeat reporting."""
    for index, (command, overrides, timeout) in enumerate(SUITES[name], 1):
        entry = command[1] if command[0] in (sys.executable, "bash") else command[0]
        if command[1:2] == ["scripts/ui_display.py"]:
            entry = command[command.index("--") + 2]
        if command[1:3] == ["scripts/rust_tests.py", "--runner"]:
            entry = command[3]
        yield f"{index:02d}-{Path(entry).stem}", command, overrides, timeout


def run_suite(name):
    """Isolate case homes, retain blocked preflights and run independent cases after failures."""
    directory = results_root() / name
    directory.mkdir(parents=True, exist_ok=True)
    cases = list(suite_cases(name))
    report = dict(
        suite=name,
        status="running",
        planned=[label for label, *_ in cases],
        completed=[],
        failed=[],
    )

    def write_report():
        (directory / "suite.json").write_text(json.dumps(report, indent=2) + "\n")

    def blocked(reason):
        report.update(status="blocked", reason=str(reason))
        write_report()
        raise SystemExit(reason)

    write_report()
    try:
        env = suite_environment(name)
    except SystemExit as error:
        blocked(error.code)
    if name in FAST + EXTENDED + ["reliability"]:
        capabilities = inventory(env)
        (directory / "capabilities.json").write_text(json.dumps(capabilities, indent=2) + "\n")
        required = env.get("RODE_TEST_REQUIRED_CAPABILITIES", "").split(",")
        missing = [
            key for key in required if key in capabilities and not capabilities[key]["available"]
        ]
        if missing:
            blocked("Missing required suite capabilities: " + ", ".join(missing))
    for label, command, overrides, timeout in cases:
        try:
            # Legacy fixtures which override only part of HOME/XDG still cannot
            # touch the developer's preferences or reuse another case's service.
            with fixture_directory(prefix="ct-", awkward=False) as home:
                environment = fixture_environment(home, environment=env | overrides)
                for key, fallback in (
                    ("CARGO_HOME", Path.home() / ".cargo"),
                    ("RUSTUP_HOME", Path.home() / ".rustup"),
                ):
                    environment.setdefault(key, str(fallback))
                environment["TMPDIR"] = str(private_directory(home / "t"))
                # Nested SSH groups use the same short parent for their own
                # private fixtures, rather than nesting Unix socket paths.
                environment.setdefault("RODE_TEST_TMPDIR", str(temporary_root()))
                measure(label, command, environment, timeout, name)
        except SystemExit as error:
            # Deadlines fail one case after cleanup; interruptions stop launches.
            if error.code in (130, 143):
                report["completed"].append(label)
                report.update(status="interrupted", reason="Interrupted during " + label)
                write_report()
                raise
            report["failed"].append(label)
        report["completed"].append(label)
        write_report()
    report["status"] = "failed" if report["failed"] else "passed"
    write_report()
    if report["failed"]:
        raise SystemExit(f"{name}: failed cases: {', '.join(report['failed'])}")


def publish_executable(source, destination):
    """Atomically publish a safe executable without following a stale destination symlink."""
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=destination.parent, delete=False) as temporary:
        pending = Path(temporary.name)
    try:
        shutil.copyfile(source, pending)
        pending.chmod(0o755)
        pending.replace(destination)
    finally:
        pending.unlink(missing_ok=True)


def publish_tests(logfile, destination=None):
    """Stage only executables reported by this build; replace stale symlinks atomically."""
    destination = destination or ROOT / "target/ci/tests"
    found = set()
    for line in logfile.read_text().splitlines():
        try:
            record = json.loads(line)
        except ValueError:
            continue  # Cargo diagnostics share the bounded command log.
        target = record.get("target", {})
        name = target.get("name")
        if target.get("kind") != ["test"] or name not in TEST_BINARIES:
            continue
        if not (executable := record.get("executable")):
            continue
        publish_executable(executable, destination / name)
        found.add(name)
    if found != TEST_BINARIES:
        raise ValueError(f"Build did not produce required tests: {sorted(TEST_BINARIES - found)}")


def bundle():
    """Use Cargo's executable paths, rather than guessing hashes from a stale cache."""
    publish_tests(ROOT / "target/ci-test-binaries.json")
    publish_executable(
        ROOT / "target/release/rode-sessiond-static", ROOT / "target/ci/rode-sessiond-static"
    )
    tools = ROOT / "target/ci/tools"
    tools.mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / "target/test-tools/bin/ruff", tools / "ruff")
    with tarfile.open(ROOT / "target/ci-bundle.tar.gz", "w:gz", compresslevel=1) as archive:
        for name in [
            "rode",
            "rode-sessiond",
            "rode-sessiond-static",
            "rode-stocks",
            "rode-quarto",
            "rode-teamtype",
            "tests",
            "tools",
        ]:
            archive.add(ROOT / "target/ci" / name, arcname=f"target/ci/{name}")


def required_checks(results):
    """Fail closed on required jobs, including extended suites selected by the plan.

    An intentionally unselected extended matrix may be skipped. Cancellation,
    missing jobs and missing/invalid plan output must never produce a green gate.
    """
    required = ["plan", "lint", "build", "fast-ui"]
    selected = results.get("plan", {}).get("outputs", {}).get("run-extended")
    if selected not in ("true", "false"):
        raise ValueError("CI plan did not declare whether extended checks are required")
    if selected == "true":
        required.append("extended")
    elif results.get("extended", {}).get("result") not in ("success", "skipped"):
        raise ValueError("Unselected extended checks have an unexpected or missing result")
    failed = [name for name in required if results.get(name, {}).get("result") != "success"]
    if failed:
        raise ValueError("Required checks failed or were skipped: " + ", ".join(failed))


def main():
    """Dispatch suite inspection, PR selection, bundle publication or one bounded command from the CLI."""
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    run = commands.add_parser("run")
    run.add_argument("suite", choices=SUITES)
    matrix = commands.add_parser("matrix")
    matrix.add_argument("--base")
    matrix.add_argument("--full", action="store_true")
    commands.add_parser("bundle")
    commands.add_parser("list")
    commands.add_parser("required")
    timed = commands.add_parser("time")
    timed.add_argument("label")
    timed.add_argument("--timeout", type=int, default=600)
    timed.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.action == "run":
        run_suite(args.suite)
    elif args.action == "bundle":
        bundle()
    elif args.action == "matrix":
        if not args.base and not args.full:
            parser.error("matrix needs --base or --full")
        paths = (
            []
            if args.full
            else subprocess.check_output(
                ["git", "diff", "--name-only", f"{args.base}...HEAD"],
                cwd=ROOT,
                text=True,
            ).splitlines()
        )
        print(json.dumps(extended_suites(paths, args.full)))
    elif args.action == "list":
        print(json.dumps({name: SUITES[name] for name in FAST + EXTENDED}, indent=2))
    elif args.action == "required":
        required_checks(json.loads(os.environ["RESULTS"]))
    else:
        command = args.command
        if command and command[0] == "--":
            command = command[1:]
        if not command:
            parser.error("time needs a command")
        measure(args.label, command, timeout=args.timeout)


if __name__ == "__main__":
    main()
