#!/usr/bin/env python3
"""Relay a fixture command unchanged and acknowledge actual stdout backpressure.

Usage: backpressure_relay.py MARKER COMMAND [ARG...]. The marker is published
only when the consumer's pipe refuses a write, never after an assumed delay.
The caller owns this process group, including the relayed command.
"""

import os
import select
import subprocess
import sys
import threading
from pathlib import Path

marker = Path(sys.argv[1])
child = subprocess.Popen(sys.argv[2:], stdin=subprocess.PIPE, stdout=subprocess.PIPE)


def input_stream():
    try:
        while data := os.read(sys.stdin.fileno(), 65536):
            child.stdin.write(data)
            child.stdin.flush()
    except BrokenPipeError:
        pass
    finally:
        try:
            child.stdin.close()
        except BrokenPipeError:
            pass


threading.Thread(target=input_stream, daemon=True).start()
os.set_blocking(sys.stdout.fileno(), False)
try:
    while data := os.read(child.stdout.fileno(), 65536):
        pending = memoryview(data)
        while pending:
            try:
                pending = pending[os.write(sys.stdout.fileno(), pending) :]
            except BlockingIOError:
                if not marker.exists():
                    temporary = marker.with_suffix(".pending")
                    temporary.write_text("blocked")
                    temporary.replace(marker)
                select.select([], [sys.stdout.fileno()], [])
    raise SystemExit(child.wait())
finally:
    if child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(timeout=5)
