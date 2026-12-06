#!/usr/bin/env python3
"""Owned UI lifecycle and diagnostics regressions; run on the private test display."""

import io
import json
import os
import runpy
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

from ui_fixture import capture_failure, native_session


class NotebookCleanupTests(unittest.TestCase):
    def setUp(self):
        # Load the scenario helpers without running its GUI entry point or
        # changing the caller's artifact environment.
        with patch.dict(os.environ):
            self.cleanup = runpy.run_path(str(Path(__file__).with_name("test-notebooks-ui.py")))[
                "stop_fixture_kernels"
            ]
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name).resolve()
        self.project = self.root / "project"
        self.project.mkdir()
        service = self.root / "service"
        service.mkdir()
        self.environment = {"RODE_SESSION_DIR": str(service)}
        self.owned = dict(id="owned", policy="policy", root=str(self.project))
        self.foreign = dict(id="foreign", policy="other", root=str(self.root / "other"))

    def test_end_races_require_fresh_confirmation_and_never_end_foreign_kernels(self):
        for code, removed in [(0, True), (1, True), (0, False), (1, False)]:
            with self.subTest(exit_code=code, removed=removed):
                discoveries = 0
                ended = []

                def rpc(command, **kwargs):
                    nonlocal discoveries
                    request = json.loads(kwargs["input"])
                    self.assertEqual(kwargs["env"], self.environment)
                    if request["action"] == "runtimes":
                        discoveries += 1
                        remaining = [self.foreign]
                        if discoveries == 1 or not removed:
                            remaining.append(self.owned)
                        return subprocess.CompletedProcess(
                            command,
                            0,
                            json.dumps(dict(kind="runtimes", data=remaining)).encode(),
                            b"",
                        )
                    self.assertEqual(request["action"], "end_runtime")
                    ended.append(request["id"])
                    return subprocess.CompletedProcess(
                        command,
                        code,
                        json.dumps(dict(kind="error", data="kernel already ended")).encode(),
                        b"service disconnected",
                    )

                with patch.object(subprocess, "run", side_effect=rpc):
                    if removed:
                        self.cleanup(self.environment, self.project)
                    else:
                        with self.assertRaises(AssertionError):
                            self.cleanup(self.environment, self.project)
                self.assertEqual(ended, ["owned"])
                self.assertGreaterEqual(discoveries, 2)

    def test_failed_discovery_preserves_the_cleanup_error(self):
        failure = subprocess.CompletedProcess([], 1, b"", b"fixture authentication failed")
        with patch.object(subprocess, "run", return_value=failure):
            with self.assertRaisesRegex(AssertionError, "fixture authentication failed"):
                self.cleanup(self.environment, self.project)


class SessionLifetimeTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.base = Path(self.directory.name)
        self.state = self.base / "state.json"
        self.state.write_text('{"pid":42}')
        self.environment = {"RODE_UI_TEST_STATE": str(self.state)}
        self.process = Mock(pid=42, returncode=0)
        self.process.poll.return_value = None
        self.ui = Mock(window=123)
        self.ui.process = self.process
        for name, value in [
            ("ARTIFACTS", self.base),
            ("subprocess.Popen", Mock(return_value=self.process)),
            ("wait_for_window", Mock(return_value=123)),
            ("project_ui", Mock(return_value=self.ui)),
            ("close_window", Mock()),
            ("stop_process", Mock()),
            ("screenshot", Mock()),
            ("sys.stderr", Mock()),
        ]:
            mock = patch("ui_fixture." + name, value)
            mock.start()
            self.addCleanup(mock.stop)
            setattr(self, name.rsplit(".", 1)[-1], value)

    def session(self):
        return native_session(["rode"], self.environment, self.base, "fixture")

    def test_startup_failure_keeps_diagnostics_and_reaps_the_spawned_process(self):
        self.project_ui.side_effect = AssertionError("project never ready")
        with self.assertRaisesRegex(AssertionError, "project never ready"):
            with self.session():
                self.fail("Unready process reached the scenario")
        self.assertEqual((self.base / "fixture-failure.json").read_bytes(), self.state.read_bytes())
        self.stop_process.assert_called_once_with(self.process)
        self.close_window.assert_not_called()

    def test_unmapped_startup_failure_keeps_logs_without_attempting_a_screenshot(self):
        self.wait_for_window.side_effect = AssertionError("window never mapped")
        with self.assertRaisesRegex(AssertionError, "window never mapped"):
            with self.session():
                self.fail("Unmapped process reached the scenario")
        self.screenshot.assert_not_called()
        self.project_ui.assert_not_called()
        self.stop_process.assert_called_once_with(self.process)
        report = json.loads((self.base / "fixture-failure-diagnostics.json").read_text())
        self.assertIn("skipped", report["screenshot"])

    def test_capture_failure_does_not_replace_the_original_assertion(self):
        self.screenshot.side_effect = RuntimeError("display vanished")
        with patch("ui_fixture.sys.stderr"):
            with self.assertRaisesRegex(AssertionError, "missing output"):
                with self.session():
                    raise AssertionError("missing output")
        self.close_window.assert_not_called()
        self.stop_process.assert_called_once_with(self.process)

    def test_missing_layout_does_not_prevent_the_screenshot_or_failure_manifest(self):
        self.state.unlink()
        with self.assertRaisesRegex(AssertionError, "missing output"):
            with self.session():
                raise AssertionError("missing output")
        self.screenshot.assert_called_once_with(123, "fixture-failure.png")
        report = json.loads((self.base / "fixture-failure-diagnostics.json").read_text())
        self.assertIn("error", report["files"][".json"])
        self.assertTrue(report["screenshot"]["path"].endswith("fixture-failure.png"))

    def test_failed_capture_keeps_other_evidence_and_reports_it_in_the_console(self):
        self.screenshot.side_effect = RuntimeError("display vanished")
        runtimes = [dict(id="owned", alive=False, status="Adapter exited")]
        broken_probe = Mock(side_effect=TimeoutError("Service request timed out"))
        with patch("ui_fixture.sys.stderr", new_callable=io.StringIO) as output:
            report = capture_failure(
                "fixture",
                self.process,
                123,
                files=((self.base, "-invalid.log"), (self.state, "-layout.json")),
                observations=(("runtimes", lambda: runtimes), ("unavailable", broken_probe)),
            )
        self.assertIn("Adapter exited", output.getvalue())
        self.assertIn("display vanished", output.getvalue())
        self.assertIn("Service request timed out", output.getvalue())
        self.assertEqual(report["observations"]["runtimes"]["value"], runtimes)
        self.assertEqual(report["screenshot"]["error"], "display vanished")
        self.assertEqual(
            (self.base / "fixture-failure-layout.json").read_bytes(), self.state.read_bytes()
        )
        self.assertEqual(
            json.loads((self.base / "fixture-failure-diagnostics.json").read_text()), report
        )

    def test_large_logs_keep_only_a_bounded_console_tail_and_retain_the_full_artifact(self):
        contents = "start\n" + "x" * (1024 * 1024) + "\nlast diagnostic: 日本語\n"
        log = self.base / "service.log"
        log.write_text(contents)
        with patch("ui_fixture.sys.stderr", new_callable=io.StringIO) as output:
            capture_failure("fixture", self.process, files=((log, "-service.log"),))
        self.assertLess(len(output.getvalue()), 20 * 1024)
        self.assertNotIn("start\n", output.getvalue())
        self.assertIn("last diagnostic: 日本語", output.getvalue())
        self.assertEqual((self.base / "fixture-failure-service.log").read_text(), contents)

    def test_interrupt_also_retains_diagnostics_and_cleans_up(self):
        with self.assertRaises(KeyboardInterrupt):
            with self.session():
                raise KeyboardInterrupt
        self.screenshot.assert_called_once_with(123, "fixture-failure.png")
        self.stop_process.assert_called_once_with(self.process)
        self.close_window.assert_not_called()

    def test_success_checks_normal_shutdown_once(self):
        with self.session() as ui:
            self.assertIs(ui, self.ui)
        self.close_window.assert_called_once_with(123, self.process)
        self.stop_process.assert_called_once_with(self.process)

    def test_scenario_that_closed_its_window_is_not_closed_again(self):
        with self.session():
            self.process.poll.return_value = 0
        self.close_window.assert_not_called()
        self.stop_process.assert_called_once_with(self.process)

    def test_abnormal_exit_cannot_pass_as_completed_scenario(self):
        with self.assertRaisesRegex(AssertionError, "RODE exited with 7"):
            with self.session():
                self.process.poll.return_value = 7
                self.process.returncode = 7
        self.close_window.assert_not_called()
        self.stop_process.assert_called_once_with(self.process)
        self.screenshot.assert_not_called()
        report = json.loads((self.base / "fixture-failure-diagnostics.json").read_text())
        self.assertEqual(report["exit_code"], 7)
        self.assertIn("skipped", report["screenshot"])


if __name__ == "__main__":
    unittest.main()
