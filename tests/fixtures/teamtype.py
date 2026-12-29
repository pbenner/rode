#!/usr/bin/env python3
"""Deterministic Teamtype CLI/editor protocol fixture; no network or timed work."""

import json
import os
import sys
import threading
from pathlib import Path
from urllib.parse import unquote, urlparse

ROOT = Path.cwd()
LOCK = threading.RLock()
FILES = {}
HOLD_CLOSE = set()
HELD = {}


def record(value):
    with (ROOT / "teamtype-rpc.jsonl").open("a") as output:
        output.write(json.dumps(value) + "\n")


def send(value):
    data = json.dumps(value, ensure_ascii=False).encode()
    with LOCK:
        sys.stdout.buffer.write(f"Content-Length: {len(data)}\r\n\r\n".encode() + data)
        sys.stdout.buffer.flush()


def source(uri):
    return Path(unquote(urlparse(uri).path))


def apply(text, edits):
    lines = text.splitlines(keepends=True)
    if not lines or text.endswith("\n"):
        lines += [""]

    def offset(position):
        return sum(len(line) for line in lines[: position["line"]]) + position["character"]

    for edit in sorted(edits, key=lambda edit: offset(edit["range"]["start"]), reverse=True):
        start, end = offset(edit["range"]["start"]), offset(edit["range"]["end"])
        text = text[:start] + edit["replacement"] + text[end:]
    return text


def controls():
    with (ROOT / "teamtype-events").open() as events:
        for line in events:
            command = json.loads(line)
            if command["action"] == "exit":
                os._exit(3)
            with LOCK:
                uri = command["uri"]
                state = FILES[uri]
                text = state["content"]
                if command["action"] == "hold-close":
                    HOLD_CLOSE.add(uri)
                    record(dict(method="hold-close", params=command))
                elif command["action"] == "release-close":
                    # A queued old edit must drain before the close acknowledgement.
                    send(
                        dict(
                            jsonrpc="2.0",
                            method="edit",
                            params=dict(
                                uri=uri,
                                revision=0,
                                delta=[
                                    dict(
                                        range=dict(
                                            start=dict(line=0, character=0),
                                            end=dict(line=0, character=0),
                                        ),
                                        replacement="STALE EDIT ",
                                    )
                                ],
                            ),
                        )
                    )
                    send(dict(jsonrpc="2.0", id=HELD.pop(uri), result=None))
                    HOLD_CLOSE.remove(uri)
                    FILES.pop(uri)
                if command["action"] == "replace":
                    end = dict(line=text.count("\n"), character=len(text.rsplit("\n", 1)[-1]))
                    delta = [
                        dict(
                            range=dict(start=dict(line=0, character=0), end=end),
                            replacement=command["content"],
                        )
                    ]
                    state["content"] = command["content"]
                    state["daemon"] += 1
                    source(uri).write_text(state["content"])
                    send(
                        dict(
                            jsonrpc="2.0",
                            method="edit",
                            params=dict(uri=uri, revision=state["editor"], delta=delta),
                        )
                    )
                    record(dict(method="peer-edit", params=command))


def run():
    if sys.argv[1:] == ["--version"]:
        print("teamtype-fixture 1")
        return
    assert sys.argv[1:] == ["client"], sys.argv
    record(dict(method="started", pid=os.getpid()))
    threading.Thread(target=controls, daemon=True).start()
    while True:
        header = sys.stdin.buffer.readline(8193)
        if not header:
            return
        assert header.lower().startswith(b"content-length:")
        length = int(header.split(b":", 1)[1])
        assert 0 < length <= 8 * 1024 * 1024
        assert sys.stdin.buffer.readline(8193) == b"\r\n"
        request = json.loads(sys.stdin.buffer.read(length))
        with LOCK:
            record(request)
            method, params = request["method"], request["params"]
            uri = params["uri"]
            if method == "open":
                assert uri not in HELD, "Source reopened before its close acknowledgement"
                FILES[uri] = dict(content=params["content"], editor=0, daemon=0)
            elif method == "edit":
                state = FILES[uri]
                assert params["revision"] == state["daemon"], request
                state["content"] = apply(state["content"], params["delta"])
                state["editor"] += 1
                source(uri).write_text(state["content"])
            elif method == "close":
                if uri in HOLD_CLOSE:
                    HELD[uri] = request["id"]
                    continue
                FILES.pop(uri, None)
            elif method != "cursor":
                raise AssertionError(method)
            if "id" in request:
                send(dict(jsonrpc="2.0", id=request["id"], result=None))
            if method == "open":
                send(
                    dict(
                        jsonrpc="2.0",
                        method="cursor",
                        params=dict(
                            userid="peer",
                            name="Partner",
                            uri=uri,
                            ranges=[
                                dict(start=dict(line=0, character=1), end=dict(line=0, character=1))
                            ],
                        ),
                    )
                )


if __name__ == "__main__":
    run()
