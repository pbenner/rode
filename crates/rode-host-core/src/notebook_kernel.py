"""One owned Jupyter kernel; JSON lines over the existing workspace process channel.

Standalone bridge launched on demand inside the project-host sandbox through process.rs.
Requires an explicitly installed jupyter_client and kernelspec; these are not file-helper
dependencies. A reader thread handles interrupts/shutdown while a bounded queue serializes
execution. stdin loss ends the owned kernel, and output carries execution ids for
source-version checks.
"""

import json
import os
import queue
import shlex
import signal
import socket
import sys
import tempfile
import threading
import time
from contextlib import contextmanager

LIMIT = 256 * 1024
commands = queue.Queue(maxsize=4)
closed = threading.Event()
interrupt = threading.Event()
write_lock = threading.Lock()


def emit(kind, **data):
    """Write a bounded execution-tagged JSON notification under the shared output lock."""
    line = compact(dict(kind=kind, **data))
    if len(line.encode("utf-8")) > 2 * 1024 * 1024:
        raise ValueError("Notebook response exceeds 2 MiB.")
    with write_lock:
        sys.stdout.write(line + "\n")
        sys.stdout.flush()


def compact(value):
    """Match the Rust retained-output policy's compact UTF-8 JSON accounting."""
    return json.dumps(value, ensure_ascii=False, default=str, separators=(",", ":"))


class OutputBudget:
    """Account for retained output, allowing clear/display updates to reclaim their space."""

    def __init__(self, limits):
        self.limits = limits
        self.entries = []
        self.reason = ""
        self.used = 0
        self.displays = {}

    def clear(self):
        self.entries.clear()
        self.used = 0
        self.displays.clear()

    def accept(self, output, display_id, update, clear=False):
        self.reason = ""
        size = len(compact(output).encode("utf-8")) + self.limits["overhead"]
        size += len(display_id.encode("utf-8")) if display_id else 0
        stream = (
            output.get("name")
            if output.get("output_type") == "stream"
            and isinstance(output.get("name"), str)
            and isinstance(output.get("text"), str)
            else None
        )
        entry = (size, display_id, stream)
        used = 0 if clear else self.used
        targets = [] if clear else self.displays.get(display_id, [])
        merge = (
            not update
            and not clear
            and stream is not None
            and self.entries
            and self.entries[-1][2] == stream
        )
        if update:
            candidate = (
                used + size * len(targets) - sum(self.entries[index][0] for index in targets)
            )
        elif merge:
            previous = self.entries[-1]
            extra = len(compact(output["text"]).encode("utf-8")) - 2
            entry = (previous[0] + extra, display_id, stream)
            candidate = used + extra
        else:
            candidate = used + size
        if size > self.limits["bytes"] or candidate > self.limits["bytes"]:
            self.reason = f"{self.limits['bytes'] / (1024 * 1024):g} MiB output RAM allowance"
            return False
        if clear:
            self.clear()
        if update:
            for index in targets:
                self.entries[index] = entry
        elif merge:
            self.entries[-1] = entry
        else:
            if display_id:
                self.displays.setdefault(display_id, []).append(len(self.entries))
            self.entries.append(entry)
        self.used = candidate
        return True


def emit_output(limits, **data):
    """Send rich output in bounded JSON fragments, preserving the original image bytes."""
    line = compact(dict(kind="output", **data))
    chunk = limits["chunk_chars"]
    if len(line) <= chunk:
        emit("output", **data)
    else:
        for offset in range(0, len(line), chunk):
            emit(
                "output_chunk",
                id=data["id"],
                data=line[offset : offset + chunk],
                last=offset + chunk >= len(line),
            )


def read_commands():
    """Parse bounded stdin commands and keep interruption independent of the execution queue."""
    pending = bytearray()
    try:
        while not closed.is_set():
            data = os.read(sys.stdin.fileno(), 65536)
            if not data:
                break
            pending.extend(data)
            while b"\n" in pending:
                line, _, rest = pending.partition(b"\n")
                pending = bytearray(rest)
                if len(line) > LIMIT:
                    raise ValueError("Notebook command exceeds 256 KiB.")
                message = json.loads(line)
                if message.get("cmd") == "interrupt":
                    interrupt.set()
                elif message.get("cmd") == "shutdown":
                    closed.set()
                else:
                    commands.put_nowait(message)
            if len(pending) > LIMIT:
                raise ValueError("Notebook command exceeds 256 KiB.")
    except (OSError, ValueError, queue.Full):
        pass
    finally:
        closed.set()


def terminate(*_args):
    """End the bridge through normal finally-based kernel cleanup."""
    raise SystemExit(0)


def execute(manager, client, message, limits):
    """Run one bounded code snapshot and translate only matching Jupyter messages into safe outputs."""
    budget = message.get("output_budget", limits["bytes"])
    if type(budget) is not int or not 0 < budget <= limits["max_bytes"]:
        raise ValueError("Invalid notebook output RAM budget")
    limits = dict(limits, bytes=budget)
    code = message.get("code", "")
    request_id = message["id"]
    if not isinstance(code, str) or len(code.encode("utf-8")) > 128 * 1024:
        raise ValueError("Code cells are limited to 128 KiB per execution.")
    interrupt.clear()
    msg_id = client.execute(code, store_history=True, allow_stdin=False, stop_on_error=True)
    budget = OutputBudget(limits)
    count, status, warned = None, "ok", False
    clear_next = False
    while not closed.is_set():
        if interrupt.is_set():
            manager.interrupt_kernel()
            interrupt.clear()
        try:
            event = client.get_iopub_msg(timeout=0.1)
        except queue.Empty:
            if not manager.is_alive():
                raise ValueError("Notebook kernel exited.")
            continue
        if event.get("parent_header", {}).get("msg_id") != msg_id:
            continue
        kind, content = event["msg_type"], event["content"]
        if kind == "status" and content.get("execution_state") == "idle":
            break
        if kind == "execute_input":
            count = content.get("execution_count")
            emit("count", id=request_id, count=count)
        elif kind == "clear_output":
            if content.get("wait"):
                clear_next = True
            else:
                emit("clear", id=request_id)
                budget.clear()
                clear_next = False
        elif kind in ("stream", "execute_result", "display_data", "update_display_data", "error"):
            if kind == "stream":
                output = dict(
                    output_type="stream",
                    name=content.get("name", "stdout"),
                    text=content.get("text", ""),
                )
            elif kind == "error":
                status = "error"
                output = {
                    key: content.get(key, [] if key == "traceback" else "")
                    for key in ("ename", "evalue", "traceback")
                }
                output["output_type"] = "error"
            else:
                output = dict(
                    output_type="execute_result" if kind == "execute_result" else "display_data",
                    data=content.get("data", {}),
                    metadata=content.get("metadata", {}),
                )
                if kind == "execute_result":
                    output["execution_count"] = content.get("execution_count")
            display_id = (
                content.get("transient", {}).get("display_id")
                if kind in ("display_data", "update_display_data", "execute_result")
                else None
            )
            invalid_display = display_id is not None and (
                not isinstance(display_id, str) or len(display_id.encode("utf-8")) > 1024
            )
            if invalid_display or not budget.accept(
                output, display_id, kind == "update_display_data", clear_next
            ):
                if not warned:
                    reason = "invalid display identifier" if invalid_display else budget.reason
                    emit(
                        "warning",
                        id=request_id,
                        message=(
                            f"Some notebook display output was omitted ({reason}). "
                            "Computation continues; earlier output and kernel variables are preserved. "
                            "Files written by the cell are unaffected."
                        ),
                    )
                    warned = True
                continue
            if clear_next:
                emit("clear", id=request_id)
                clear_next = False
            emit_output(
                limits,
                id=request_id,
                output=output,
                update=kind == "update_display_data",
                display_id=display_id,
            )
    if closed.is_set():
        return
    # Consume this request's shell reply so errors/aborts stop Run All reliably.
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline and not closed.is_set():
        try:
            reply = client.get_shell_msg(timeout=0.1)
        except queue.Empty:
            continue
        if reply.get("parent_header", {}).get("msg_id") == msg_id:
            status = reply["content"].get("status", status)
            count = reply["content"].get("execution_count", count)
            break
    emit("done", id=request_id, status=status, count=count)


@contextmanager
def ipc_directory(runtime):
    """Address private Unix sockets through a pinned directory without sun_path overflow.

    Both the adapter and its kernel see this adapter PID in their shared mount/PID
    namespace. The descriptor stays open until kernel/channel cleanup completes;
    the sockets themselves remain in the owner-only runtime directory.
    """
    if not sys.platform.startswith("linux"):
        yield runtime
        return
    descriptor = os.open(runtime, os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC | os.O_NOFOLLOW)
    try:
        yield f"/proc/{os.getpid()}/fd/{descriptor}"
    finally:
        os.close(descriptor)


def run():
    """Start one explicitly installed kernelspec with private IPC runtime data and scoped shutdown."""
    threading.Thread(target=read_commands, daemon=True).start()
    spec = commands.get(timeout=10)
    if spec.get("cmd") != "start":
        raise ValueError("Expected notebook kernel configuration.")
    limits = spec["output_limits"]
    try:
        import zmq
        from jupyter_client import KernelManager
    except ImportError as error:
        raise ValueError(
            f"Notebook dependencies are missing from {sys.executable}: {error}. "
            "Install them on the project host with: "
            f"uv pip install --python {shlex.quote(sys.executable)} jupyter_client ipykernel"
        ) from error
    manager, client = None, None
    # IPC sockets stay on the project host and work without shared networking.
    with (
        tempfile.TemporaryDirectory(prefix="rode-notebook-") as runtime,
        ipc_directory(runtime) as sockets,
    ):
        try:
            context = zmq.Context()
            context.setsockopt(zmq.MAXMSGSIZE, limits["message"])
            manager = KernelManager(
                kernel_name=spec.get("kernel", "python3"),
                transport="ipc",
                ip=os.path.join(sockets, "channel"),
                connection_file=os.path.join(runtime, "kernel.json"),
                context=context,
            )
            provisioner = manager.kernel_spec.metadata.get("kernel_provisioner", {}).get(
                "provisioner_name", "local-provisioner"
            )
            if provisioner != "local-provisioner":
                raise ValueError(
                    "Only local kernel provisioners on the project host are supported."
                )
            if (
                spec.get("kernel", "python3") == "python3"
                and manager.kernel_spec.language == "python"
            ):
                # The default Python kernel follows the selected environment,
                # even if a user-installed python3 spec points at another Python.
                manager.kernel_spec.argv = [
                    sys.executable,
                    "-m",
                    "ipykernel_launcher",
                    "-f",
                    "{connection_file}",
                ]
            env = dict(
                os.environ,
                JUPYTER_RUNTIME_DIR=runtime,
                IPYTHONDIR=os.path.join(runtime, "ipython"),
                MPLCONFIGDIR=os.path.join(runtime, "matplotlib"),
            )
            if manager.kernel_spec.language == "python":
                env.setdefault("MPLBACKEND", "module://matplotlib_inline.backend_inline")
            manager.start_kernel(cwd=os.getcwd(), env=env, stdout=sys.stderr, stderr=sys.stderr)
            client = manager.blocking_client()
            client.start_channels()
            client.wait_for_ready(timeout=20)
            info_id = client.kernel_info()
            info = {}
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                try:
                    reply = client.get_shell_msg(timeout=0.1)
                except queue.Empty:
                    continue
                if reply.get("parent_header", {}).get("msg_id") == info_id:
                    info = reply.get("content", {}).get("language_info", {})
                    break
            emit(
                "ready",
                kernel=spec.get("kernel", "python3"),
                python=sys.executable,
                host=socket.gethostname(),
                slurm_job=os.environ.get("SLURM_JOB_ID"),
                language_info=info,
                pid=getattr(manager.provisioner, "pid", None),
            )
            while not closed.is_set():
                try:
                    message = commands.get(timeout=0.1)
                except queue.Empty:
                    if not manager.is_alive():
                        raise ValueError("Notebook kernel exited.")
                    continue
                if message.get("cmd") == "execute":
                    execute(manager, client, message, limits)
        finally:
            if manager is not None:
                if manager.has_kernel:
                    manager.shutdown_kernel(now=True)
                manager.cleanup_resources()
            if client is not None:
                client.stop_channels()
            if manager is not None:
                context.destroy(linger=0)


if __name__ == "__main__":
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, terminate)
    try:
        run()
    except Exception as error:
        emit("error", message=str(error)[:8192])
        sys.exit(1)
