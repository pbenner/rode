#!/usr/bin/env python3
"""Regressions for CI selection, transferred binaries and bounded fixture execution."""

import io
import json
import os
import shlex
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import patch

import ci
import ci_jobs


class ProgressLog(io.StringIO):
    """Release a waiting fixture only after the expected progress is published."""

    def __init__(self, release, prefix, detail=""):
        super().__init__()
        self.release, self.prefix, self.detail = release, prefix, detail

    def write(self, text):
        count = super().write(text)
        if text.startswith(self.prefix) and self.detail in text:
            self.release.touch()
        return count


def awaiting_progress(release, message=""):
    """Keep a child alive until its parent acknowledges the progress notification."""
    return (
        "import time\nfrom pathlib import Path\n"
        f"release=Path({str(release)!r})\nprint({message!r},flush=True)\n"
        "deadline=time.monotonic()+5\n"
        "while not release.exists():\n"
        " assert time.monotonic()<deadline,'No progress acknowledgement'\n"
        " time.sleep(.005)\n"
    )


class RequiredChecksTests(unittest.TestCase):
    def results(self, extended=True):
        return {
            "plan": {
                "result": "success",
                "outputs": {"run-extended": "true" if extended else "false"},
            },
            "lint": {"result": "success"},
            "build": {"result": "success"},
            "fast-ui": {"result": "success"},
            "extended": {"result": "success" if extended else "skipped"},
        }

    def test_selected_extended_failures_and_cancellations_cannot_pass_the_gate(self):
        ci.required_checks(self.results())
        for job in self.results():
            for status in ("failure", "cancelled", "skipped", ""):
                with self.subTest(job=job, status=status):
                    results = self.results()
                    results[job]["result"] = status
                    with self.assertRaises(ValueError):
                        ci.required_checks(results)

    def test_only_explicitly_unselected_extended_suites_may_be_skipped(self):
        ci.required_checks(self.results(False))
        for selected in (None, "", "unknown"):
            results = self.results(False)
            results["plan"]["outputs"]["run-extended"] = selected
            with self.assertRaises(ValueError):
                ci.required_checks(results)
        for status in ("failure", "cancelled", ""):
            results = self.results(False)
            results["extended"]["result"] = status
            with self.assertRaises(ValueError):
                ci.required_checks(results)

    def test_missing_job_results_fail_closed(self):
        for extended in (False, True):
            for job in self.results():
                results = self.results(extended)
                del results[job]
                with self.subTest(job=job, extended=extended), self.assertRaises(ValueError):
                    ci.required_checks(results)


def process_exited(status):
    """Treat a zombie or vanished proc entry as exited, including races during read."""
    try:
        state = status.read_text().rsplit(") ", 1)[1].split()[0]
    except (FileNotFoundError, ProcessLookupError):
        return True
    return state == "Z"


class ProcessStateTests(unittest.TestCase):
    def test_exit_during_proc_read_is_treated_as_terminated(self):
        for error in (
            FileNotFoundError(2, "No such file"),
            ProcessLookupError(3, "No such process"),
        ):
            with self.subTest(error=type(error).__name__):
                with patch.object(Path, "read_text", side_effect=error):
                    self.assertTrue(process_exited(Path("/proc/123/stat")))

    def test_only_zombies_count_as_exited_when_proc_state_is_available(self):
        for state in ("R", "S", "D", "T", "Z"):
            with self.subTest(state=state):
                # The parenthesized command name may itself contain spaces and parentheses.
                status = f"123 (python worker (fixture)) {state} 1 123 123"
                with patch.object(Path, "read_text", return_value=status):
                    self.assertEqual(process_exited(Path("/proc/123/stat")), state == "Z")

    def test_unexpected_proc_read_errors_are_not_treated_as_successful_cleanup(self):
        with patch.object(Path, "read_text", side_effect=PermissionError(13, "Permission denied")):
            with self.assertRaises(PermissionError):
                process_exited(Path("/proc/123/stat"))


class ParallelJobsTests(unittest.TestCase):
    def test_independent_commands_overlap_and_keep_private_logs_and_main_thread_results(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            jobs = []
            for name, other in (("first", "second"), ("second", "first")):
                cwd = root / ("cwd-" + name)
                cwd.mkdir()
                source = (
                    "from pathlib import Path;import time,os;"
                    f"assert Path.cwd()==Path({str(cwd)!r});"
                    f"Path({str(root / name)!r}).write_text(os.environ['PRIVATE_VALUE']);"
                    "deadline=time.monotonic()+5\n"
                    f"while not Path({str(root / other)!r}).exists():\n"
                    " assert time.monotonic()<deadline,'Other job did not run concurrently'\n"
                    " time.sleep(.01)\n"
                    f"print({name!r})"
                )
                jobs.append(
                    ci_jobs.Job(
                        name,
                        [sys.executable, "-c", source],
                        dict(os.environ, PRIVATE_VALUE=name),
                        cwd=str(cwd),
                    )
                )
            callbacks = []

            def completed(result):
                self.assertIs(threading.current_thread(), threading.main_thread())
                callbacks.append(result.name)

            with patch.dict(os.environ, RODE_CI_RESULTS_DIR=directory):
                results = ci_jobs.run(jobs, 2, completed)
            self.assertEqual({r.exit_code for r in results}, {0})
            self.assertCountEqual(callbacks, ["first", "second"])
            for name in callbacks:
                self.assertEqual((root / name).read_text(), name)
                self.assertEqual((root / "commands" / (name + ".log")).read_text().strip(), name)

    def test_failure_does_not_cancel_other_jobs_or_hide_later_results(self):
        with tempfile.TemporaryDirectory() as directory:
            jobs = [
                ci_jobs.Job(
                    "failure", [sys.executable, "-c", "raise SystemExit(7)"], dict(os.environ)
                ),
                ci_jobs.Job("following", [sys.executable, "-c", "print('ran')"], dict(os.environ)),
            ]
            with patch.dict(os.environ, RODE_CI_RESULTS_DIR=directory):
                results = ci_jobs.run(jobs, 1)
            self.assertEqual(
                [(r.name, r.exit_code) for r in results], [("failure", 7), ("following", 0)]
            )

    def test_long_jobs_report_active_target_names_and_elapsed_time(self):
        with tempfile.TemporaryDirectory() as directory:
            release = Path(directory) / "progress-received"
            job = ci_jobs.Job(
                "blocked-target",
                [sys.executable, "-c", awaiting_progress(release)],
                dict(os.environ),
            )
            console = ProgressLog(release, "Active jobs: blocked-target (")
            with (
                patch.dict(os.environ, RODE_CI_RESULTS_DIR=directory),
                patch.object(ci_jobs, "PROGRESS_INTERVAL", 0.02),
                patch("sys.stdout", console),
            ):
                results = ci_jobs.run([job], 1)
            self.assertEqual(results[0].exit_code, 0)
            self.assertIn("Active jobs: blocked-target (", console.getvalue())

    def test_invalid_limits_and_colliding_reports_start_no_commands(self):
        job = ci_jobs.Job("same", [sys.executable, "-c", "pass"], {})
        with patch.object(ci, "measure") as measure:
            for limit in (0, 65):
                with self.assertRaises(ValueError):
                    ci_jobs.run([job], limit)
            with self.assertRaises(ValueError):
                ci_jobs.run([job, job], 2)
            measure.assert_not_called()

    def test_sigterm_cancels_active_process_groups_and_never_launches_pending_jobs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            commands = []
            for index in range(3):
                source = (
                    "import subprocess,sys,time;from pathlib import Path;"
                    "p=subprocess.Popen([sys.executable,'-c','import time;time.sleep(60)']);"
                    f"Path({str(root / str(index))!r}).write_text(str(p.pid));time.sleep(60)"
                )
                commands.append([sys.executable, "-c", source])
            code = (
                f"import sys,os;sys.path.insert(0,{str(ci.ROOT / 'scripts')!r});import ci_jobs;"
                f"jobs=[ci_jobs.Job(str(i),c,dict(os.environ)) for i,c in enumerate({commands!r})];"
                "ci_jobs.run(jobs,2)"
            )
            env = dict(os.environ, RODE_CI_RESULTS_DIR=directory)
            process = subprocess.Popen(
                [sys.executable, "-c", code], env=env, stdout=subprocess.DEVNULL
            )
            independent = subprocess.Popen([sys.executable, "-c", "import time;time.sleep(60)"])
            try:
                deadline = time.monotonic() + 5
                while not all((root / str(i)).exists() for i in range(2)):
                    self.assertIsNone(process.poll())
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(0.01)
                grandchildren = [int((root / str(i)).read_text()) for i in range(2)]
                process.send_signal(signal.SIGTERM)
                self.assertEqual(process.wait(timeout=10), 130)
                self.assertFalse((root / "2").exists())
                for pid in grandchildren:
                    self.assertTrue(process_exited(Path(f"/proc/{pid}/stat")))
                self.assertIsNone(independent.poll())
                for index in range(2):
                    record = json.loads((root / f"commands/{index}.json").read_text())
                    self.assertEqual(record["status"], "interrupted")
            finally:
                for child in (process, independent):
                    if child.poll() is None:
                        child.kill()
                    child.wait(timeout=5)


class SelectionTests(unittest.TestCase):
    def test_runtime_lane_keeps_the_complete_transport_bundle_for_optional_tool_branches(self):
        transports = [
            overrides
            for _, overrides, _ in ci.SUITES["runtimes"]
            if overrides.get("RODE_SSH_RUN_TRANSPORT") == "1"
        ]
        self.assertEqual(len(transports), 1)
        self.assertTrue(all(not env.get("RODE_SSH_TEST_FILTER") for env in transports))

    def test_docs_keep_the_fast_lane_without_expensive_viewers(self):
        self.assertEqual(ci.extended_suites(["README.md", "docs/editing.md"]), [])

    def test_shared_changes_and_full_runs_keep_all_extended_coverage(self):
        for path in [
            "src/app.rs",
            "crates/rode-session/src/lib.rs",
            "Cargo.lock",
            "tests/pdf.rs",
            "mise.toml",
            "mise.lock",
            "rust-toolchain.toml",
            "xtask/src/helper.rs",
            ".cargo/config.toml",
        ]:
            self.assertEqual(ci.extended_suites([path]), ci.EXTENDED)
        self.assertEqual(ci.extended_suites([], full=True), ci.EXTENDED)
        self.assertEqual(ci.extended_suites(["scripts/test-new-ui.py"]), ci.EXTENDED)

    def test_viewer_harness_changes_select_both_local_and_remote_cases(self):
        self.assertEqual(
            ci.extended_suites(["scripts/test-markdown-ui.py"]), ["documents", "remote"]
        )
        self.assertEqual(ci.extended_suites(["scripts/test-notebooks-ui.py"]), ["runtimes"])

    def test_markdown_requires_normal_and_batched_input_locally_and_over_ssh(self):
        for suite, host in (("documents", "local"), ("remote-documents", "ssh")):
            with self.subTest(suite=suite):
                modes = [
                    (overrides.get("RODE_MARKDOWN_UI_CASE"), overrides.get("RODE_TEST_SLOW_UI"))
                    for command, overrides, _ in ci.SUITES[suite]
                    if "scripts/test-markdown-ui.py" in command
                ]
                self.assertCountEqual(modes, [(host, "0"), (host, "1")])

    def test_all_previous_workflow_cases_remain_reachable(self):
        required = {
            "workspace",
            "navigation",
            "explorer",
            "environment",
            "mise",
            "debugger",
            "terminal-keys",
            "sessions",
            "slurm",
            "slurm-notebooks",
            "binary",
            "large-files",
            "notebooks",
            "layout",
            "scale",
            "languages",
            "syntax-themes",
            "agent",
            "agent-queue",
            "agent-attachments",
            "agent-persistence",
            "agent-history",
            "agent-install",
            "multiprocess",
            "project",
            "workbench",
            "images",
            "markdown",
            "pdf",
            "marp",
            "latex",
            "vaults",
        }
        scripts = {
            argument
            for entries in ci.SUITES.values()
            for command, _, _ in entries
            for argument in command
            if argument.startswith("scripts/") and argument.endswith(".py")
        }
        for name in required:
            self.assertIn(f"scripts/test-{name}-ui.py", scripts)
        for script in scripts:
            self.assertTrue((ci.ROOT / script).is_file(), script)

    def test_execution_modes_cover_required_enforcement_and_forced_ssh_fallback(self):
        script = "scripts/test-execution-modes-ui.py"
        self.assertTrue(
            any(
                script in command and overrides.get("RODE_TEST_REQUIRE_SANDBOX") == "1"
                for command, overrides, _ in ci.SUITES["sandbox"]
            )
        )
        self.assertTrue(
            any(
                script in command
                and "scripts/test-ssh.sh" in command
                and overrides.get("RODE_SSH_TEST_NO_BWRAP") == "1"
                and overrides.get("RODE_EXECUTION_UI_REMOTE") == "1"
                and overrides.get("RODE_SSH_RUN_TRANSPORT") == "0"
                for command, overrides, _ in ci.SUITES["ssh"]
            )
        )


class RunnerTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="rode-ci-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.summary = self.root / "summary.md"
        root = patch.object(ci, "ROOT", self.root)
        environment = patch.dict(
            os.environ,
            GITHUB_STEP_SUMMARY=str(self.summary),
            RODE_CI_RESULTS_DIR=str(self.root / "target/ci-results"),
        )
        root.start()
        environment.start()
        self.addCleanup(root.stop)
        self.addCleanup(environment.stop)

    def record(self):
        return json.loads((self.root / "target/ci-results/commands/timings.jsonl").read_text())

    def test_failed_command_preserves_exit_status_log_and_summary(self):
        with self.assertRaises(SystemExit) as error:
            ci.measure("failure", [sys.executable, "-c", "print('diagnostic');exit(7)"])
        self.assertEqual(error.exception.code, 7)
        self.assertEqual(self.record()["status"], "failed")
        self.assertEqual(self.record()["exit_code"], 7)
        self.assertEqual(self.record()["timeout_seconds"], 300)
        self.assertIn(
            "diagnostic", (self.root / "target/ci-results/commands/failure.log").read_text()
        )
        self.assertIn("failed", self.summary.read_text())
        self.assertIn("failure.json", self.summary.read_text())
        self.assertIn("Run from the repository root", self.summary.read_text())

    def test_context_preserves_literal_arguments_and_excludes_unlisted_environment(self):
        literal = "literal argument '$HOME' $(false)\nsecond line"
        command = [
            sys.executable,
            "-c",
            f"import sys;assert sys.argv[1] == {literal!r}",
            literal,
        ]
        environment = dict(os.environ, RODE_TEST_REQUIRE_SANDBOX="1", GITHUB_TOKEN="fixture-secret")
        ci.measure("context", command, env=environment, timeout=4)
        context = json.loads((self.root / "target/ci-results/commands/context.json").read_text())
        self.assertEqual(context, self.record())
        self.assertEqual(shlex.split(context["invocation"]), command)
        self.assertEqual(context["exit_code"], 0)
        self.assertEqual(context["timeout_seconds"], 4)
        self.assertEqual(context["cwd"], str(self.root))
        self.assertEqual(context["environment"]["RODE_TEST_REQUIRE_SANDBOX"], "1")
        self.assertNotIn("GITHUB_TOKEN", context["environment"])
        self.assertNotIn("fixture-secret", json.dumps(context))
        self.assertNotIn("fixture-secret", self.summary.read_text())

    def test_missing_executable_also_has_a_diagnostic_and_failed_timing(self):
        with self.assertRaises(SystemExit) as error:
            ci.measure("missing", [str(self.root / "missing-executable")])
        self.assertEqual(error.exception.code, 127)
        self.assertEqual(self.record()["status"], "failed")
        self.assertIn(
            "Could not start", (self.root / "target/ci-results/commands/missing.log").read_text()
        )

    def test_verbose_failure_keeps_the_assertion_and_tail_in_console_output(self):
        command = [
            sys.executable,
            "-c",
            "print('original assertion');print('daemon chatter\\n'*6000);print('final diagnostic');exit(1)",
        ]
        console = io.StringIO()
        with patch("sys.stdout", console), self.assertRaises(SystemExit):
            ci.measure("verbose", command)
        self.assertIn("original assertion", console.getvalue())
        self.assertIn("final diagnostic", console.getvalue())
        self.assertIn("middle omitted", console.getvalue())
        self.assertLess(len(console.getvalue()), 25000)
        log = (self.root / "target/ci-results/commands/verbose.log").read_text()
        self.assertEqual(log.count("daemon chatter"), 6000)

    def test_rust_failure_in_the_omitted_middle_remains_visible(self):
        failure = (
            "failures:\n\n---- compact_layout stdout ----\n"
            "thread 'compact_layout' panicked at src/app/workbench/tests.rs:204:25:\n"
            "panel overflows at fractional zoom\n\n"
            "failures:\n    compact_layout\n\n"
            "test result: FAILED. 425 passed; 1 failed\n"
        )
        source = "passing test output\n" * 2000 + failure + "later binaries passed\n" * 2000
        transcript = self.root / "transcript.log"
        transcript.write_text(source)
        console = io.StringIO()
        with patch("sys.stdout", console), self.assertRaises(SystemExit) as error:
            ci.measure(
                "rust",
                [
                    sys.executable,
                    "-c",
                    "import sys;print(open(sys.argv[1]).read(),end='');sys.exit(101)",
                    str(transcript),
                ],
            )
        self.assertEqual(error.exception.code, 101)
        self.assertIn("thread 'compact_layout' panicked at", console.getvalue())
        self.assertIn("panel overflows at fractional zoom", console.getvalue())
        self.assertIn("CI FAILURE: rust; failed; exit 101", console.getvalue())
        self.assertLess(
            console.getvalue().index("panel overflows at fractional zoom"),
            console.getvalue().index("passing test output"),
        )
        self.assertIn("middle omitted", console.getvalue())
        self.assertLess(len(console.getvalue()), 37000)
        self.assertEqual((self.root / "target/ci-results/commands/rust.log").read_text(), source)

    def test_rust_failure_excerpt_is_bounded(self):
        transcript = self.root / "transcript.log"
        transcript.write_text("failures:\n" + "large assertion detail\n" * 5000)
        output = ci.failure_output(transcript)
        self.assertLess(len(output), 12100)
        self.assertIn(b"further failure details", output)

    def test_nested_crashed_target_is_reported_before_discovery_output(self):
        driver = self.root / "nested.py"
        crash = "import os,signal;os.kill(os.getpid(),signal.SIGKILL)"
        passing = "print('passing output\\n'*2000)"
        driver.write_text(
            "import os,sys\n"
            f"sys.path.insert(0,{str(Path(ci.__file__).parent)!r})\n"
            "import ci_jobs\n"
            "print('Cargo discovery output\\n'*2000,flush=True)\n"
            "jobs=[\n"
            f" ci_jobs.Job('04-background_agents',[sys.executable,'-c',{crash!r}],dict(os.environ)),\n"
            f" ci_jobs.Job('following',[sys.executable,'-c',{passing!r}],dict(os.environ))]\n"
            "results=ci_jobs.run(jobs,1)\n"
            "sys.exit(any(result.exit_code for result in results))\n"
        )
        console = io.StringIO()
        with patch("sys.stdout", console), self.assertRaises(SystemExit) as error:
            ci.measure("rust-tests", [sys.executable, str(driver)])
        self.assertEqual(error.exception.code, 1)
        failure = "CI FAILURE: 04-background_agents; failed; exit -9"
        self.assertIn(failure, console.getvalue()[:1500])
        self.assertLess(
            console.getvalue().index(failure), console.getvalue().index("Cargo discovery output")
        )
        self.assertIn("following: passed", console.getvalue())
        raw = (self.root / "target/ci-results/commands/rust-tests.log").read_text()
        self.assertEqual(raw.count("Cargo discovery output"), 2000)

    def test_failure_excerpt_includes_aborted_panics_and_python_tracebacks(self):
        for diagnostic in (
            "thread 'lease' panicked at tests/background_agents.rs:315:21:\nlease did not expire\n",
            "Traceback (most recent call last):\n  File 'test.py', line 3\nAssertionError: missing control\n",
        ):
            with self.subTest(diagnostic=diagnostic):
                transcript = self.root / "transcript.log"
                transcript.write_text("discovery output\n" * 2000 + diagnostic)
                self.assertIn(diagnostic.encode(), ci.failure_output(transcript))

    def test_chained_capture_errors_surface_the_failed_condition_before_the_stacks(self):
        transcript = self.root / "transcript.log"
        failure = "AssertionError: Navigating to the details page did not paint its contents"
        traceback = (
            "Traceback (most recent call last):\n"
            + "  File 'capture.py', line 1, in capture\n" * 50
            + "subprocess.TimeoutExpired: import timed out\n\n"
            + "The above exception was the direct cause of the following exception:\n\n"
            + "Traceback (most recent call last):\n  File 'test-html-ui.py', line 356\n"
            + failure
            + "\n"
        )
        transcript.write_text(traceback * 2)
        output = ci.failure_output(transcript).decode()
        self.assertIn(failure, output[:1000])
        self.assertLess(output.index(failure), output.index("Traceback (most recent call last):"))
        self.assertEqual(output.count("Python failure: " + failure), 1)

    def test_truncated_exception_summaries_keep_the_traceback_on_a_separate_line(self):
        transcript = self.root / "transcript.log"
        heading = "Traceback (most recent call last):"
        transcript.write_text(
            heading + "\n  File 'test.py', line 1\nAssertionError: " + "details " * 200 + "\n"
        )
        output = ci.failure_output(transcript, limit=1200).decode()
        self.assertIn("\n" + heading, output)
        self.assertIn("Python failure: AssertionError:", output)
        self.assertIn("further failure details", output)
        self.assertLess(len(output), 1300)

    def test_failure_excerpt_prioritizes_assertions_and_deduplicates_nested_headlines(self):
        headline = "CI FAILURE: background_agents; failed; exit 101; log: child.log\n"
        diagnostic = (
            "thread 'lease' panicked at tests/background_agents.rs:315:21:\n"
            "assertion `left == right` failed\n  left: 1\n right: 0\n"
        )
        transcript = self.root / "transcript.log"
        transcript.write_text(
            "failures:\n---- lease stdout ----\n"
            + "captured stdout\n" * 2000
            + diagnostic
            + "test result: FAILED. 1 failed\n"
            + headline * 2
            + diagnostic
            + "test lease ... FAILED\n"
            + "CI FAILURE: another; timeout; exit 124; log: another.log\n"
        )
        output = ci.failure_output(transcript).decode()
        self.assertTrue(output.startswith(headline))
        self.assertIn("CI FAILURE: another; timeout; exit 124", output)
        self.assertIn(diagnostic, output)
        self.assertEqual(output.count(headline), 1)
        self.assertEqual(output.count(diagnostic), 1)
        self.assertNotIn("captured stdout", output)

    def test_distinct_failures_with_the_same_heading_remain_visible(self):
        for heading in (
            "Traceback (most recent call last):\n  File 'test.py', line 3\n",
            "thread 'lease' panicked at tests/background_agents.rs:315:21:\n",
        ):
            with self.subTest(heading=heading):
                first = heading + "AssertionError: first failure\n"
                second = heading + "AssertionError: second failure\n"
                transcript = self.root / "transcript.log"
                transcript.write_text(
                    first
                    + "test first ... FAILED\n"
                    + second
                    + "test second ... FAILED\n"
                    + first
                    + "test first ... FAILED\n"
                )
                output = ci.failure_output(transcript).decode()
                self.assertEqual(output.count(first), 1)
                self.assertEqual(output.count(second), 1)

    def test_panic_message_starting_with_test_is_not_a_test_result(self):
        diagnostic = (
            "thread 'lease' panicked at tests/background_agents.rs:315:21:\n"
            "test process did not release its lease\n"
        )
        transcript = self.root / "transcript.log"
        transcript.write_text(diagnostic + "test lease ... FAILED\n")
        self.assertIn(diagnostic.encode(), ci.failure_output(transcript))

    def test_libtest_failure_excerpt_also_flattens_nested_groups(self):
        child = (
            "failures:\n---- lease stdout ----\n"
            "::group::captured helper\nlease did not expire\n::endgroup::\n"
            "test result: FAILED. 1 failed\n"
        )
        console = io.StringIO()
        with patch("sys.stdout", console), self.assertRaises(SystemExit):
            ci.measure("nested", [sys.executable, "-c", f"print({child!r}, end='');exit(1)"])
        lines = console.getvalue().splitlines()
        self.assertEqual(sum(line.startswith("::group::") for line in lines), 1)
        self.assertEqual(sum(line == "::endgroup::" for line in lines), 1)
        self.assertEqual((self.root / "target/ci-results/commands/nested.log").read_text(), child)

    def test_failure_headlines_and_diagnostics_share_a_bounded_budget(self):
        transcript = self.root / "transcript.log"
        transcript.write_text(
            "".join(
                f"CI FAILURE: target-{i}; failed; exit 1; log: target.log\n" for i in range(1000)
            )
            + "thread 'lease' panicked at tests/background_agents.rs:315:21:\n"
            + "assertion detail\n" * 2000
        )
        output = ci.failure_output(transcript)
        self.assertLess(len(output), 12100)
        self.assertIn(b"thread 'lease' panicked at", output)
        self.assertIn(b"further failure details", output)

    def test_nested_suite_failure_keeps_one_console_group_and_the_full_raw_log(self):
        child = "::group::child UI test\nTraceback: KeyError: 'git_sandbox'\n::endgroup::\n"
        console = io.StringIO()
        with patch("sys.stdout", console), self.assertRaises(SystemExit) as error:
            ci.measure("nested", [sys.executable, "-c", f"print({child!r}, end='');exit(1)"])
        self.assertEqual(error.exception.code, 1)
        # The command's title quotes its literal source, so inspect group markers
        # at line starts and the replayed diagnostic beneath that title.
        lines = console.getvalue().splitlines()
        self.assertEqual(sum(line.startswith("::group::") for line in lines), 1)
        self.assertEqual(sum(line == "::endgroup::" for line in lines), 1)
        self.assertIn("child UI test", lines)
        self.assertIn("Traceback: KeyError: 'git_sandbox'", lines)
        self.assertEqual((self.root / "target/ci-results/commands/nested.log").read_text(), child)

    def test_timeout_terminates_descendants_as_well_as_the_test_driver(self):
        child_pid = self.root / "child.pid"
        source = (
            "import subprocess,sys,time\nfrom pathlib import Path\n"
            "child=subprocess.Popen([sys.executable,'-c',"
            "'import signal,time;signal.signal(signal.SIGTERM,signal.SIG_IGN);time.sleep(60)'])\n"
            f"Path({str(child_pid)!r}).write_text(str(child.pid))\ntime.sleep(60)\n"
        )
        console = io.StringIO()
        with patch("sys.stdout", console), self.assertRaises(SystemExit) as error:
            ci.measure("timeout", [sys.executable, "-c", source], timeout=0.5)
        self.assertEqual(error.exception.code, 124)
        self.assertIn("CI FAILURE: timeout; timeout; exit 124", console.getvalue())
        self.assertEqual(self.record()["status"], "timeout")
        self.assertEqual(self.record()["exit_code"], 124)
        self.assertEqual(self.record()["timeout_seconds"], 0.5)
        pid = child_pid.read_text()
        snapshot = json.loads(
            (self.root / "target/ci-results/commands/timeout-processes.json").read_text()
        )
        self.assertIn(int(pid), [p["pid"] for p in snapshot["processes"]])
        self.assertTrue(all("wait_channel" in p for p in snapshot["processes"]))
        status = Path(f"/proc/{pid}/stat")
        deadline = time.monotonic() + 1
        while not process_exited(status):
            self.assertLess(time.monotonic(), deadline, "Timed-out descendant survived")
            time.sleep(0.01)

    def test_long_commands_report_progress_before_they_finish(self):
        release = self.root / "progress-received"
        console = ProgressLog(release, "progress: still running", "discovery started")
        source = awaiting_progress(release, "rust-tests [fixture]: discovery started")
        with patch.object(ci, "PROGRESS_INTERVAL", 0.02), patch("sys.stdout", console):
            ci.measure("progress", [sys.executable, "-c", source], timeout=5)
        heartbeat = [line for line in console.getvalue().splitlines() if "still running" in line]
        self.assertTrue(any("discovery started" in line for line in heartbeat))
        self.assertEqual(self.record()["status"], "passed")

    def test_progress_does_not_echo_arbitrary_output_and_reused_labels_remove_old_snapshots(self):
        logfile = self.root / "log"
        logfile.write_text("argument-secret\nenvironment-secret\n")
        self.assertEqual(ci.last_progress(logfile), "")
        self.assertEqual(ci.last_progress(self.root / "absent-log"), "")
        snapshot = self.root / "target/ci-results/commands/reused-processes.json"
        snapshot.parent.mkdir(parents=True)
        snapshot.write_text("old snapshot")
        ci.measure("reused", [sys.executable, "-c", "pass"])
        self.assertFalse(snapshot.exists())

    def test_process_snapshot_includes_nested_sessions_but_no_arguments_or_environment(self):
        proc = self.root / "proc"
        proc.mkdir()
        # Kernel comm fields may contain spaces and parentheses. Children in a
        # separate session still belong to the timed command's process tree.
        for pid, parent, session in [(12, 1, 12), (13, 12, 13), (14, 13, 13), (99, 1, 99)]:
            directory = proc / str(pid)
            directory.mkdir()
            fields = ["S", str(parent), str(session), str(session)] + ["0"] * 16
            fields[11], fields[12], fields[17] = "10", "20", "3"
            (directory / "stat").write_text(f"{pid} (worker (test)) " + " ".join(fields))
            (directory / "wchan").write_text("pipe_read\n")
            (directory / "cmdline").write_text("argument-secret")
            (directory / "environ").write_text("environment-secret")
        (proc / "15").mkdir()  # Exited between enumerating proc and reading stat.
        records = ci.process_snapshot(12, proc)
        self.assertEqual([p["pid"] for p in records], [12, 13, 14])
        self.assertEqual(records[0]["name"], "worker (test)")
        self.assertEqual(records[0]["cpu_ticks"], 30)
        self.assertEqual(records[0]["threads"], 3)
        self.assertEqual(records[0]["wait_channel"], "pipe_read")
        self.assertNotIn("secret", json.dumps(records))
        self.assertEqual(ci.process_snapshot(12, self.root / "unavailable-proc"), [])

    def test_termination_records_interruption_and_reaps_the_owned_command(self):
        child_pid = self.root / "interrupted.pid"
        code = (
            "import os,time;from pathlib import Path;destination=Path("
            + repr(str(child_pid))
            + ");pending=destination.with_suffix('.pending');"
            "pending.write_text(str(os.getpid()));pending.replace(destination);time.sleep(60)"
        )
        driver = (
            "import sys;from pathlib import Path;sys.path.insert(0,"
            + repr(str(Path(ci.__file__).parent))
            + ");import ci;ci.ROOT=Path("
            + repr(str(self.root))
            + ");ci.measure('interrupted',"
            + repr([sys.executable, "-c", code])
            + ")"
        )
        process = subprocess.Popen([sys.executable, "-c", driver], stdout=subprocess.DEVNULL)
        try:
            deadline = time.monotonic() + 5
            while not child_pid.exists():
                self.assertIsNone(process.poll())
                self.assertLess(time.monotonic(), deadline)
                time.sleep(0.01)
            process.terminate()
            self.assertEqual(process.wait(timeout=8), 130)
            self.assertEqual(self.record()["status"], "interrupted")
            self.assertTrue(process_exited(Path(f"/proc/{child_pid.read_text()}/stat")))
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()

    def test_bundle_uses_cargo_paths_and_retains_executable_modes(self):
        build = self.root / "target/ci"
        build.mkdir(parents=True)
        for name in ["rode", "rode-sessiond", "rode-stocks", "rode-quarto", "rode-teamtype"]:
            (build / name).write_text(name)
            (build / name).chmod(0o755)
        helper = self.root / "target/release/rode-sessiond-static"
        helper.parent.mkdir()
        helper.write_text("static helper")
        helper.chmod(0o755)
        ruff = self.root / "target/test-tools/bin/ruff"
        ruff.parent.mkdir(parents=True)
        ruff.write_text("pinned ruff")
        ruff.chmod(0o755)
        records = []
        for name in ci.TEST_BINARIES:
            executable = self.root / f"compiled-{name}-hash"
            executable.write_text(name)
            executable.chmod(0o755)
            records.append(dict(target=dict(name=name, kind=["test"]), executable=str(executable)))
        (self.root / "target/ci-test-binaries.json").write_text(
            "\n".join(json.dumps(record) for record in records)
        )
        ci.bundle()
        with tarfile.open(self.root / "target/ci-bundle.tar.gz") as archive:
            self.assertEqual(
                archive.extractfile("target/ci/rode-sessiond-static").read(), b"static helper"
            )
            self.assertEqual(archive.getmember("target/ci/tests/ssh_roundtrip").mode, 0o755)
            self.assertEqual(archive.extractfile("target/ci/rode").read(), b"rode")
            self.assertEqual(archive.extractfile("target/ci/rode-stocks").read(), b"rode-stocks")
            self.assertEqual(archive.getmember("target/ci/rode-stocks").mode, 0o755)
            self.assertEqual(archive.extractfile("target/ci/rode-quarto").read(), b"rode-quarto")
            self.assertEqual(archive.getmember("target/ci/rode-quarto").mode, 0o755)
            self.assertEqual(
                archive.extractfile("target/ci/rode-teamtype").read(), b"rode-teamtype"
            )
            self.assertEqual(archive.getmember("target/ci/rode-teamtype").mode, 0o755)
            self.assertEqual(archive.extractfile("target/ci/tools/ruff").read(), b"pinned ruff")
            self.assertEqual(archive.getmember("target/ci/tools/ruff").mode, 0o755)

    def test_workspace_requires_the_transferred_stocks_provider_before_running_cases(self):
        for name in ["rode", "rode-sessiond-static", "rode-stocks", "rode-quarto", "rode-teamtype"]:
            path = self.root / "target/ci" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("fixture")
            path.chmod(0o755)
        with patch.dict(os.environ, {}, clear=True), patch.object(ci, "measure") as run:
            ci.run_suite("workspace")
            self.assertTrue(run.called)
            run.reset_mock()
            (self.root / "target/ci/rode-stocks").unlink()
            with self.assertRaisesRegex(SystemExit, "Stocks provider"):
                ci.run_suite("workspace")
            run.assert_not_called()

    def test_runtime_suites_require_the_included_quarto_provider(self):
        for name in [
            "rode",
            "rode-sessiond-static",
            "rode-quarto",
            "rode-teamtype",
            "tools/ruff",
            "tests/ssh_roundtrip",
        ]:
            path = self.root / "target/ci" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("fixture")
            path.chmod(0o755)
        with patch.dict(os.environ, {}, clear=True):
            ci.suite_environment("runtimes")
            (self.root / "target/ci/rode-quarto").unlink()
            with self.assertRaisesRegex(SystemExit, "Quarto provider"):
                ci.suite_environment("runtimes")

    def test_remote_documents_receive_bundled_ruff_and_fail_early_if_it_is_missing(self):
        for name in ["rode", "rode-sessiond-static", "tools/ruff"]:
            path = self.root / "target/ci" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("fixture")
            path.chmod(0o755)
        with patch.dict(os.environ, {}, clear=True), patch.object(ci, "measure") as run:
            ci.run_suite("remote-documents")
            for call in run.call_args_list:
                self.assertEqual(
                    call.args[2]["RODE_TEST_RUFF"], str(self.root / "target/ci/tools/ruff")
                )
            run.reset_mock()
            (self.root / "target/ci/tools/ruff").unlink()
            with self.assertRaisesRegex(SystemExit, "RODE_TEST_RUFF"):
                ci.run_suite("remote-documents")
            run.assert_not_called()

    def test_transferred_tests_use_the_selected_helper_for_service_discovery(self):
        for name in ["rode", "rode-sessiond-static", "tests/ssh_roundtrip"]:
            path = self.root / "target/ci" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("fixture")
            path.chmod(0o755)
        override = self.root / "custom-helper"
        override.write_text("fixture")
        override.chmod(0o755)
        for settings in [
            {},
            {"RODE_TEST_SESSION_HELPER": str(override)},
            {"RODE_SESSION_HELPER": str(override)},
        ]:
            # This tests helper propagation, not the host's mount capabilities.
            with (
                patch.dict(os.environ, settings, clear=True),
                patch.object(
                    ci,
                    "inventory",
                    return_value={name: {"available": True} for name in ("fuse", "html-browser")},
                ),
                patch.object(ci, "measure") as run,
            ):
                ci.run_suite("ssh")
                env = run.call_args.args[2]
                self.assertEqual(
                    env["RODE_SESSION_HELPER"],
                    settings.get("RODE_SESSION_HELPER", env["RODE_TEST_SESSION_HELPER"]),
                )


class DependencySetupTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="rode-ci-deps-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.tools = self.root / "bin"
        self.tools.mkdir()
        scripts = self.root / "scripts"
        scripts.mkdir()
        for name in ("ci-deps.sh", "uvx.sh"):
            shutil.copy2(ci.ROOT / "scripts" / name, scripts / name)
        # A private PATH prevents the fixture from finding real sudo/APT or
        # developer tools. Only harmless command plumbing reaches the host.
        for name in ("dirname", "env"):
            (self.tools / name).symlink_to(shutil.which(name))
        self.bash = shutil.which("bash")
        for name in ("sudo", "apt-get", "npm", "uv", "uvx", "python3"):
            self.tool(name)

    def tool(self, name):
        path = self.tools / name
        path.write_text(
            f"#!{sys.executable}\n"
            "import json,os,sys\nfrom pathlib import Path\n"
            "name=Path(sys.argv[0]).name\n"
            "if name=='sudo': os.execvp(sys.argv[1],sys.argv[1:])\n"
            "with Path('calls.jsonl').open('a') as log:\n"
            " log.write(json.dumps(dict(name=name,args=sys.argv[1:],frontend=os.environ.get('DEBIAN_FRONTEND')))+'\\n')\n"
            "if name=='uvx': sys.stdin.read()\n"
            "if name=='python3': print('/fixture/html-browser')\n"
            "if name=='apt-get' and os.environ.get('FAIL_APT_PHASE') in sys.argv[1:]: sys.exit(100)\n"
        )
        path.chmod(0o755)

    def run_setup(self, suite="runtimes", fail="", sources=""):
        calls_path = self.root / "calls.jsonl"
        calls_path.write_text("")
        result = subprocess.run(
            [self.bash, str(self.root / "scripts/ci-deps.sh"), suite],
            env=dict(
                os.environ,
                PATH=str(self.tools),
                GITHUB_ENV=str(self.root / "exports"),
                FAIL_APT_PHASE=fail,
                RODE_CI_APT_SOURCES=sources,
            ),
            capture_output=True,
            text=True,
            timeout=10,
        )
        calls = [json.loads(line) for line in calls_path.read_text().splitlines()]
        return result, calls

    def test_downloads_are_bounded_and_runtime_tools_still_get_installed(self):
        self.tool("go")
        self.tool("gofmt")
        result, calls = self.run_setup()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        apt = [call for call in calls if call["name"] == "apt-get"]
        self.assertEqual(len(apt), 2)
        for call in apt:
            for option in (
                "Acquire::Retries=3",
                "Acquire::http::Timeout=30",
                "Acquire::https::Timeout=30",
                "DPkg::Lock::Timeout=60",
                "APT::Update::Error-Mode=any",
                "Acquire::Languages=none",
            ):
                self.assertIn(option, call["args"])
            self.assertEqual(call["frontend"], "noninteractive")
        self.assertIn("update", apt[0]["args"])
        self.assertIn("install", apt[1]["args"])
        self.assertIn("--no-install-recommends", apt[1]["args"])
        self.assertFalse(any(arg.startswith("golang-") for call in apt for arg in call["args"]))
        for package in ("lldb-19", "openssh-server", "gocryptfs", "clang-format", "shfmt"):
            self.assertIn(package, apt[1]["args"])
        self.assertEqual((calls[0]["name"], calls[0]["args"]), ("go", ["version"]))
        self.assertTrue({"npm", "uvx", "uv"}.issubset(call["name"] for call in calls))
        exports = (self.root / "exports").read_text()
        for name in ("RODE_TEST_PRETTIER", "RODE_TEST_RUFF", "RODE_TEST_LLDB", "RODE_TEST_JUPYTER"):
            self.assertIn(name, exports)

    def test_ci_sources_override_is_shared_by_update_and_install(self):
        sources = self.root / "repository with spaces/ubuntu.sources"
        sources.parent.mkdir()
        shutil.copy2(ci.ROOT / "scripts/ci-ubuntu.sources", sources)
        result, calls = self.run_setup("lint", sources=str(sources))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual([call["name"] for call in calls], ["apt-get", "apt-get"])
        for call in calls:
            for option in (
                f"Dir::Etc::sourcelist={sources}",
                "Dir::Etc::sourceparts=-",
                "APT::Get::List-Cleanup=0",
                "Acquire::Languages=none",
            ):
                self.assertIn(option, call["args"])
        self.assertIn("update", calls[0]["args"])
        self.assertIn("install", calls[1]["args"])
        self.assertEqual(sources.read_bytes(), (ci.ROOT / "scripts/ci-ubuntu.sources").read_bytes())

    def test_invalid_source_overrides_fail_before_apt(self):
        for sources in ("relative.sources", str(self.root / "missing.sources"), str(self.root)):
            with self.subTest(sources=sources):
                result, calls = self.run_setup("lint", sources=sources)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn("absolute, readable sources file", result.stderr)
                self.assertEqual(calls, [])

    def test_source_override_errors_never_retry_the_runner_mirror(self):
        sources = ci.ROOT / "scripts/ci-ubuntu.sources"
        for phase in ("update", "install"):
            with self.subTest(phase=phase):
                result, calls = self.run_setup("lint", fail=phase, sources=str(sources))
                self.assertEqual(result.returncode, 100, result.stdout + result.stderr)
                self.assertEqual(len(calls), 1 if phase == "update" else 2)
                for call in calls:
                    self.assertEqual(call["name"], "apt-get")
                    self.assertIn(f"Dir::Etc::sourcelist={sources}", call["args"])

    def test_missing_go_or_gofmt_fails_before_any_package_download(self):
        for suite in ("tools", "runtimes"):
            for present in (None, "go", "gofmt"):
                with self.subTest(suite=suite, present=present):
                    for name in ("go", "gofmt"):
                        (self.tools / name).unlink(missing_ok=True)
                    if present:
                        self.tool(present)
                    result, calls = self.run_setup(suite)
                    self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                    self.assertIn("mise install --locked go", result.stderr)
                    self.assertEqual(calls, [])

    def test_suites_without_language_tests_do_not_need_go(self):
        for suite in (
            "build",
            "lint",
            "workspace",
            "agents",
            "terminals",
            "ssh",
            "documents",
            "remote",
            "sandbox",
        ):
            with self.subTest(suite=suite):
                result, calls = self.run_setup(suite)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                expected = ["apt-get", "apt-get"]
                if suite in ("agents", "ssh", "documents", "remote"):
                    expected.append("python3")
                    for package in ("libnss3", "libnspr4", "libasound2t64", "libgbm1"):
                        self.assertIn(package, calls[1]["args"])
                    self.assertEqual(calls[-1]["args"], ["scripts/html_test_browser.py"])
                    self.assertIn(
                        "RODE_HTML_BROWSER=/fixture/html-browser",
                        (self.root / "exports").read_text(),
                    )
                self.assertEqual([call["name"] for call in calls], expected)
                self.assertFalse(
                    any(arg.startswith("golang-") for call in calls for arg in call["args"])
                )
                self.assertFalse(
                    any(
                        arg.startswith("Dir::Etc::source") for call in calls for arg in call["args"]
                    )
                )

    def test_apt_failure_stops_setup_without_retrying_install_or_starting_other_downloads(self):
        self.tool("go")
        self.tool("gofmt")
        for phase in ("update", "install"):
            with self.subTest(phase=phase):
                result, calls = self.run_setup(fail=phase)
                self.assertEqual(result.returncode, 100, result.stdout + result.stderr)
                self.assertEqual(calls[0]["name"], "go")
                self.assertTrue(all(c["name"] == "apt-get" for c in calls[1:]))
                self.assertEqual(len(calls[1:]), 1 if phase == "update" else 2)


class SshFixtureTests(unittest.TestCase):
    def test_ui_only_and_prebuilt_transport_modes_never_invoke_cargo(self):
        with tempfile.TemporaryDirectory(prefix="rode-ci-ssh-test-") as temporary:
            base = Path(temporary)
            sshd = base / "sshd"
            sshd.write_text(
                f"#!{sys.executable}\nimport socket,sys,time\nfrom pathlib import Path\n"
                "config=Path(sys.argv[sys.argv.index('-f')+1]).read_text()\n"
                "port=int(next(line.split()[1] for line in config.splitlines() if line.startswith('Port ')))\n"
                "s=socket.socket();s.bind(('127.0.0.1',port));s.listen();time.sleep(60)\n"
            )
            sshd.chmod(0o755)
            keygen = base / "ssh-keygen"
            keygen.write_text(
                f"#!{sys.executable}\nimport sys\nfrom pathlib import Path\n"
                "path=sys.argv[sys.argv.index('-f')+1]\n"
                "Path(path).write_text('private fixture')\n"
                "Path(path+'.pub').write_text('ssh-ed25519 Zml4dHVyZQ== fixture\\n')\n"
            )
            keygen.chmod(0o755)
            # This server only opens a TCP port; it does not speak SSH. Keep
            # the fixture's PTY capability probe out of the real ssh client.
            ssh = base / "ssh"
            ssh.write_text("#!/bin/sh\nexit 1\n")
            ssh.chmod(0o755)
            for tool in ("uv", "uvx"):
                path = base / tool
                path.write_text("#!/bin/sh\nprintf 'fixture tool\\n'\n")
                path.chmod(0o755)
            environment = dict(
                os.environ, PATH=str(base) + os.pathsep + os.environ["PATH"], CARGO="/no-cargo"
            )
            environment.pop("RODE_SSH_TEST_BINARY", None)
            environment.pop("RODE_CI_SSH_LOG_DIR", None)
            command = ["bash", str(ci.ROOT / "scripts/test-ssh.sh")]
            probe = [
                sys.executable,
                "-c",
                "import os;from pathlib import Path;assert Path(os.environ['RODE_TEST_SSH_CONFIG']).is_file();print('UI ran')",
            ]
            result = subprocess.run(
                command + probe,
                env=environment | {"RODE_SSH_RUN_TRANSPORT": "0"},
                capture_output=True,
                text=True,
                timeout=10,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("UI ran", result.stdout)
            transport = base / "transport"
            transport.write_text("#!/bin/sh\nprintf 'transport ran\\n'\n")
            transport.chmod(0o755)
            result = subprocess.run(
                command + probe,
                env=environment
                | {"RODE_SSH_TEST_BINARY": str(transport), "RODE_SSH_RUN_TRANSPORT": "1"},
                capture_output=True,
                text=True,
                timeout=10,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("transport ran\nUI ran", result.stdout)
            normal_shell_probe = [
                sys.executable,
                "-c",
                "import os,subprocess\nfrom pathlib import Path\n"
                "host=Path(os.environ['RODE_TEST_SSH_CONFIG']).resolve().with_name('host-shell')\n"
                'expected="/fixture/shell with \' quote"\n'
                'env=dict(os.environ,SHELL=expected,SSH_ORIGINAL_COMMAND="printf \'%s\' \\"$SHELL\\"")\n'
                "result=subprocess.run([host],env=env,text=True,capture_output=True)\n"
                "assert result.returncode == 0, result.stderr\n"
                "assert result.stdout == os.environ['RODE_TEST_PROJECT_SHELL'], result.stdout\n"
                "env['SSH_ORIGINAL_COMMAND']='env'\n"
                "result=subprocess.run([host],env=env,text=True,capture_output=True,check=True)\n"
                "state=dict(line.split('=',1) for line in result.stdout.splitlines() if '=' in line)\n"
                "assert state['RODE_SESSION_DIR'] == str(host.parent/'home/sessions'), state['RODE_SESSION_DIR']\n"
                "assert state['RODE_VAULT_DIR'] == str(host.parent/'home/vaults'), state['RODE_VAULT_DIR']\n"
                "env['SSH_ORIGINAL_COMMAND']='command -v uv; command -v uvx'\n"
                "result=subprocess.run([host],env=env,text=True,capture_output=True,check=True)\n"
                "for name, value in zip(('uv','uvx'),result.stdout.splitlines(),strict=True):\n"
                " tool=Path(value)\n"
                " assert tool == host.parent/'home/.local/bin'/name, value\n"
                " assert not tool.is_symlink(), value\n"
                " assert tool.stat().st_mode & 0o777 == 0o700, value\n"
                " assert subprocess.check_output([tool],text=True) == 'fixture tool\\n'\n",
            ]
            result = subprocess.run(
                command + normal_shell_probe,
                env=environment | {"RODE_SSH_RUN_TRANSPORT": "0"},
                capture_output=True,
                text=True,
                timeout=10,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            profile = base / "must-not-source"
            profile.write_text("exit 88\n")
            shell_probe = [
                sys.executable,
                "-c",
                "import os,subprocess\n"
                "shell=os.environ['RODE_TEST_PROJECT_SHELL']\n"
                "result=subprocess.run([shell,'-l'],input='echo FIXTURE_SHELL_OK; exit'+chr(10),text=True,capture_output=True)\n"
                "assert result.returncode == 0, result.stderr\n"
                "assert 'FIXTURE_SHELL_OK' in result.stdout, result.stdout\n",
            ]
            result = subprocess.run(
                command + shell_probe,
                env=environment
                | {
                    "RODE_SSH_RUN_TRANSPORT": "0",
                    "RODE_SSH_TEST_NO_PYTHON": "1",
                    "ENV": str(profile),
                },
                capture_output=True,
                text=True,
                timeout=10,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
