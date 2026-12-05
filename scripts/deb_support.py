"""Executable checks shared by Debian package assembly and extraction tests."""

import json
import subprocess


def check_elf(path, architecture, static=False):
    """Require a native executable; static helpers may have neither a loader nor dependencies."""
    with path.open("rb") as source:
        header = source.read(64)
    machines = {"amd64": 62, "arm64": 183}
    if (
        len(header) != 64
        or header[:7] != b"\x7fELF\x02\x01\x01"
        or int.from_bytes(header[16:18], "little") not in (2, 3)
        or int.from_bytes(header[18:20], "little") != machines[architecture]
    ):
        raise ValueError(f"{path} is not a Linux executable for Debian architecture {architecture}")
    if static:
        headers = subprocess.check_output(["readelf", "-lW", str(path)], text=True)
        dynamic = subprocess.check_output(["readelf", "-dW", str(path)], text=True)
        if "INTERP" in headers or "(NEEDED)" in dynamic:
            raise ValueError(f"{path} must be static, without a dynamic loader or shared libraries")


def _helper_info(program, prefix):
    """Inspect compatibility metadata without starting a service or touching user state."""
    try:
        reply = subprocess.check_output(
            [str(program), *prefix, "protocol", "--capabilities"],
            text=True,
            stderr=subprocess.PIPE,
            timeout=10,
        )
        if len(reply.encode()) > 16 * 1024:
            raise ValueError("Helper metadata exceeds 16 KiB")
        info = json.loads(reply)
        if (
            not isinstance(info, dict)
            or any(
                type(info.get(key)) is not int
                for key in ("format", "api", "host_protocol", "session_protocol")
            )
            or any(not isinstance(info.get(key), str) for key in ("os", "architecture"))
            or not isinstance(info.get("capabilities"), list)
            or len(info["capabilities"]) > 64
            or any(
                not isinstance(value, str)
                or not value
                or len(value.encode()) > 64
                or any(ord(character) < 32 or 127 <= ord(character) <= 159 for character in value)
                for value in [info.get("version"), *info["capabilities"]]
            )
        ):
            raise ValueError("Malformed helper metadata")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise ValueError(
            f"Cannot inspect helper compatibility for {program}. "
            "Rebuild the editor and run cargo xtask build-helper."
        ) from error
    return info


def check_helper(binary, helper):
    """Reject stale helper contracts while allowing compatible releases and extra capabilities."""
    expected = _helper_info(binary, ["--session-service"])
    actual = _helper_info(helper, [])
    fields = ("format", "api", "host_protocol", "session_protocol", "os", "architecture")
    mismatched = [key for key in fields if actual[key] != expected[key]]
    missing = sorted(set(expected["capabilities"]) - set(actual["capabilities"]))
    if mismatched or missing:
        details = ", ".join(mismatched + [f"missing {capability}" for capability in missing])
        raise ValueError(
            f"The terminal helper is incompatible with this editor ({details}). "
            "Rebuild it with cargo xtask build-helper, or select a compatible --helper."
        )
