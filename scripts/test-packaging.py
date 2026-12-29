#!/usr/bin/env python3
"""Check Debian packaging and user runtime setup without compilers, network access or installation."""

import contextlib
import hashlib
import io
import json
import os
import runpy
import struct
import sys
import tarfile
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import Mock, patch

from deb_support import check_elf, check_helper

BUILDER = runpy.run_path(str(Path(__file__).with_name("build-deb.py")))
BUNDLER = runpy.run_path(str(Path(__file__).with_name("bundle-codex.py")))


class ExecutableChecks(unittest.TestCase):
    def test_static_helpers_cannot_have_a_loader_or_needed_libraries(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "helper"
            header = bytearray(64)
            header[:7] = b"\x7fELF\x02\x01\x01"
            struct.pack_into("<HHI", header, 16, 3, 62, 1)
            path.write_bytes(header)
            for headers, dynamic in [
                ("INTERP", ""),
                ("LOAD", "0x1 (NEEDED) Shared library: [libc.so.6]"),
            ]:
                with patch("deb_support.subprocess.check_output", side_effect=[headers, dynamic]):
                    with self.assertRaisesRegex(ValueError, "must be static"):
                        check_elf(path, "amd64", static=True)
            with patch(
                "deb_support.subprocess.check_output", side_effect=["LOAD", "No dynamic section"]
            ):
                check_elf(path, "amd64", static=True)
            for offset, value in [(16, 1), (18, 183)]:
                bad = header.copy()
                struct.pack_into("<H", bad, offset, value)
                path.write_bytes(bad)
                with self.assertRaisesRegex(ValueError, "not a Linux executable"):
                    check_elf(path, "amd64")
            path.write_bytes(header[:20])
            with self.assertRaisesRegex(ValueError, "not a Linux executable"):
                check_elf(path, "amd64")

    def helper_info(self):
        return dict(
            format=1,
            api=1,
            host_protocol=1,
            session_protocol=32,
            os="linux",
            architecture="x86_64",
            version="1.0.0",
            capabilities=["files", "sessions", "host_slurm"],
        )

    def test_helpers_match_protocols_platform_and_required_capabilities(self):
        expected = self.helper_info()
        for field in [
            "format",
            "api",
            "host_protocol",
            "session_protocol",
            "os",
            "architecture",
            "capabilities",
        ]:
            actual = expected.copy()
            actual[field] = (
                expected[field] + 1
                if type(expected[field]) is int
                else ["files", "sessions"]
                if field == "capabilities"
                else "wrong-platform"
            )
            with patch(
                "deb_support.subprocess.check_output",
                side_effect=[json.dumps(expected), json.dumps(actual)],
            ):
                with self.assertRaisesRegex(ValueError, "incompatible with this editor"):
                    check_helper(Path("editor"), Path("helper"))
        actual = dict(expected, version="2.0.0", capabilities=expected["capabilities"] + ["extra"])
        with patch(
            "deb_support.subprocess.check_output",
            side_effect=[json.dumps(expected), json.dumps(actual)],
        ) as run:
            check_helper(Path("editor"), Path("helper"))
        self.assertEqual(
            run.call_args_list[0].args[0],
            ["editor", "--session-service", "protocol", "--capabilities"],
        )
        self.assertEqual(run.call_args_list[1].args[0], ["helper", "protocol", "--capabilities"])

    def test_legacy_or_malformed_helper_replies_cannot_bypass_compatibility_checks(self):
        expected = self.helper_info()
        for reply in [
            "25",
            "not JSON",
            "x" * (16 * 1024 + 1),
            json.dumps(dict(expected, capabilities="files")),
            json.dumps(dict(expected, api=True)),
            json.dumps(dict(expected, version=None)),
            json.dumps(dict(expected, version="")),
            json.dumps(dict(expected, version="x" * 65)),
            json.dumps(dict(expected, version="é" * 33)),
            json.dumps(dict(expected, version="1.0\ninvalid")),
            json.dumps(dict(expected, capabilities=expected["capabilities"] + ["bad\u0085label"])),
            json.dumps(dict(expected, capabilities=expected["capabilities"] + ["é" * 33])),
        ]:
            with patch(
                "deb_support.subprocess.check_output", side_effect=[json.dumps(expected), reply]
            ):
                with self.assertRaisesRegex(ValueError, "cargo xtask build-helper"):
                    check_helper(Path("editor"), Path("helper"))


class VendoredSandbox(unittest.TestCase):
    def test_pinned_sandbox_sources_match_the_recorded_release_snapshot(self):
        root = Path(__file__).resolve().parent.parent / "crates/rode-bwrap"
        manifest = json.loads((root / "vendor.json").read_text())
        paths = {
            str(path.relative_to(root)) for path in (root / "vendor").rglob("*") if path.is_file()
        }
        self.assertEqual(paths, set(manifest["files"]))
        for name, digest in manifest["files"].items():
            self.assertEqual(hashlib.sha256((root / name).read_bytes()).hexdigest(), digest, name)
        for name in ["bubblewrap", "libcap"]:
            self.assertTrue(manifest[name]["url"].startswith("https://"))
            self.assertEqual(len(manifest[name]["sha256"]), 64)


class DependencyNotices(unittest.TestCase):
    def test_local_dependencies_keep_their_notices_without_including_workspace_code(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "packaging/licenses").mkdir(parents=True)
            (root / "packaging/licenses/manifest.json").write_text("[]")
            vendor = root / "vendor/parser"
            vendor.mkdir(parents=True)
            notice = "MIT license fixture; Copyright parser author"
            (vendor / "LICENSE").write_text(notice)
            word = root / "vendor/word"
            (word / "fonts").mkdir(parents=True)
            (word / "LICENSE").write_text("Word engine license fixture")
            for name in ["LICENSE-Face", "NOTICE-Face", "SUBSET-Face.md"]:
                (word / "fonts" / name).write_text(f"font attribution fixture: {name}")
            (word / "fonts/Face.ttf").write_bytes(b"font bytes must not appear in notices")
            metadata = {
                "workspace_members": ["own-crate"],
                "packages": [
                    {"id": "own-crate", "name": "rode", "version": "0.1.0", "source": None},
                    {
                        "id": "local-parser",
                        "name": "fixture-parser",
                        "version": "1.2.3",
                        "source": None,
                        "manifest_path": str(vendor / "Cargo.toml"),
                        "license": "MIT",
                    },
                    {"id": "unused", "name": "unused-parser", "version": "9", "source": None},
                    {
                        "id": "word-layout",
                        "name": "oxml-layout",
                        "version": "0.15.0",
                        "source": "registry",
                        "manifest_path": str(word / "Cargo.toml"),
                        "license": "MIT OR Apache-2.0",
                    },
                ],
            }

            def output(*command):
                if "metadata" in command:
                    return json.dumps(metadata)
                if "tree" in command:
                    return "rode v0.1.0\nfixture-parser v1.2.3 (local path)\noxml-layout v0.15.0\n"
                if "-vV" in command:
                    return "host: fixture-host\n"
                if "--print" in command:
                    return str(root / "sysroot")
                if command[-1] in ("--theme-licenses", "--syntax-licenses"):
                    return "embedded fixture notices"
                raise AssertionError(command)

            with patch.dict(BUILDER["notices"].__globals__, ROOT=root, output=output):
                result = BUILDER["notices"](root / "rode").decode()
            self.assertIn("fixture-parser 1.2.3", result)
            self.assertIn(notice, result)
            self.assertNotIn("rode 0.1.0", result)
            self.assertNotIn("unused-parser", result)
            for name in ["LICENSE-Face", "NOTICE-Face", "SUBSET-Face.md"]:
                self.assertIn(f"font attribution fixture: {name}", result)
            self.assertNotIn("font bytes must not appear in notices", result)


@contextlib.contextmanager
def runtime_fixture():
    """Exercise the real preparer with a tiny pinned archive and no internet/user data."""
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        (root / "packaging/codex-licenses").mkdir(parents=True)
        (root / "packaging/codex-licenses/LICENSE").write_bytes(b"fixture license")
        executable = b"#!/bin/sh\necho user-runtime-fixture\n"
        archive = io.BytesIO()
        with tarfile.open(fileobj=archive, mode="w:gz") as package:
            member = tarfile.TarInfo("codex")
            member.size = len(executable)
            package.addfile(member, io.BytesIO(executable))
        archive = archive.getvalue()
        archive_hash = hashlib.sha256(archive).hexdigest()
        spec = {
            "member": "codex",
            "url": "https://invalid.example/codex.tar.gz",
            "sha256": hashlib.sha256(executable).hexdigest(),
            "size": len(executable),
            "archive_sha256": archive_hash,
            "archive_size": len(archive),
        }
        manifest = root / "packaging/codex.json"
        manifest.write_text(
            json.dumps(
                {
                    "version": "9-fixture",
                    "targets": {"x86_64": spec, "aarch64": spec},
                    "notices": [
                        {
                            "file": "LICENSE",
                            "sha256": hashlib.sha256(b"fixture license").hexdigest(),
                        }
                    ],
                }
            )
        )
        cache = root / "target/codex-downloads"
        cache.mkdir(parents=True)
        (cache / (archive_hash + ".tar.gz")).write_bytes(archive)
        with (
            patch.dict(BUNDLER["install"].__globals__, ROOT=root, MANIFEST=manifest),
            patch.dict(os.environ, HOME=str(root / "home"), XDG_DATA_HOME=str(root / "user data")),
            patch("urllib.request.urlopen", side_effect=AssertionError("Unexpected download")),
        ):
            yield root, manifest


class UserRuntime(unittest.TestCase):
    def test_user_install_rejects_writable_ancestors_before_downloading(self):
        with runtime_fixture() as (root, _manifest):
            shared = root / "shared"
            data = shared / "data"
            data.mkdir(parents=True, mode=0o700)
            shared.chmod(0o777)
            with patch.dict(os.environ, XDG_DATA_HOME=str(data)):
                with self.assertRaisesRegex(ValueError, "ancestor is writable"):
                    BUNDLER["install"]("x86_64")
            self.assertFalse((data / "rode").exists())
            # Even an alias whose target returns to a protected directory must
            # not conceal a replaceable component of the resolution path.
            (data / "back").symlink_to(root, target_is_directory=True)
            alias = root / "alias"
            alias.symlink_to(data / "back", target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "ancestor is writable"):
                BUNDLER["trusted_ancestors"](alias)

    def test_install_repairs_missing_helpers_without_replacing_the_main_executable(self):
        with runtime_fixture() as (root, manifest):
            destination = BUNDLER["install"]("x86_64")
            inode = (destination / "codex").stat().st_ino
            pin = json.loads(manifest.read_text())
            body = b"#!/bin/sh\necho helper-fixture\n"
            archive = io.BytesIO()
            with tarfile.open(fileobj=archive, mode="w:gz") as package:
                member = tarfile.TarInfo("helper")
                member.size = len(body)
                package.addfile(member, io.BytesIO(body))
            data = archive.getvalue()
            digest = hashlib.sha256(data).hexdigest()
            (root / "target/codex-downloads" / (digest + ".tar.gz")).write_bytes(data)
            pin["targets"]["x86_64"]["helpers"] = {
                "codex-code-mode-host": dict(
                    member="helper",
                    url="https://invalid.example/helper",
                    size=len(body),
                    sha256=hashlib.sha256(body).hexdigest(),
                    archive_size=len(data),
                    archive_sha256=digest,
                )
            }
            manifest.write_text(json.dumps(pin))
            BUNDLER["install"]("x86_64")
            self.assertEqual((destination / "codex").stat().st_ino, inode)
            self.assertEqual((destination / "codex-code-mode-host").read_bytes(), body)
            self.assertTrue((destination / "codex-code-mode-host").stat().st_mode & 0o111)
            self.assertEqual(json.loads((destination / "manifest.json").read_text()), pin)
            BUNDLER["install"]("x86_64")

    def test_user_data_lookup_ignores_empty_or_relative_xdg_paths(self):
        with runtime_fixture() as (root, _manifest):
            self.assertEqual(BUNDLER["user_runtime_root"](), root / "user data/rode/codex")
            for value in [None, "", "relative"]:
                with patch.dict(os.environ):
                    if value is None:
                        os.environ.pop("XDG_DATA_HOME", None)
                    else:
                        os.environ["XDG_DATA_HOME"] = value
                    self.assertEqual(
                        BUNDLER["user_runtime_root"](), root / "home/.local/share/rode/codex"
                    )
                    os.environ.pop("HOME", None)
                    with self.assertRaisesRegex(ValueError, "Set HOME"):
                        BUNDLER["user_runtime_root"]()

    def test_concurrent_user_installs_select_complete_reusable_runtimes(self):
        with runtime_fixture() as (root, manifest):
            # The installer must not repair the user's data directory. Create
            # this ancestor privately regardless of the caller's umask.
            (root / "user data").mkdir(mode=0o700)
            parent = root / "user data/rode"
            parent.mkdir(parents=True)
            parent.chmod(0o775)
            (parent / "existing-settings").write_text("preserve")
            architectures = ["x86_64", "aarch64", "x86_64", "aarch64"]
            with ThreadPoolExecutor(max_workers=4) as pool:
                bundles = list(pool.map(BUNDLER["install"], architectures))
            base = root / "user data/rode/codex"
            self.assertEqual((base / "manifest.json").read_bytes(), manifest.read_bytes())
            self.assertEqual((base / "manifest.json").stat().st_mode & 0o777, 0o644)
            for architecture, bundle in zip(architectures, bundles, strict=True):
                self.assertEqual(bundle, base / "9-fixture" / architecture)
                self.assertEqual((bundle / "manifest.json").read_bytes(), manifest.read_bytes())
                self.assertTrue(os.access(bundle / "codex", os.X_OK))
                self.assertEqual((bundle / "LICENSE").read_bytes(), b"fixture license")
            self.assertFalse(list(base.glob(".manifest-*")))
            self.assertEqual((parent / "existing-settings").read_text(), "preserve")
            self.assertEqual(parent.stat().st_mode & 0o022, 0)

    def test_failed_verification_preserves_the_previous_selection(self):
        with runtime_fixture() as (root, manifest):
            first = BUNDLER["install"]("x86_64")
            selector = root / "user data/rode/codex/manifest.json"
            original = selector.read_bytes()
            changed = json.loads(manifest.read_text())
            changed["targets"]["aarch64"]["sha256"] = "0" * 64
            manifest.write_text(json.dumps(changed))
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                BUNDLER["install"]("aarch64")
            self.assertEqual(selector.read_bytes(), original)
            self.assertTrue((first / "codex").is_file())
            self.assertFalse(first.with_name("aarch64").exists())

    def test_unsafe_paths_and_unavailable_architectures_do_not_publish_a_selector(self):
        for unsafe in ["symlink", "writable", "lock"]:
            with self.subTest(unsafe=unsafe), runtime_fixture() as (root, _manifest):
                base = root / "user data/rode/codex"
                base.parent.mkdir(parents=True)
                base.parent.chmod(0o700)
                victim = root / "unrelated"
                victim.mkdir()
                if unsafe == "symlink":
                    base.symlink_to(victim, target_is_directory=True)
                else:
                    base.mkdir(mode=0o700)
                    if unsafe == "writable":
                        base.chmod(0o777)
                    else:
                        (base / ".install.lock").symlink_to(victim / "must-not-be-created")
                with self.assertRaises((ValueError, OSError)):
                    BUNDLER["install"]("x86_64")
                self.assertFalse((base / "manifest.json").exists())
                self.assertEqual(list(victim.iterdir()), [])
        with runtime_fixture() as (root, _manifest):
            with self.assertRaisesRegex(ValueError, "supports Linux"):
                BUNDLER["install"]("unsupported-fixture")
            self.assertFalse((root / "user data").exists())


class DebianPackage(unittest.TestCase):
    def test_existing_binary_overrides_require_skip_build(self):
        for flag in ["--binary", "--helper", "--stocks", "--quarto", "--teamtype"]:
            error = io.StringIO()
            with (
                self.subTest(flag=flag),
                patch.object(sys, "argv", ["build-deb.py", flag, "/existing/binary"]),
                contextlib.redirect_stderr(error),
                self.assertRaises(SystemExit) as failure,
            ):
                BUILDER["main"]()
            self.assertEqual(failure.exception.code, 2)
            self.assertIn("require --skip-build", error.getvalue())

    def test_incompatible_helper_is_rejected_before_package_assembly(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "README.md").write_text("editor")
            helper = root / "target/x86_64-unknown-linux-musl/release/rode-sessiond-standalone"
            helper.parent.mkdir(parents=True)
            helper.write_bytes(b"old helper")
            metadata = {
                "packages": [{"name": "rode", "version": "1.2.3"}],
                "target_directory": str(root / "target"),
            }

            def output(*command):
                return json.dumps(metadata) if "metadata" in command else "amd64"

            inspect_helper = Mock(side_effect=ValueError("incompatible helper"))
            collect_notices = Mock()
            assemble = Mock()
            with (
                patch.dict(
                    BUILDER["main"].__globals__,
                    ROOT=root,
                    output=output,
                    check_elf=lambda *_args, **_kwargs: None,
                    check_helper=inspect_helper,
                    notices=collect_notices,
                    write_package=assemble,
                ),
                patch.object(
                    sys, "argv", ["build-deb.py", "--skip-build", "--shlibs-depends", "libc6"]
                ),
                patch("shutil.which", return_value="/build-tool"),
            ):
                with self.assertRaisesRegex(ValueError, "incompatible helper"):
                    BUILDER["main"]()
            inspect_helper.assert_called_once_with(root / "target/release/rode", helper)
            collect_notices.assert_not_called()
            assemble.assert_not_called()
            self.assertFalse((root / "target/debian").exists())

    def test_editor_does_not_consult_codex_or_download_a_runtime(self):
        """The default build must assemble the editor even when no Codex manifest exists."""
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "README.md").write_text("editor")
            scope = BUILDER["main"].__globals__
            metadata = {
                "packages": [{"name": "rode", "version": "1.2.3"}],
                "target_directory": str(root / "target"),
            }
            helper = root / "target/x86_64-unknown-linux-musl/release/rode-sessiond-standalone"
            helper.parent.mkdir(parents=True)
            helper.write_bytes(b"static helper fixture")

            def check_elf(path, _architecture, static=False):
                if static:
                    self.assertEqual(path, helper)
                else:
                    self.assertIn(
                        path,
                        [
                            root / "target/release/rode",
                            root / "target/release/rode-stocks",
                            root / "target/release/rode-quarto",
                            root / "target/release/rode-teamtype",
                        ],
                    )

            def output(*command):
                if "metadata" in command:
                    return json.dumps(metadata)
                self.assertEqual(command, ("dpkg", "--print-architecture"))
                return "amd64"

            def write_package(
                _args,
                name,
                version,
                _architecture,
                _destination,
                files,
                _executables,
                _documents,
                **_fields,
            ):
                self.assertEqual((name, version), ("rode", "1.2.3-1"))
                self.assertFalse(any("codex" in name.lower() for name in files))
                self.assertEqual(files["usr/bin/rode-stocks"], root / "target/release/rode-stocks")
                self.assertEqual(files["usr/bin/rode-quarto"], root / "target/release/rode-quarto")
                return root / "rode.deb"

            with (
                patch.dict(
                    scope,
                    ROOT=root,
                    output=output,
                    check_elf=check_elf,
                    check_helper=lambda binary, helper: self.assertEqual(
                        (binary, helper),
                        (
                            root / "target/release/rode",
                            root
                            / "target/x86_64-unknown-linux-musl/release/rode-sessiond-standalone",
                        ),
                    ),
                    notices=lambda _binary: b"licenses",
                    write_package=write_package,
                ),
                patch.object(
                    sys,
                    "argv",
                    [
                        "build-deb.py",
                        "--skip-build",
                        "--shlibs-depends",
                        "libc6",
                    ],
                ),
                patch("shutil.which", return_value="/build-tool"),
                contextlib.redirect_stdout(io.StringIO()),
            ):
                BUILDER["main"]()

    def test_skip_build_does_not_silently_package_an_obsolete_helper_artifact(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            legacy = root / "target/x86_64-unknown-linux-musl/release/rode-sessiond"
            legacy.parent.mkdir(parents=True)
            legacy.write_bytes(b"stale pre-migration helper")
            metadata = {
                "packages": [{"name": "rode", "version": "1.2.3"}],
                "target_directory": str(root / "target"),
            }

            def output(*command):
                return json.dumps(metadata) if "metadata" in command else "amd64"

            with (
                patch.dict(BUILDER["main"].__globals__, ROOT=root, output=output),
                patch.object(
                    sys, "argv", ["build-deb.py", "--skip-build", "--shlibs-depends", "libc6"]
                ),
                patch("shutil.which", return_value="/build-tool"),
            ):
                with self.assertRaisesRegex(ValueError, "Run cargo xtask build-helper"):
                    BUILDER["main"]()
            self.assertEqual(legacy.read_bytes(), b"stale pre-migration helper")
            self.assertFalse((root / "target/debian").exists())


if __name__ == "__main__":
    unittest.main()
