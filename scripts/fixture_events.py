"""Wait for local fixture changes without delaying already-acknowledged input."""

import ctypes
import os
import select
from contextlib import contextmanager
from pathlib import Path


@contextmanager
def release_gate(path):
    """Hold fixture work until its observer explicitly writes a release byte."""
    path = Path(path)
    os.mkfifo(path, 0o600)
    try:
        descriptor = os.open(path, os.O_RDWR | os.O_NONBLOCK | os.O_CLOEXEC)
        with os.fdopen(descriptor, "wb", buffering=0) as release:
            yield release
    finally:
        path.unlink(missing_ok=True)


class FileChanges:
    """Observe atomic file replacement and owned-process exit on Linux.

    Subscribe before reading the condition so an update between that read and
    wait remains queued. Watching the directory also covers newly created and
    renamed snapshots. Notifications only wake the caller: its actual assertion
    still decides readiness. Unsupported filesystems retain bounded polling.
    """

    def __init__(self, path, process=None):
        self.file = None
        self.process = None
        try:
            libc = ctypes.CDLL(None, use_errno=True)
            initialize = libc.inotify_init1
            initialize.argtypes = [ctypes.c_int]
            initialize.restype = ctypes.c_int
            watch = libc.inotify_add_watch
            watch.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_uint32]
            watch.restype = ctypes.c_int
            descriptor = initialize(os.O_CLOEXEC | os.O_NONBLOCK)
            if descriptor >= 0:
                # MODIFY, CLOSE_WRITE, moves, CREATE, DELETE and directory loss.
                if watch(descriptor, os.fsencode(Path(path).parent), 0xFCA) >= 0:
                    self.file = descriptor
                else:
                    os.close(descriptor)
        except (AttributeError, OSError):
            pass
        if process is not None and type(process.pid) is int:
            try:
                self.process = os.pidfd_open(process.pid)
            except (AttributeError, OSError):
                pass

    def __enter__(self):
        return self

    def __exit__(self, *_args):
        for descriptor in (self.file, self.process):
            if descriptor is not None:
                os.close(descriptor)

    def wait(self, timeout):
        descriptors = [fd for fd in (self.file, self.process) if fd is not None]
        # A safety check also covers notification loss/network filesystems and
        # platforms without pidfds. It is not a minimum delay after an event.
        maximum = 0.25 if self.file is not None else 0.05
        readable, _, _ = select.select(descriptors, [], [], max(0, min(timeout, maximum)))
        if self.file in readable:
            # Return to the assertion even if a busy producer keeps queuing
            # events. Any remainder will make the next wait immediately ready.
            try:
                os.read(self.file, 65536)
            except BlockingIOError:
                pass
