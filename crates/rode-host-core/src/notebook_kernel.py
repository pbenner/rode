"""One owned Jupyter kernel; JSON lines over the existing workspace process channel.

Standalone bridge launched on demand inside the project-host sandbox through process.rs.
Requires an explicitly installed jupyter_client and kernelspec; these are not file-helper
dependencies. A reader thread handles interrupts/shutdown while a bounded queue serializes
execution. stdin loss ends the owned kernel, and output carries execution ids for
source-version checks.
"""

import base64
import copy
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
commands = queue.Queue(maxsize=128)
closed = threading.Event()
interrupt = threading.Event()
widget_input_full = threading.Event()
write_lock = threading.Lock()
WIDGET_VIEW = "application/vnd.jupyter.widget-view+json"
WIDGET_STATE = "application/vnd.jupyter.widget-state+json"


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


class Widgets:
    """Standard widget comms, retained as replayable rich-output snapshots.

    The bridge never imports ipywidgets or evaluates frontend code. Binary
    buffers keep their standard embedding representation. Ordinary output RAM
    admission, chunking, source ownership and host replay also apply to widgets.
    """

    def __init__(self, client, limits):
        self.client = client
        self.limits = limits
        self.models = {}
        self.sizes = {}
        self.used = 0
        self.roots = {}
        self.published = {}
        self.dirty = set()

    @staticmethod
    def references(value):
        pending = [value]
        while pending:
            value = pending.pop()
            if isinstance(value, str) and value.startswith("IPY_MODEL_"):
                yield value[10:]
            elif isinstance(value, dict):
                pending.extend(value.values())
            elif isinstance(value, list):
                pending.extend(value)

    def graph(self, root):
        wanted = {root}
        pending = [root]
        # Frontend-only jslink models are not children of their visible boxes.
        # Include links touching the displayed graph, including chained links.
        while True:
            while pending:
                model = pending.pop()
                for reference in self.references(self.models.get(model, {}).get("state", {})):
                    if reference not in wanted:
                        wanted.add(reference)
                        pending.append(reference)
            additions = set()
            for model, value in self.models.items():
                state = value["state"]
                if state.get("_model_name") in ("LinkModel", "DirectionalLinkModel"):
                    references = set(self.references(state))
                    if references & wanted:
                        additions.update(references | {model})
            additions -= wanted
            if not additions:
                break
            wanted.update(additions)
            pending.extend(additions)
        return {key: self.models[key] for key in sorted(wanted) if key in self.models}

    def decorate(self, output):
        data = output.get("data", {})
        view = data.get(WIDGET_VIEW) if isinstance(data, dict) else None
        root = view.get("model_id") if isinstance(view, dict) else None
        if not isinstance(root, str) or root not in self.models:
            return None
        if root not in self.roots:
            self.roots[root] = dict(
                output_type="display_data",
                data=copy.deepcopy(
                    {key: value for key, value in data.items() if key != WIDGET_STATE}
                ),
                metadata=copy.deepcopy(output.get("metadata", {})),
            )
        output["data"] = dict(data, **{WIDGET_STATE: self.snapshot(root)})
        self.published[root] = len(compact(output).encode("utf-8"))
        self.dirty.discard(root)
        return "rode-widget:" + root

    def snapshot(self, root):
        return dict(version_major=2, version_minor=0, state=self.graph(root))

    def handle(self, event):
        kind, content = event.get("msg_type"), event.get("content", {})
        if kind not in ("comm_open", "comm_msg", "comm_close"):
            return False
        if not isinstance(content, dict):
            return True
        model = content.get("comm_id")
        if not isinstance(model, str) or not 0 < len(model) <= 128:
            return True
        affected = {root for root in self.roots if root == model or model in self.graph(root)}
        if kind == "comm_close":
            self.models.pop(model, None)
            self.used -= self.sizes.pop(model, 0)
        else:
            if kind == "comm_open" and content.get("target_name") != "jupyter.widget":
                return True
            data = content.get("data", {})
            if not isinstance(data, dict):
                return True
            # Frontend updates are already reflected in our model. Delayed
            # optional echoes must not overwrite more recent control input.
            if kind == "comm_msg" and data.get("method") != "update":
                return True
            patch = data.get("state", {})
            if not isinstance(patch, dict):
                return True
            previous = self.models.get(model)
            if kind == "comm_msg" and previous is None:
                return True
            entry = copy.deepcopy(previous or {"state": {}, "buffers": []})
            entry["state"].update(patch)
            # A patch replaces buffers at its changed top-level traits only.
            paths = data.get("buffer_paths", [])
            buffers = event.get("buffers", [])
            if (
                not isinstance(paths, list)
                or not isinstance(buffers, (list, tuple))
                or len(paths) != len(buffers)
                or any(not isinstance(buffer, (bytes, bytearray, memoryview)) for buffer in buffers)
                or any(
                    not isinstance(path, list)
                    or not path
                    or len(path) > 32
                    or not isinstance(path[0], str)
                    or any(type(key) not in (str, int) for key in path)
                    for path in paths
                )
            ):
                return True
            changed = set(patch) | {path[0] for path in paths}
            entry["buffers"] = [b for b in entry["buffers"] if b["path"][0] not in changed]
            entry["buffers"].extend(
                dict(encoding="base64", path=path, data=base64.b64encode(buffer).decode("ascii"))
                for path, buffer in zip(paths, buffers)
            )
            for field in ("model_name", "model_module", "model_module_version"):
                entry[field] = entry["state"].get("_" + field, "")
            size = len(compact(entry).encode("utf-8"))
            candidate = self.used - self.sizes.get(model, 0) + size
            if candidate > self.used and candidate > self.limits["bytes"]:
                emit(
                    "warning", id=0, message="Widget state exceeds the notebook output RAM budget."
                )
                return True
            self.used = candidate
            self.sizes[model] = size
            self.models[model] = entry
        self.dirty.update(affected | {root for root in self.roots if model in self.graph(root)})
        return True

    def flush(self):
        for root in sorted(self.dirty):
            output = dict(self.roots[root], data=dict(self.roots[root]["data"]))
            output["data"][WIDGET_STATE] = self.snapshot(root)
            size = len(compact(output).encode("utf-8"))
            if size <= max(self.limits["bytes"], self.published[root]):
                emit_output(
                    self.limits, id=0, output=output, update=True, display_id="rode-widget:" + root
                )
                self.published[root] = size
            if root not in self.models:
                self.roots.pop(root)
                self.published.pop(root)
        self.dirty.clear()

    def send(self, message):
        model = message.get("comm_id")
        data = message.get("data")
        if model not in self.models or not isinstance(data, dict):
            emit("warning", id=0, message="Widget is no longer connected; run its cell again.")
            return
        if data.get("method") not in ("update", "custom"):
            return
        message = self.client.session.msg("comm_msg", dict(comm_id=model, data=data))
        self.client.shell_channel.send(message)
        if data.get("method") == "update":
            # Jupyter frontends own their local model changes. Older widgets
            # and kernels with JUPYTER_WIDGETS_ECHO=0 send no value echo at all.
            self.handle(dict(msg_type="comm_msg", content=dict(comm_id=model, data=data)))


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
                    try:
                        commands.put_nowait(message)
                    except queue.Full:
                        if message.get("cmd") != "widget":
                            raise
                        widget_input_full.set()
            if len(pending) > LIMIT:
                raise ValueError("Notebook command exceeds 256 KiB.")
    except (OSError, ValueError, queue.Full):
        pass
    finally:
        closed.set()


def terminate(*_args):
    """End the bridge through normal finally-based kernel cleanup."""
    raise SystemExit(0)


def execute(manager, client, message, limits, widgets=None):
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
        if widgets is not None and widgets.handle(event):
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
            if widgets is not None and kind in ("display_data", "execute_result"):
                display_id = widgets.decorate(output) or display_id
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
    if widgets is not None:
        widgets.flush()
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
            widgets = Widgets(client, limits)
            while not closed.is_set():
                # Only this thread emits protocol events, so diagnostics cannot
                # interleave fragments of a large image or widget snapshot.
                if widget_input_full.is_set():
                    widget_input_full.clear()
                    emit(
                        "warning",
                        id=0,
                        message="Widget input queue is full; wait for the kernel before changing more controls.",
                    )
                try:
                    message = commands.get_nowait()
                except queue.Empty:
                    try:
                        event = client.get_iopub_msg(timeout=0.1)
                        widgets.handle(event)
                        # Drain a single burst before publishing a widget graph.
                        # Trait observers often update an image and several controls together.
                        for _ in range(63):
                            try:
                                widgets.handle(client.get_iopub_msg(timeout=0))
                            except queue.Empty:
                                break
                        widgets.flush()
                    except queue.Empty:
                        pass
                    if not manager.is_alive():
                        raise ValueError("Notebook kernel exited.")
                    continue
                if message.get("cmd") == "execute":
                    widgets.limits = dict(
                        limits, bytes=message.get("output_budget", limits["bytes"])
                    )
                    execute(manager, client, message, limits, widgets)
                elif message.get("cmd") == "widget":
                    widgets.send(message)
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
