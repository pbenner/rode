#!/usr/bin/env bash
# Build a rootless editor Debian package, including the static terminal helper.
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 scripts/build-deb.py "$@"
