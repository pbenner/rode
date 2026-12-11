#!/usr/bin/env python3
"""Format workspace packages without rewriting their vendored dependencies."""

import argparse
import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def command(root=ROOT, *, check=False):
    metadata = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
            cwd=root,
            text=True,
        )
    )
    members = set(metadata["workspace_members"])
    names = sorted(p["name"] for p in metadata["packages"] if p["id"] in members)
    if not names:
        raise ValueError("Cargo reported no workspace packages to format")
    args = ["cargo", "fmt"]
    for name in names:
        args.extend(["--package", name])
    if check:
        args.append("--check")
    return args


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check", action="store_true", help="Check formatting without writing files"
    )
    args = parser.parse_args()
    return subprocess.call(command(check=args.check), cwd=ROOT)


if __name__ == "__main__":
    raise SystemExit(main())
