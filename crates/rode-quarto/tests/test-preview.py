#!/usr/bin/env python3
"""Exercise the real preview server and watch acknowledgements, with private caches."""

import hashlib
import json
import os
import re
import selectors
import signal
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROVIDER = Path(
    os.environ.get("RODE_TEST_QUARTO_PROVIDER", ROOT.parents[1] / "target/debug/rode-quarto")
)
QUARTO = os.environ["RODE_TEST_QUARTO"]

with tempfile.TemporaryDirectory(
    prefix="rode-quarto-preview-", dir=os.environ.get("TMPDIR")
) as temporary:
    project = Path(temporary)
    env = os.environ.copy()
    for key, name in [
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CONFIG_HOME", "config"),
        ("TMPDIR", "tmp"),
    ]:
        directory = project / name
        directory.mkdir()
        env[key] = str(directory)
    source = project / "preview.qmd"
    source.write_text("---\ntitle: Preview test\n---\n\n# Original marker\n")
    request = dict(
        api=1,
        extension="pbenner.quarto",
        operation="quarto.preview",
        root=str(project),
        path=str(source),
        text="",
        document=dict(revision=hashlib.sha256(source.read_bytes()).hexdigest(), modified=False),
        settings=dict(quarto=QUARTO),
    )
    prepared = subprocess.run(
        [str(PROVIDER), "--stdio"],
        input=json.dumps(request),
        text=True,
        capture_output=True,
        check=True,
        env=env,
        timeout=20,
    )
    command = json.loads(prepared.stdout)["terminal"]
    process = subprocess.Popen(
        command,
        cwd=project,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=True,
    )
    selector = selectors.DefaultSelector()
    selector.register(process.stdout, selectors.EVENT_READ)
    selector.register(process.stderr, selectors.EVENT_READ)
    transcript = ""

    def observe(deadline):
        global transcript
        assert process.poll() is None, transcript
        remaining = deadline - time.monotonic()
        assert remaining > 0, transcript
        for key, _ in selector.select(min(remaining, 1)):
            data = os.read(key.fileobj.fileno(), 65536)
            if data:
                transcript += data.decode(errors="replace")
            else:
                selector.unregister(key.fileobj)

    try:
        deadline = time.monotonic() + 60
        while (match := re.search(r"http://127\.0\.0\.1:\d+/?", transcript)) is None:
            observe(deadline)
        url = match.group()
        with urllib.request.urlopen(url, timeout=10) as response:
            assert "Original marker" in response.read().decode()
        source.write_text(source.read_text().replace("Original marker", "Updated marker"))
        deadline = time.monotonic() + 30
        while True:
            try:
                with urllib.request.urlopen(url, timeout=5) as response:
                    if "Updated marker" in response.read().decode():
                        break
            except (urllib.error.URLError, TimeoutError):
                pass
            observe(deadline)
        print("Quarto live preview served the document and acknowledged a saved edit.")
    finally:
        if process.poll() is None:
            os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=10)
        selector.close()
