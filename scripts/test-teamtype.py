#!/usr/bin/env python3
"""Exercise the provider against a real Teamtype daemon and a second editor client.

Set RODE_TEST_TEAMTYPE to an installed executable. This opt-in integration test
does not download software, publish join codes, or connect to a remote peer.
"""

import json
import os
import queue
import shutil
import subprocess
import threading
import time
from contextlib import ExitStack
from pathlib import Path

from fixture_events import FileChanges
from fixture_support import fixture_directory, fixture_environment
from ui_display import stop_group

ROOT = Path(__file__).resolve().parent.parent


class Editor:
    def __init__(self, stack, command, root, env, log, *, framed):
        self.process = subprocess.Popen(
            command,
            cwd=root,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=log,
            start_new_session=True,
        )
        stack.callback(stop_group, self.process)
        self.framed = framed
        self.events = queue.Queue()
        self.pending = []
        self.sequence = 0

        def read():
            try:
                while True:
                    line = self.process.stdout.readline(8193)
                    if not line:
                        raise EOFError("Editor client exited")
                    if framed:
                        assert line.lower().startswith(b"content-length:")
                        length = int(line.split(b":", 1)[1])
                        assert 0 < length <= 8 * 1024 * 1024
                        assert self.process.stdout.readline(8193) in (b"\n", b"\r\n")
                        data = self.process.stdout.read(length)
                        assert len(data) == length
                    else:
                        data = line
                        while not data.endswith(b"\n"):
                            assert len(data) < 8 * 1024 * 1024
                            part = self.process.stdout.readline(8193)
                            if not part:
                                raise EOFError("Truncated editor reply")
                            data += part
                    self.events.put(json.loads(data))
            except BaseException as error:
                self.events.put(error)

        threading.Thread(target=read, daemon=True).start()

    def send(self, method, params, *, notification=False):
        self.sequence += 1
        value = dict(jsonrpc="2.0", method=method, params=params)
        if not notification:
            value["id"] = self.sequence
        data = json.dumps(value, ensure_ascii=False).encode()
        self.process.stdin.write(
            f"Content-Length: {len(data)}\r\n\r\n".encode() + data if self.framed else data + b"\n"
        )
        self.process.stdin.flush()
        return self.sequence

    def receive(self, predicate, description):
        deadline = time.monotonic() + 15
        for index, value in enumerate(self.pending):
            if predicate(value):
                return self.pending.pop(index)
        while True:
            try:
                value = self.events.get(timeout=max(0.001, deadline - time.monotonic()))
            except queue.Empty as error:
                raise AssertionError((description, self.pending)) from error
            assert not isinstance(value, BaseException), (description, value)
            if predicate(value):
                return value
            self.pending.append(value)
            assert time.monotonic() < deadline, (description, self.pending)

    def reply(self, number):
        value = self.receive(lambda value: value.get("id") == number, "No request acknowledgement")
        assert "error" not in value, value
        return value["result"]

    def request(self, method, params):
        return self.reply(self.send(method, params))


def apply(text, edits):
    lines = text.splitlines(keepends=True)
    lines += [""] if text.endswith("\n") or not lines else []

    def position(value):
        return sum(len(line) for line in lines[: value["line"]]) + value["character"]

    for edit in sorted(edits, key=lambda edit: position(edit["range"]["start"]), reverse=True):
        start, end = position(edit["range"]["start"]), position(edit["range"]["end"])
        text = text[:start] + edit["replacement"] + text[end:]
    return text


def prefix(text):
    return [
        dict(
            range=dict(start=dict(line=0, character=0), end=dict(line=0, character=0)),
            replacement=text,
        )
    ]


def run():
    teamtype = os.environ.get("RODE_TEST_TEAMTYPE") or shutil.which("teamtype")
    if not teamtype:
        raise SystemExit("Set RODE_TEST_TEAMTYPE to run this opt-in real-daemon test")
    teamtype = str(Path(teamtype).resolve())
    provider = Path(os.environ.get("RODE_TEST_BINARY", ROOT / "target/debug/rode")).with_name(
        "rode-teamtype"
    )
    with fixture_directory(prefix="rode-teamtype-real-") as directory, ExitStack() as stack:
        base = Path(directory)
        root = base / "project"
        root.mkdir()
        (root / ".teamtype").mkdir(mode=0o700)
        source = root / "λ file.txt"
        initial = "hello 😀\n"
        source.write_text(initial)
        env = fixture_environment(base)
        log = stack.enter_context((base / "daemon.log").open("w"))
        daemon = subprocess.Popen(
            [
                teamtype,
                "share",
                "--no-join-code",
                "--username",
                "Test peer",
                "--directory",
                str(root),
            ],
            env=env,
            stdout=log,
            stderr=log,
            start_new_session=True,
        )
        stack.callback(stop_group, daemon)
        deadline = time.monotonic() + 15
        with FileChanges(root / ".teamtype", daemon) as changes:
            while not (root / ".teamtype/socket").exists():
                assert daemon.poll() is None, (base / "daemon.log").read_text()
                assert time.monotonic() < deadline, "Teamtype did not publish its local socket"
                changes.wait(deadline - time.monotonic())
        rode = Editor(stack, [str(provider), "--client"], root, env, log, framed=False)
        peer = Editor(stack, [teamtype, "client"], root, env, log, framed=True)
        assert rode.request("initialize", dict(settings=dict(teamtype=teamtype)))["auto_save"]
        uri = source.as_uri()
        rode.request("open", dict(uri=uri, content=initial))
        peer.request("open", dict(uri=uri, content=initial))
        rode.request("edit", dict(uri=uri, revision=0, delta=prefix("RODE ")))
        edit = peer.receive(
            lambda value: value.get("method") == "edit", "Peer did not receive RODE edit"
        )["params"]
        assert edit["revision"] == 0
        expected = apply(initial, edit["delta"])
        assert expected == "RODE " + initial
        first = rode.send("edit", dict(uri=uri, revision=0, delta=prefix("A ")))
        second = peer.send("edit", dict(uri=uri, revision=1, delta=prefix("B ")))
        rode.reply(first)
        peer.reply(second)
        contents = ["A " + expected, "B " + expected]
        for client, index, revision in [(rode, 0, 2), (peer, 1, 1)]:
            while True:
                edit = client.receive(
                    lambda value: value.get("method") == "edit", "Concurrent edits did not converge"
                )["params"]
                if edit["revision"] == revision:
                    contents[index] = apply(contents[index], edit["delta"])
                    break
        assert contents[0] == contents[1], contents
        assert "A " in contents[0] and "B " in contents[0] and initial in contents[0]
        checkpoint = rode.request("checkpoint", dict(uri=uri))
        assert checkpoint["content"] == contents[0] == source.read_text(), checkpoint
        peer.send(
            "cursor",
            dict(
                uri=uri,
                ranges=[dict(start=dict(line=0, character=2), end=dict(line=0, character=2))],
            ),
            notification=True,
        )
        cursor = rode.receive(
            lambda value: value.get("method") == "cursor", "Remote cursor was not delivered"
        )["params"]
        assert cursor["uri"] == uri and cursor["ranges"][0]["end"]["character"] == 2
        rode.request("close", dict(uri=uri))
        peer.request("close", dict(uri=uri))
        stop_group(daemon)
        rode.receive(
            lambda value: value.get("method") == "provider.error", "Daemon exit was not reported"
        )
        print(
            "Real Teamtype: two editor clients, Unicode paths, concurrent edits, disk checkpoints, cursors and daemon failure passed."
        )


if __name__ == "__main__":
    run()
