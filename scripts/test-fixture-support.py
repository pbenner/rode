#!/usr/bin/env python3
"""Fixture portability and acknowledgement data checks without an X server."""

import contextlib
import io
import json
import os
import runpy
import select
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from fixture_events import FileChanges, release_gate
from fixture_support import (
    cleanup_fixture_agents,
    cleanup_fixture_mounts,
    decode_ron_string,
    fixture_artifacts,
    fixture_directory,
    fixture_environment,
    private_directory,
    read_preferences,
    temporary_root,
    write_python_launcher,
)


class FileFeedbackTests(unittest.TestCase):
    def test_release_gate_holds_ready_work_until_the_observer_releases_it(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "release"
            with release_gate(path) as release:
                child = subprocess.Popen(
                    [
                        sys.executable,
                        "-c",
                        "import sys\nprint('ready', flush=True)\nwith open(sys.argv[1], 'rb', buffering=0) as gate:\n assert gate.read(1) == b'!'\nprint('done')",
                        str(path),
                    ],
                    stdout=subprocess.PIPE,
                )
                try:
                    self.assertTrue(select.select([child.stdout], [], [], 5)[0])
                    self.assertEqual(child.stdout.readline(), b"ready\n")
                    self.assertIsNone(child.poll())
                    release.write(b"!")
                    output, _ = child.communicate(timeout=5)
                    self.assertEqual((child.returncode, output), (0, b"done\n"))
                finally:
                    if child.poll() is None:
                        child.kill()
                    child.wait(timeout=5)
            self.assertFalse(path.exists())

    def test_atomic_replacement_is_queued_before_wait_and_descriptors_are_closed(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "state.json"
            with FileChanges(path) as changes:
                self.assertIsNotNone(changes.file, "Linux fixture feedback must use notifications")
                descriptor = changes.file
                pending = path.with_suffix(".pending")
                pending.write_text('{"ready":true}')
                pending.replace(path)
                self.assertIn(descriptor, select.select([descriptor], [], [], 0)[0])
                changes.wait(1)
                self.assertEqual(json.loads(path.read_text()), {"ready": True})
                self.assertEqual(select.select([descriptor], [], [], 0)[0], [])
            with self.assertRaises(OSError):
                os.fstat(descriptor)

    def test_owned_child_exit_uses_notifications_when_available(self):
        with tempfile.TemporaryDirectory() as directory:
            child = subprocess.Popen(
                [sys.executable, "-c", "import sys; sys.stdin.buffer.read(1)"],
                stdin=subprocess.PIPE,
            )
            try:
                with FileChanges(Path(directory) / "state", child) as changes:
                    child.stdin.close()
                    child.wait(timeout=5)
                    if changes.process is not None:
                        self.assertIn(
                            changes.process, select.select([changes.process], [], [], 0)[0]
                        )
                        changes.wait(5)
                    else:
                        # A kernel or container may deny pidfds while file
                        # notifications remain usable. Exit checks stay bounded.
                        with patch(
                            "fixture_events.select.select", return_value=([], [], [])
                        ) as wait:
                            changes.wait(5)
                            self.assertLessEqual(wait.call_args.args[3], 0.25)
            finally:
                if child.poll() is None:
                    child.kill()
                child.wait(timeout=5)

    def test_denied_process_notifications_preserve_file_feedback(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "state"
            with (
                patch("fixture_events.os.pidfd_open", create=True, side_effect=PermissionError),
                FileChanges(path, SimpleNamespace(pid=os.getpid())) as changes,
            ):
                self.assertIsNone(changes.process)
                path.write_text("ready")
                self.assertIn(changes.file, select.select([changes.file], [], [], 0)[0])
                changes.wait(1)

    def test_unsupported_watch_retains_bounded_condition_checks(self):
        with (
            patch("fixture_events.ctypes.CDLL", side_effect=OSError("No notifications")),
            patch("fixture_events.select.select", return_value=([], [], [])) as wait,
            FileChanges("missing/state") as changes,
        ):
            changes.wait(20)
            wait.assert_called_once_with([], [], [], 0.05)

    def test_continuous_notifications_return_control_to_the_condition(self):
        # Model a producer that keeps the queue readable. Fail a drain loop
        # promptly, without a wall-clock assertion or an unbounded test hang.
        events = iter([b"event"] * 64)

        def produce(*_args):
            try:
                return next(events)
            except StopIteration:
                self.fail("Notification traffic prevented the condition from being checked")

        with tempfile.TemporaryDirectory() as directory:
            with FileChanges(Path(directory) / "state") as changes:
                with (
                    patch("fixture_events.select.select", return_value=([changes.file], [], [])),
                    patch("fixture_events.os.read", side_effect=produce),
                ):
                    changes.wait(1)


class FixtureSupportTests(unittest.TestCase):
    def test_backpressure_relay_reports_a_full_pipe_and_preserves_bytes_and_input(self):
        with tempfile.TemporaryDirectory() as directory:
            marker = Path(directory) / "blocked"
            payload = b"relay payload\n" * (1024 * 1024)
            relay = Path(__file__).resolve().parent.parent / "tests/fixtures/backpressure_relay.py"
            child = subprocess.Popen(
                [
                    sys.executable,
                    str(relay),
                    str(marker),
                    sys.executable,
                    "-c",
                    "import sys; sys.stdout.buffer.write(b'relay payload\\n' * (1024 * 1024)); "
                    "sys.stdout.buffer.flush(); sys.stdout.buffer.write(sys.stdin.buffer.readline())",
                ],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                start_new_session=True,
            )
            try:
                deadline = time.monotonic() + 10
                while not marker.exists():
                    self.assertIsNone(child.poll(), "Relay exited before its pipe filled")
                    self.assertLess(time.monotonic(), deadline, "No backpressure acknowledgement")
                    time.sleep(0.01)
                self.assertEqual(marker.read_text(), "blocked")
                output, errors = child.communicate(b"input survived\n", timeout=10)
                self.assertEqual((child.returncode, errors), (0, b""))
                self.assertEqual(output, payload + b"input survived\n")
            finally:
                if child.poll() is None:
                    os.killpg(child.pid, signal.SIGKILL)
                    child.communicate(timeout=5)

    def test_desktop_setup_failure_cleans_registered_services_and_keeps_original_error(self):
        scripts = Path(__file__).resolve().parent
        for cleanup_error in (None, RuntimeError("service cleanup failed")):
            with (
                self.subTest(cleanup_error=cleanup_error),
                tempfile.TemporaryDirectory() as directory,
            ):
                root = Path(directory)
                run = runpy.run_path(str(scripts / "test-desktop-lifetime-ui.py"))["run"]
                process = Mock(pid=42)
                process.poll.return_value = None
                cleanup = Mock(side_effect=cleanup_error)
                run.__globals__.update(
                    owned_display=lambda _: contextlib.nullcontext((Mock(), {})),
                    cleanup_fixture_agents=cleanup,
                )
                harness = SimpleNamespace(
                    ROOT=scripts.parent, BINARY=Path("/fixture/rode"), ARTIFACTS=root / "artifacts"
                )
                fixture = SimpleNamespace(
                    project_ui=Mock(side_effect=AssertionError("setup failed"))
                )
                with (
                    patch.dict(os.environ, RODE_TEST_TMPDIR=directory),
                    patch.dict(sys.modules, ui_harness=harness, ui_fixture=fixture),
                    patch("fixture_support.fixture_artifacts", return_value=root / "artifacts"),
                    patch("subprocess.Popen", return_value=process),
                    contextlib.redirect_stderr(io.StringIO()) as output,
                    self.assertRaisesRegex(AssertionError, "^setup failed$"),
                ):
                    run()
                process.kill.assert_called_once()
                process.wait.assert_called_once_with(timeout=5)
                cleanup.assert_called_once()
                base, environments, rpc = cleanup.call_args.args
                self.assertEqual(len(environments), 1)
                self.assertEqual(Path(environments[0]["RODE_SESSION_DIR"]), base / "off/runtime")
                self.assertTrue(callable(rpc))
                self.assertEqual(
                    "service cleanup failed" in output.getvalue(), cleanup_error is not None
                )

    def test_agent_cleanup_discovers_unrecorded_agents_and_acknowledges_exit(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            runtime = root / "incomplete" / "runtime"
            runtime.mkdir(parents=True)
            socket = runtime / "socket"
            socket.touch()
            environment = {"RODE_SESSION_DIR": str(runtime)}
            agents = [
                {"id": name, "policy": "private-policy", "alive": True}
                for name in ("not-yet-recorded", "another-agent")
            ]
            requests, ended = [], []
            shutdown = False
            polls = 0

            def rpc(env, request):
                nonlocal polls, shutdown
                self.assertIs(env, environment)
                requests.append(request)
                if request["action"] == "agents":
                    polls += 1
                    return agents if polls <= 2 else []
                if request["action"] == "end_agent":
                    ended.append(request["id"])
                    self.assertEqual(request["policy"], "private-policy")
                if request["action"] == "shutdown":
                    self.assertEqual(len(ended), 2)
                    shutdown = True

            def acknowledge(_):
                if shutdown:
                    socket.unlink()

            with patch("fixture_support.time.sleep", side_effect=acknowledge) as sleep:
                # No completed case/agent record is needed; duplicate environments are safe.
                cleanup_fixture_agents(root, [environment, environment.copy()], rpc)
            self.assertEqual(ended, ["not-yet-recorded", "another-agent"])
            self.assertEqual(requests[-1], {"action": "shutdown"})
            self.assertEqual(sleep.call_count, 2)
            self.assertFalse(socket.exists())

    def test_agent_cleanup_never_contacts_a_default_or_external_service(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            alias = root / "alias"
            alias.symlink_to(root.parent, target_is_directory=True)
            rpc = Mock()
            for environment in (
                {},
                {"RODE_SESSION_DIR": ""},
                {"RODE_SESSION_DIR": "relative/runtime"},
                {"RODE_SESSION_DIR": str(root)},
                {"RODE_SESSION_DIR": str(root / ".." / "unrelated")},
                {"RODE_SESSION_DIR": str(alias / "runtime")},
            ):
                with self.subTest(environment=environment), self.assertRaises(ValueError):
                    cleanup_fixture_agents(root, [environment], rpc)
            rpc.assert_not_called()

    def test_agent_cleanup_reports_failures_and_still_cleans_other_agents_and_services(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            environments = [
                {"RODE_SESSION_DIR": str(root / name)} for name in ("unreachable", "partial", "ok")
            ]
            requests = []
            inventory = 0

            def rpc(environment, request):
                nonlocal inventory
                name = Path(environment["RODE_SESSION_DIR"]).name
                action = request["action"]
                requests.append((name, request))
                if name == "unreachable":
                    raise OSError("authentication failed")
                if name == "partial" and action == "agents":
                    inventory += 1
                    return (
                        [{"id": name, "policy": "policy"} for name in ("failed", "good")]
                        if inventory == 1
                        else []
                    )
                if action == "end_agent" and request["id"] == "failed":
                    raise OSError("end failed")
                return []

            with self.assertRaises(RuntimeError) as failure:
                cleanup_fixture_agents(root, environments, rpc)
            self.assertIn("authentication failed", str(failure.exception))
            self.assertIn("end failed", str(failure.exception))
            self.assertIn(
                ("partial", {"action": "end_agent", "id": "good", "policy": "policy"}), requests
            )
            self.assertEqual(requests[-1], ("ok", {"action": "shutdown"}))

    def test_agent_cleanup_requires_agent_and_service_shutdown_acknowledgements(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            busy, stuck, ok = (root / name for name in ("busy", "stuck", "ok"))
            stuck.mkdir()
            (stuck / "socket").touch()
            requests = []

            def rpc(environment, request):
                path = Path(environment["RODE_SESSION_DIR"])
                requests.append((path, request))
                if path == busy and request["action"] == "agents":
                    return [{"id": "busy", "policy": "private", "alive": True}]
                return []

            with self.assertRaises(RuntimeError) as failure:
                cleanup_fixture_agents(
                    root,
                    [{"RODE_SESSION_DIR": str(path)} for path in (busy, stuck, ok)],
                    rpc,
                    timeout=0,
                )
            self.assertIn("agents did not exit", str(failure.exception))
            self.assertIn("service did not shut down", str(failure.exception))
            self.assertNotIn((busy, {"action": "shutdown"}), requests)
            self.assertEqual(requests[-1], (ok, {"action": "shutdown"}))

    def test_failed_directory_cleanup_preserves_the_scenario_error(self):
        with tempfile.TemporaryDirectory() as directory:
            with (
                patch.dict(os.environ, RODE_TEST_TMPDIR=directory),
                patch(
                    "fixture_support.tempfile.TemporaryDirectory._rmtree",
                    side_effect=OSError("disconnected mount"),
                ) as cleanup,
                patch("fixture_support.sys.stderr", new_callable=io.StringIO) as output,
            ):
                with self.assertRaisesRegex(AssertionError, "original scenario failure"):
                    with fixture_directory(prefix="cleanup-"):
                        raise AssertionError("original scenario failure")
                cleanup.assert_called_once()
                self.assertIn("disconnected mount", output.getvalue())
                self.assertIn(directory, output.getvalue())
                # A cleanup failure must still fail an otherwise successful scenario.
                with self.assertRaisesRegex(OSError, "disconnected mount"):
                    with fixture_directory(prefix="cleanup-"):
                        pass

    def test_mount_cleanup_detaches_only_declared_unambiguous_rode_shares(self):
        with tempfile.TemporaryDirectory(prefix="mounts ' λ ") as directory:
            root = Path(directory).resolve()
            ours, foreign, stacked = (root / name for name in ("ours \\", "foreign", "stacked"))
            tag = "rode-share-" + "a" * 32

            def entry(path, source=tag, kind="fuse.sshfs"):
                escaped = str(path).replace("\\", r"\134").replace(" ", r"\040")
                return f"1 0 0:1 / {escaped} rw - {kind} {source} rw\n"

            mounts = (
                entry(ours)
                + entry(foreign, source="another-share")
                + entry(stacked)
                + entry(stacked, kind="tmpfs")
                + entry(root / "not-declared")
            )
            with (
                patch("fixture_support.Path.read_text", return_value=mounts),
                patch("fixture_support.shutil.which", return_value="/fixture/fusermount3"),
                patch(
                    "fixture_support.subprocess.run",
                    return_value=subprocess.CompletedProcess([], 0),
                ) as unmount,
                patch("fixture_support.sys.stderr", new_callable=io.StringIO) as output,
            ):
                cleanup_fixture_mounts(root, [ours, foreign, stacked])
                unmount.assert_called_once_with(
                    ["/fixture/fusermount3", "-uz", "--", str(ours)],
                    capture_output=True,
                    text=True,
                    timeout=10,
                )
                self.assertIn(str(foreign), output.getvalue())
                self.assertIn(str(stacked), output.getvalue())
                unmount.side_effect = subprocess.TimeoutExpired("fusermount3", 10)
                cleanup_fixture_mounts(root, [ours])
                self.assertIn("timed out", output.getvalue())

    def test_mount_cleanup_rejects_the_fixture_root_and_outside_paths(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            with patch("fixture_support.subprocess.run") as unmount:
                for path in (root, root / ".." / "unrelated"):
                    with self.assertRaisesRegex(ValueError, "inside its private fixture"):
                        cleanup_fixture_mounts(root, [path])
                unmount.assert_not_called()

    def test_explicit_root_takes_precedence_and_resolves_aliases(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            chosen, ordinary = root / "chosen ' root", root / "ordinary"
            chosen.mkdir()
            ordinary.mkdir()
            alias = root / "alias"
            alias.symlink_to(chosen, target_is_directory=True)
            with patch.dict(os.environ, RODE_TEST_TMPDIR=str(alias), TMPDIR=str(ordinary)):
                with fixture_directory(prefix="fixture-") as base:
                    self.assertEqual(base.parent, chosen.resolve())
                    self.assertEqual(base.stat().st_mode & 0o777, 0o700)
            self.assertFalse(base.exists())

    def test_standard_temp_root_is_honored_and_invalid_overrides_do_not_fall_back(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with patch.dict(os.environ, RODE_TEST_TMPDIR="", TMPDIR=str(root)):
                with patch("fixture_support.tempfile.tempdir", None):
                    self.assertEqual(temporary_root(), root.resolve())
            with patch.dict(os.environ, RODE_TEST_TMPDIR=str(root / "missing")):
                with self.assertRaises(FileNotFoundError):
                    temporary_root()
            file = root / "file"
            file.touch()
            with patch.dict(os.environ, RODE_TEST_TMPDIR=str(file)):
                with self.assertRaises(NotADirectoryError):
                    temporary_root()

    def test_nested_and_external_artifact_paths_do_not_overwrite_other_failures(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            results = root / "results"
            sources = [
                root / "target/git-identity-ui/ssh",
                root / "target/execution-modes-ui/ssh",
                root / "external-one/ssh",
                root / "external-two/ssh",
            ]
            destinations = [fixture_artifacts(root, path, results) for path in sources]
            self.assertEqual(destinations[0], results / "ui/git-identity-ui/ssh")
            for index, destination in enumerate(destinations):
                destination.mkdir(parents=True, exist_ok=True)
                (destination / "failure.png").write_text(str(index))
            for index, destination in enumerate(destinations):
                self.assertEqual((destination / "failure.png").read_text(), str(index))
            self.assertEqual(fixture_artifacts(root, sources[0]), sources[0])

    def test_home_is_private_under_permissive_umasks_without_changing_the_parent(self):
        script = """
from pathlib import Path
from fixture_support import fixture_environment
import sys
env = fixture_environment(sys.argv[1])
home = Path(env['HOME'])
# Reproduce a dependency creating a nested font cache before RODE starts.
(home / '.cache/fontconfig').mkdir(parents=True)
assert home.stat().st_mode & 0o777 == 0o700
assert (home / '.cache').stat().st_mode & 0o777 == 0o700
"""
        for mask in (0o002, 0o022, 0o077):
            with tempfile.TemporaryDirectory() as directory:
                subprocess.run(
                    [sys.executable, "-c", script, directory],
                    cwd=Path(__file__).parent,
                    umask=mask,
                    check=True,
                )

    def test_existing_unsafe_or_symlinked_homes_are_rejected_not_repaired(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            home = base / "home"
            home.mkdir()
            home.chmod(0o775)
            with self.assertRaisesRegex(ValueError, "0700"):
                fixture_environment(base)
            self.assertEqual(home.stat().st_mode & 0o777, 0o775)
            home.rmdir()
            other = private_directory(base / "other")
            home.symlink_to(other, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "non-symlink"):
                fixture_environment(base)

    def test_existing_unsafe_or_redirected_home_caches_are_rejected_not_repaired(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            home = private_directory(base / "home")
            cache = home / ".cache"
            cache.mkdir(mode=0o775)
            cache.chmod(0o775)
            with self.assertRaisesRegex(ValueError, "0700"):
                fixture_environment(base)
            self.assertEqual(cache.stat().st_mode & 0o777, 0o775)
            cache.rmdir()
            target = private_directory(base / "other-cache")
            cache.symlink_to(target, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "non-symlink"):
                fixture_environment(base)
            self.assertEqual(list(target.iterdir()), [])

    def test_ron_storage_decodes_quoted_unicode_paths_before_the_nested_json(self):
        payload = {"project ' with spaces λ": {"path": 'backslash\\ and "quote"'}}
        inner = json.dumps(payload, ensure_ascii=False)
        outer = '"' + inner.replace("\\", "\\\\").replace('"', '\\"').replace("'", "\\'") + '"'
        with self.assertRaises(json.JSONDecodeError):
            json.loads(outer)
        self.assertEqual(json.loads(decode_ron_string(outer)), payload)
        self.assertEqual(decode_ron_string(r'"\u{3bb}\n\t\0\'"'), "λ\n\t\0'")

    def test_malformed_ron_escapes_are_not_hidden_as_pending_preferences(self):
        for literal in ("unquoted", r'"\q"', r'"\u{d800}"', r'"\u{110000}"', r'"\u{ff"'):
            with self.subTest(literal=literal), self.assertRaises(ValueError):
                decode_ron_string(literal)

    def test_preference_map_decodes_each_ron_layer_and_accepts_json_string_maps(self):
        nested = json.dumps(
            {"project ' λ": {"path": 'backslash\\ and "quote"'}}, ensure_ascii=False
        )
        values = {"font_size": "15", "project_preferences": nested}

        def ron_string(value):
            return json.dumps(value, ensure_ascii=False).replace("'", "\\'")

        ron = (
            "{\n"
            + "\n".join(f"{ron_string(key)}: {ron_string(value)}," for key, value in values.items())
            + "\n}"
        )
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "app.ron"
            self.assertEqual(read_preferences(path), {})
            for contents in (ron, json.dumps(values, ensure_ascii=False), "{}"):
                with self.subTest(contents=contents):
                    path.write_text(contents)
                    self.assertEqual(read_preferences(path), {} if contents == "{}" else values)

    def test_preference_map_rejects_malformed_entries_instead_of_waiting_forever(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "app.ron"
            for contents in (
                '{"key": 1}',
                '{"key": "value" "other": "value"}',
                '{"key": "one", "key": "two"}',
                '{"key": "value",}junk',
                r'{"key": "\q"}',
                "",
            ):
                with self.subTest(contents=contents), self.assertRaises(ValueError):
                    path.write_text(contents)
                    read_preferences(path)

    def test_canonical_paths_match_host_rows_when_the_temporary_parent_is_a_symlink(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            actual = root / "real parent ' with spaces"
            actual.mkdir()
            alias = root / "alias"
            alias.symlink_to(actual, target_is_directory=True)
            with (
                patch.dict(os.environ, RODE_TEST_TMPDIR=""),
                patch("fixture_support.tempfile.tempdir", str(alias)),
            ):
                with fixture_directory(prefix="project-") as base:
                    self.assertEqual(base.parent, actual.resolve())
                    self.assertEqual(base, base.resolve())
                    self.assertEqual(base.stat().st_mode & 0o777, 0o700)
            self.assertFalse(base.exists())

    def test_each_fixture_has_private_host_state_and_preserves_explicit_tools(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with patch.dict(
                os.environ, CODEX_HOME="ambient-agent-home", RODE_TEST_RUFF="chosen-tool"
            ):
                before = dict(os.environ)
                first, second = root / "first", root / "second"
                first.mkdir()
                second.mkdir()
                a, b = fixture_environment(first), fixture_environment(second)
                self.assertEqual(dict(os.environ), before)
                self.assertNotIn("CODEX_HOME", a)
                self.assertEqual(a["RODE_TEST_RUFF"], "chosen-tool")
                for name in ("HOME", "XDG_CACHE_HOME", "RODE_SESSION_DIR", "RODE_VAULT_DIR"):
                    self.assertTrue(Path(a[name]).is_relative_to(first))
                    self.assertNotEqual(a[name], b[name])

    def test_python_launchers_preserve_literal_paths_interpreters_and_arguments(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "fixture ' $(literal) with spaces"
            root.mkdir()
            interpreter = root / "python interpreter ' with spaces"
            interpreter.symlink_to(sys.executable)
            launcher = root / "fixture command"
            write_python_launcher(
                launcher,
                "import json,sys; print(json.dumps(sys.argv[1:]))\n",
                python=interpreter,
            )
            expected = ["literal ' \" $value", "two words", "λ"]
            output = subprocess.check_output([launcher, *expected], text=True, timeout=10)
            self.assertEqual(json.loads(output), expected)

    def test_explicit_environment_does_not_reintroduce_ambient_host_settings(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.dict(os.environ, RODE_TEST_SSH_CONFIG="ambient-config"):
                selected = {"PATH": os.environ["PATH"], "RODE_TEST_RUFF": "chosen-tool"}
                environment = fixture_environment(directory, environment=selected)
            self.assertNotIn("RODE_TEST_SSH_CONFIG", environment)
            self.assertEqual(environment["RODE_TEST_RUFF"], "chosen-tool")
            self.assertNotIn("HOME", selected)


if __name__ == "__main__":
    unittest.main()
