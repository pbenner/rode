#!/usr/bin/env python3
"""Install pinned Chrome for Testing for the document CI lanes; never run by RODE."""

import hashlib
import shlex
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path

VERSION = "159.0.8154.112"
SHA256 = "698e182d4e1144476a76e1453057a7cd8b4a5532270ff8813942df620b02a802"
URL = f"https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/linux64/chrome-headless-shell-linux64.zip"


def main():
    destination = Path(__file__).resolve().parent.parent / "target/html-browser"
    destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryFile() as archive:
        digest = hashlib.sha256()
        with urllib.request.urlopen(URL, timeout=30) as response:
            while block := response.read(1024 * 1024):
                archive.write(block)
                digest.update(block)
        if digest.hexdigest() != SHA256:
            raise ValueError("Chrome for Testing archive checksum mismatch")
        archive.seek(0)
        with zipfile.ZipFile(archive) as source:
            for info in source.infolist():
                path = Path(info.filename)
                if path.is_absolute() or ".." in path.parts:
                    raise ValueError("Unsafe path in browser archive")
            source.extractall(destination)
    browser = destination / "chrome-headless-shell-linux64/chrome-headless-shell"
    browser.chmod(0o755)
    # CI runs controlled fixtures on hosts that can disable user namespaces.
    # Production RODE always keeps Chromium's own sandbox enabled.
    launcher = destination / "test-browser"
    launcher.write_text("#!/bin/sh\nexec " + shlex.quote(str(browser)) + ' --no-sandbox "$@"\n')
    launcher.chmod(0o755)
    print(launcher)
    return 0


if __name__ == "__main__":
    sys.exit(main())
