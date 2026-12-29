#!/usr/bin/env python3
"""Window/control readiness regressions; run under the UI tests' isolated X display."""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import ExitStack, contextmanager, nullcontext
from pathlib import Path
from unittest.mock import Mock, call, patch

import ui_harness
from ui_harness import (
    NativeUI,
    PixelImage,
    background,
    button_fill_contrast,
    click_button,
    delayed_input,
    focus_request,
    focus_window,
    palette_command,
    pane_outline_coverage,
    read_json_lines,
    screenshot,
    stop_fixture_agents,
    stop_process,
    theme_color,
    viewport_state_path,
    wait_for_button,
    wait_for_project,
    wait_for_ui_state,
    wait_for_window,
)


def setUpModule():
    # These tests supply synthetic snapshots and control their own feedback.
    # Real file notifications are exercised by test-fixture-support and every
    # native UI scenario; an imaginary snapshot must not incur a real wait.
    feedback = ExitStack()
    feedback.enter_context(patch("ui_harness.FileChanges"))
    unittest.addModuleCleanup(feedback.close)


@contextmanager
def feedback_timeout(when=lambda: True):
    """Advance the fake deadline when awaited feedback does not arrive.

    This is independent of how often the harness checks its clock.
    """
    with (
        patch("ui_harness.time.monotonic", return_value=0) as clock,
        patch("ui_harness.FileChanges") as changes,
    ):

        def wait(_remaining):
            if when():
                clock.return_value = 100

        changes.return_value.__enter__.return_value.wait.side_effect = wait
        yield


class PixelImageTests(unittest.TestCase):
    def test_crops_preserve_aligned_pixels_and_physical_origin(self):
        image = PixelImage(3, 2, bytes(range(18)))
        cropped = image.crop((1, 0, 3, 2))
        self.assertEqual((cropped.width, cropped.height, cropped.left, cropped.top), (2, 2, 1, 0))
        self.assertEqual(cropped.rgb, bytes([*range(3, 9), *range(12, 18)]))
        inner = cropped.crop((0, 1, 1, 2))
        self.assertEqual((inner.left, inner.top, inner.at()), (1, 1, (12, 13, 14)))

    def test_counts_never_include_byte_patterns_crossing_pixel_boundaries(self):
        image = PixelImage(2, 1, bytes((1, 2, 3, 4, 5, 6)))
        self.assertEqual(image.colors()[(2, 3, 4)], 0)
        self.assertEqual(image.colors()[(1, 2, 3)], 1)

    def test_invalid_images_crops_and_sample_positions_fail_instead_of_passing_empty(self):
        for width, height, rgb in [(0, 1, b""), (1, 1, b""), (1, 1, b"1234")]:
            with self.assertRaisesRegex(AssertionError, "RGB data"):
                PixelImage(width, height, rgb)
        image = PixelImage(2, 2, b"123" * 4)
        for rect in [(-1, 0, 1, 1), (0, 0, 3, 1), (1, 0, 1, 1), (0, 1, 1, 0)]:
            with self.assertRaisesRegex(AssertionError, "outside"):
                image.crop(rect)
        for point in [(-0.1, 0), (1, 0), (0, float("nan"))]:
            with self.assertRaises(ValueError):
                image.at(*point)

    def test_capture_reads_dimensions_without_treating_binary_newlines_as_headers(self):
        with patch("ui_harness.subprocess.check_output", return_value=b"1 1\n\n\x00\xff") as read:
            image = PixelImage.read("fixture.png")
        self.assertEqual(image.at(), (10, 0, 255))
        self.assertEqual(read.call_args.kwargs["timeout"], 5)

    def test_native_region_capture_follows_moved_controls_and_fractional_dpi(self):
        process = Mock()
        process.poll.return_value = None
        ui = NativeUI(0x123, process, "log", "state")
        for scale in (1, 1.25, 2):
            width, height = round(80 * scale), round(60 * scale)
            state = dict(
                size=[80, 60],
                pixels_per_point=scale,
                buttons=[dict(name="canvas", rect=[12, 8, 52, 40])],
            )
            image = PixelImage(width, height, bytes((20, 40, 60)) * width * height)
            with (
                self.subTest(scale=scale),
                patch.object(ui, "layout", return_value=state),
                patch("ui_harness.screenshot"),
                patch.object(PixelImage, "read", return_value=image),
            ):
                captured = ui.pixels("fixture.png", "canvas")
                self.assertEqual(
                    (captured.left, captured.top), (round(12 * scale), round(8 * scale))
                )
                self.assertEqual(captured.at(), (20, 40, 60))
                self.assertEqual(
                    (captured.width, captured.height), (round(40 * scale), round(32 * scale))
                )

    def test_resize_race_recaptures_without_input_or_accepting_stale_dimensions(self):
        process = Mock()
        process.poll.return_value = None
        ui = NativeUI(0x123, process, "log", "state")
        with (
            patch.object(ui, "layout", return_value=dict(size=[2, 2], pixels_per_point=1)),
            patch("ui_harness.screenshot") as capture,
            patch.object(
                PixelImage,
                "read",
                side_effect=[
                    PixelImage(4, 1, b"123" * 4),
                    PixelImage(2, 2, b"456" * 4),
                ],
            ),
            patch("ui_harness.time.sleep"),
            patch("ui_harness.key") as key,
            patch("ui_harness.click") as click,
        ):
            image = ui.pixels("resize.png")
        self.assertEqual((image.width, image.height, image.at()), (2, 2, (52, 53, 54)))
        self.assertEqual(capture.call_count, 2)
        key.assert_not_called()
        click.assert_not_called()

    def test_control_movement_during_capture_cannot_satisfy_the_previous_region(self):
        process = Mock()
        process.poll.return_value = None
        ui = NativeUI(0x123, process, "log", "state")
        before = dict(
            size=[2, 1], pixels_per_point=1, buttons=[dict(name="cell", rect=[0, 0, 1, 1])]
        )
        after = dict(
            size=[2, 1], pixels_per_point=1, buttons=[dict(name="cell", rect=[1, 0, 2, 1])]
        )
        with (
            patch.object(ui, "layout", side_effect=[before, after, after, after]),
            patch("ui_harness.screenshot") as capture,
            patch.object(PixelImage, "read", return_value=PixelImage(2, 1, b"123456")),
            patch("ui_harness.time.sleep"),
        ):
            image = ui.pixels("moving.png", "cell")
        self.assertEqual((image.left, image.at()), (1, (52, 53, 54)))
        self.assertEqual(capture.call_count, 2)

    def test_painted_content_waits_past_stale_or_popup_frames_without_repeating_input(self):
        process = Mock()
        process.poll.return_value = None
        ui = NativeUI(0x123, process, "log", "state")
        expected = PixelImage(1, 1, bytes((232, 37, 37)))
        with (
            patch.object(
                ui,
                "pixels",
                side_effect=[
                    PixelImage(1, 1, bytes((32, 72, 232))),
                    PixelImage(1, 1, bytes((32, 32, 32))),
                    expected,
                ],
            ) as capture,
            patch("ui_harness.time.sleep") as sleep,
            patch("ui_harness.key") as key,
            patch("ui_harness.click") as click,
        ):
            image = ui.wait_pixels(
                "theme.png",
                "image-preview",
                lambda image: image.at() == expected.at(),
                "No red page",
            )
        self.assertIs(image, expected)
        self.assertEqual(capture.call_count, 3)
        self.assertTrue(
            all(call.args == ("theme.png", "image-preview") for call in capture.call_args_list)
        )
        self.assertEqual(sleep.call_args_list, [call(0.05), call(0.05)])
        key.assert_not_called()
        click.assert_not_called()

    def test_already_painted_content_continues_without_a_settling_delay(self):
        process = Mock()
        process.poll.return_value = None
        ui = NativeUI(0x123, process, "log", "state")
        expected = PixelImage(1, 1, bytes((232, 37, 37)))
        with (
            patch.object(ui, "pixels", return_value=expected) as capture,
            patch("ui_harness.time.sleep") as sleep,
        ):
            self.assertIs(
                ui.wait_pixels("page.png", "image-preview", lambda image: True, "No page"),
                expected,
            )
        capture.assert_called_once()
        sleep.assert_not_called()

    def test_persistent_color_errors_fail_at_the_deadline_with_the_screenshot_path(self):
        process = Mock()
        process.poll.return_value = None
        ui = NativeUI(0x123, process, "log", "state")
        with (
            patch.object(ui, "pixels", return_value=PixelImage(1, 1, b"123")) as capture,
            patch("ui_harness.time.monotonic", side_effect=[0, 0, 0, 0.2, 2]),
            patch("ui_harness.time.sleep"),
            self.assertRaisesRegex(AssertionError, r"Page stayed tinted.*Screenshot: .*theme\.png"),
        ):
            ui.wait_pixels(
                "theme.png",
                "image-preview",
                lambda image: image.at() == (232, 37, 37),
                "Page stayed tinted",
                timeout=1,
            )
        capture.assert_called_once_with("theme.png", "image-preview", timeout=0.8)

    def test_capture_timeouts_report_the_unmet_condition_and_keep_the_original_cause(self):
        process = Mock()
        process.poll.return_value = None
        ui = NativeUI(0x123, process, "native.log", "native.json")
        for stage, command in [("capture", "import"), ("decode", "convert")]:
            error = subprocess.TimeoutExpired([command, "home.png"], 0.011)
            with (
                self.subTest(stage=stage),
                patch("ui_harness.time.monotonic", return_value=0),
                patch.object(ui, "layout", return_value=dict(size=[1, 1], pixels_per_point=1)),
                patch(
                    "ui_harness.screenshot", side_effect=error if stage == "capture" else None
                ) as capture,
                patch.object(PixelImage, "read", side_effect=error) as decode,
                self.assertRaises(AssertionError) as failed,
            ):
                ui.wait_pixels(
                    "home.png", None, lambda image: False, "Home did not reload", timeout=0.1
                )
            self.assertIs(failed.exception.__cause__, error)
            message = str(failed.exception)
            for detail in [
                "Home did not reload",
                "Screenshot:",
                "home.png",
                command,
                "native.log",
                "native.json",
            ]:
                self.assertIn(detail, message)
            capture.assert_called_once()
            self.assertLessEqual(capture.call_args.kwargs["timeout"], 0.1)
            self.assertEqual(decode.call_count, int(stage == "decode"))

    def test_invalid_capture_commands_are_not_retried_or_relabelled_as_timeouts(self):
        process = Mock()
        process.poll.return_value = None
        ui = NativeUI(0x123, process, "log", "state")
        error = subprocess.CalledProcessError(1, ["convert", "broken.png"])
        with (
            patch.object(ui, "pixels", side_effect=error) as capture,
            self.assertRaises(subprocess.CalledProcessError) as failed,
        ):
            ui.wait_pixels("broken.png", None, lambda image: True, "No page")
        self.assertIs(failed.exception, error)
        capture.assert_called_once()

    def test_palette_expectations_follow_asset_inheritance_and_reject_missing_roles(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "themes").mkdir()
            for name, palette in {
                "parent": dict(base="parent", colors=dict(background="#123456", accent="#abcdef")),
                "child": dict(base="parent", colors=dict(accent="#765432")),
            }.items():
                (root / "themes" / f"{name}.json").write_text(json.dumps(palette))
            with patch("ui_harness.ROOT", root):
                self.assertEqual(theme_color("child", "background"), (0x12, 0x34, 0x56))
                self.assertEqual(theme_color("child", "accent"), (0x76, 0x54, 0x32))
                with self.assertRaisesRegex(AssertionError, "No asset definition"):
                    theme_color("child", "absent")


class InputBatchingTests(unittest.TestCase):
    def test_batching_preserves_repeated_keys_modifiers_and_newlines(self):
        expected = [
            call("a", 1),
            call("a", 0),
            call("a", 1),
            call("a", 0),
            call("Shift_L", 1),
            call("minus", 1),
            call("minus", 0),
            call("Shift_L", 0),
            call("Shift_L", 1),
            call("a", 1),
            call("a", 0),
            call("Shift_L", 0),
            call("Shift_L", 1),
            call("1", 1),
            call("1", 0),
            call("Shift_L", 0),
            call("Return", 1),
            call("Return", 0),
        ]
        for per_key in (False, True):
            with (
                self.subTest(per_key=per_key),
                patch("ui_harness.event") as event,
                patch("ui_harness.x11.XFlush") as flush,
                patch("ui_harness.time.sleep") as sleep,
            ):
                ui_harness.text("aa_A!\n", per_key=per_key)
                self.assertEqual(event.call_args_list, expected)
                self.assertEqual(flush.call_count, 6 if per_key else 1)
                sleep.assert_not_called()

    def test_empty_text_sends_no_input_and_does_not_sleep(self):
        with (
            patch("ui_harness.event") as event,
            patch("ui_harness.x11.XFlush") as flush,
            patch("ui_harness.time.sleep") as sleep,
        ):
            ui_harness.text("")
            event.assert_not_called()
            flush.assert_not_called()
            sleep.assert_not_called()


class InputReceiptTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.path = Path(self.directory.name) / "input.json"
        self.process = Mock(pid=42)
        self.process.poll.return_value = None
        self.target = ui_harness.InputTarget(self.process, "native.log", self.path)
        for name in ("_input_targets", "_window_owners", "_delayed_inputs"):
            p = patch.dict(getattr(ui_harness, name), {}, clear=True)
            p.start()
            self.addCleanup(p.stop)

    def write(
        self,
        path=None,
        *,
        viewport="ffffffffffffffff",
        pid=42,
        keys=0,
        buttons=0,
        wheels=0,
        presses=0,
    ):
        (path or self.path).write_text(
            json.dumps(
                dict(
                    pid=pid,
                    viewport=viewport,
                    input=dict(keys=keys, buttons=buttons, wheels=wheels, presses=presses),
                )
            )
        )

    def test_receipts_count_each_viewport_once_and_keep_closed_child_releases(self):
        child = self.path.with_name(self.path.name + ".child.json")
        self.write(keys=2)
        self.write(child, viewport="child", keys=3, buttons=1)
        self.assertEqual(self.target.counts(), dict(keys=5, buttons=1, wheels=0, presses=0))
        self.assertEqual(self.target.counts(), dict(keys=5, buttons=1, wheels=0, presses=0))
        child.unlink()
        self.write(keys=4)
        self.assertEqual(self.target.counts(), dict(keys=7, buttons=1, wheels=0, presses=0))

    def test_old_processes_and_partial_snapshots_cannot_acknowledge_input(self):
        child = self.path.with_name(self.path.name + ".child.json")
        self.write(keys=2)
        self.write(child, viewport="child", pid=41, keys=100)
        self.assertEqual(self.target.counts()["keys"], 2)
        child.write_text("{")
        self.assertEqual(self.target.counts()["keys"], 2)

    def test_receipts_wait_for_delivery_not_idle_repaints_and_never_resend(self):
        with (
            patch.object(
                self.target, "counts", side_effect=[dict(keys=1), dict(keys=1), dict(keys=2)]
            ) as counts,
            patch("ui_harness.FileChanges") as changes,
            patch("ui_harness.time.sleep") as sleep,
        ):
            self.target.wait(dict(keys=2))
        self.assertEqual(counts.call_count, 3)
        self.assertEqual(changes.return_value.__enter__.return_value.wait.call_count, 2)
        sleep.assert_not_called()

    def test_missing_delivery_times_out_with_observed_counters(self):
        with (
            patch.object(self.target, "counts", return_value=dict(keys=1)),
            patch("ui_harness.time.monotonic", side_effect=[0, 21]),
            self.assertRaisesRegex(AssertionError, "expected.*2.*observed.*1"),
        ):
            self.target.wait(dict(keys=2))

    def test_key_text_and_click_wait_after_flushing_without_fixed_delays(self):
        self.write(keys=3, buttons=2)
        with (
            patch("ui_harness.input_target", return_value=self.target),
            patch("ui_harness.pointer_input_target", return_value=self.target),
            patch("ui_harness.event"),
            patch("ui_harness.x11.XFlush") as flush,
            patch("ui_harness.xtest.XTestFakeButtonEvent"),
            patch("ui_harness.move_pointer"),
            patch.object(self.target, "wait") as wait,
            patch("ui_harness.time.sleep") as sleep,
        ):
            wait.side_effect = lambda *_: self.assertTrue(flush.called)
            ui_harness.key("a", ("Control_L",))
            ui_harness.text("repeat repeat\n")
            ui_harness.click(100, 120)
            ui_harness.click(100, 120, button=5)
            ui_harness.mouse_button(100, 120, 1, True)
            ui_harness.mouse_button(100, 120, 1, False)
        self.assertEqual(
            wait.call_args_list,
            [
                call(dict(keys=4)),
                call(dict(keys=17)),
                call(dict(buttons=3)),
                call(dict(wheels=1)),
                call(dict(presses=1)),
                call(dict(buttons=3)),
            ],
        )
        sleep.assert_not_called()

    def test_corrupt_receipts_fail_instead_of_acknowledging_input(self):
        self.write(keys=-1)
        with self.assertRaisesRegex(AssertionError, "Invalid native input receipt"):
            self.target.counts()

    def test_pointer_destination_cannot_borrow_another_windows_keyboard_receipts(self):
        with (
            patch("ui_harness.input_target", return_value=self.target) as focused,
            patch("ui_harness.pointer_input_target", return_value=None),
            patch("ui_harness.move_pointer"),
            patch("ui_harness.xtest.XTestFakeButtonEvent"),
            patch("ui_harness.x11.XFlush"),
            patch("ui_harness.time.sleep") as sleep,
        ):
            ui_harness.click(100, 120)
        focused.assert_not_called()
        sleep.assert_not_called()

    def test_per_key_input_acknowledges_each_character_without_pacing(self):
        self.write()
        delivered = 0

        def send(*_args):
            nonlocal delivered
            delivered += 1
            self.write(keys=delivered)

        with (
            patch("ui_harness.input_target", return_value=self.target),
            patch("ui_harness._key_events", side_effect=send),
            patch("ui_harness.x11.XFlush") as flush,
            patch.object(self.target, "wait", wraps=self.target.wait) as wait,
            patch("ui_harness.time.sleep") as sleep,
        ):
            ui_harness.text("aa\n", per_key=True)
        self.assertEqual(wait.call_args_list, [call(dict(keys=n)) for n in (1, 2, 3)])
        self.assertEqual(flush.call_count, 3)
        sleep.assert_not_called()

    def test_controlled_pause_defers_every_receipt_until_after_resume(self):
        self.write(keys=3)
        ui_harness._input_targets[42] = self.target
        with (
            patch.dict(os.environ, RODE_TEST_SLOW_UI="1"),
            patch("ui_harness.os.pidfd_open", return_value=123),
            patch("ui_harness.os.close"),
            patch("ui_harness.signal.pidfd_send_signal") as signal_send,
            patch("ui_harness.input_target", return_value=self.target),
            patch("ui_harness.event"),
            patch("ui_harness.x11.XFlush"),
            patch.object(self.target, "wait") as wait,
        ):
            with delayed_input(self.process):
                ui_harness.key("a")
                ui_harness.key("b")
                wait.assert_not_called()
            self.assertEqual(signal_send.call_args_list[-1], call(123, ui_harness.signal.SIGCONT))
            wait.assert_called_once_with(dict(keys=5))
        self.assertFalse(self.target.pending)

    def test_failure_resumes_the_gui_without_masking_the_original_exception(self):
        ui_harness._input_targets[42] = self.target
        with (
            patch.dict(os.environ, RODE_TEST_SLOW_UI="1"),
            patch("ui_harness.os.pidfd_open", return_value=123),
            patch("ui_harness.os.close"),
            patch("ui_harness.signal.pidfd_send_signal") as send,
            patch.object(self.target, "wait") as wait,
            self.assertRaisesRegex(ValueError, "original"),
        ):
            with delayed_input(self.process):
                self.target.pending["keys"] = 9
                raise ValueError("original")
        self.assertEqual(send.call_args_list[-1], call(123, ui_harness.signal.SIGCONT))
        wait.assert_not_called()
        self.assertFalse(self.target.pending)


class PaneOutlineTests(unittest.TestCase):
    @staticmethod
    def image(scale=1, missing=None, partial=False):
        """A flat panel with a real-width rectangular border and optional missing segment."""
        width = height = 100
        background = bytes((20, 20, 20))
        color = bytes((160, 220, 200))
        raw = bytearray(background * (width * height))
        for y in range(10, 90):
            for x in range(10, 90):
                edges = {
                    "top": y < 10 + scale,
                    "bottom": y >= 90 - scale,
                    "left": x < 10 + scale,
                    "right": x >= 90 - scale,
                }
                erased = (
                    missing
                    and edges[missing]
                    and (not partial or 15 <= (x if missing in ("top", "bottom") else y) < 40)
                )
                if any(edges.values()) and not erased:
                    offset = (y * width + x) * 3
                    raw[offset : offset + 3] = color
        rect = [10 / scale, 10 / scale, 90 / scale, 90 / scale]
        return raw, width, height, rect, scale

    def test_complete_edges_have_unit_coverage_regardless_of_stroke_thickness(self):
        for scale in (1, 2, 3):
            with self.subTest(scale=scale):
                self.assertEqual(
                    pane_outline_coverage(*self.image(scale)),
                    dict.fromkeys(("top", "bottom", "left", "right"), 1.0),
                )

    def test_missing_edges_and_shorter_segments_cannot_be_compensated_by_thicker_strokes(self):
        for scale in (1, 2, 3):
            for edge in ("top", "bottom", "left", "right"):
                for partial in (False, True):
                    with self.subTest(scale=scale, edge=edge, partial=partial):
                        coverage = pane_outline_coverage(*self.image(scale, edge, partial))
                        self.assertLess(coverage[edge], 0.9)
                        self.assertTrue(all(0 <= value <= 1 for value in coverage.values()))

    def test_invalid_captures_and_geometry_fail_loudly(self):
        raw, width, height, rect, scale = self.image()
        for bad_scale in (0, -1, float("nan"), float("inf")):
            with self.assertRaises(AssertionError):
                pane_outline_coverage(raw, width, height, rect, bad_scale)
        for bad_rect in (
            [-1, 10, 90, 90],
            [10, 10, 101, 90],
            [10, 90, 90, 10],
            [10, 10, 11, 11],
            [float("nan"), 10, 90, 90],
        ):
            with self.assertRaises(AssertionError):
                pane_outline_coverage(raw, width, height, bad_rect, scale)
        with self.assertRaises(AssertionError):
            pane_outline_coverage(raw[:-1], width, height, rect, scale)


class FixtureAcknowledgementTests(unittest.TestCase):
    def test_delayed_input_always_resumes_only_its_owned_process_after_failure(self):
        process = subprocess.Popen([sys.executable, "-c", "import time;time.sleep(30)"])
        status = Path(f"/proc/{process.pid}/stat")
        try:
            with patch.dict(os.environ, RODE_TEST_SLOW_UI="1"):
                with self.assertRaisesRegex(ValueError, "input failed"):
                    with delayed_input(process):
                        deadline = time.monotonic() + 2
                        while status.read_text().rsplit(") ", 1)[1].split()[0] != "T":
                            self.assertLess(time.monotonic(), deadline)
                            time.sleep(0.01)
                        raise ValueError("input failed")
                deadline = time.monotonic() + 2
                while status.read_text().rsplit(") ", 1)[1].split()[0] == "T":
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(0.01)
                self.assertIsNone(process.poll())
        finally:
            process.terminate()
            process.wait(timeout=5)

    def test_agent_cleanup_only_ends_the_owned_project_in_its_private_runtime(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            runtime = base / "runtime"
            runtime.mkdir()
            project = base / "project"
            environment = {"RODE_SESSION_DIR": str(runtime)}
            agents = {
                "kind": "agents",
                "data": [
                    dict(id="own", root=str(project), policy="own-policy"),
                    dict(id="other", root="/other/project", policy="other-policy"),
                ],
            }
            with patch("ui_harness.subprocess.run") as run:
                run.side_effect = [
                    Mock(stdout=json.dumps(agents).encode()),
                    Mock(stdout=b'{"kind":"ok"}'),
                ]
                self.assertTrue(stop_fixture_agents(environment, project))
                requests = [json.loads(call.kwargs["input"]) for call in run.call_args_list]
                self.assertEqual(
                    requests,
                    [
                        dict(action="agents"),
                        dict(action="end_agent", id="own", policy="own-policy"),
                    ],
                )
                run.assert_called_with(
                    run.call_args.args[0],
                    input=json.dumps(requests[-1]).encode(),
                    env=environment,
                    capture_output=True,
                    check=True,
                    timeout=5,
                )

    def test_agent_cleanup_cannot_use_an_ambient_service(self):
        with patch("ui_harness.subprocess.run") as run:
            for environment in ({}, {"RODE_SESSION_DIR": "/ambient/runtime"}):
                with self.assertRaisesRegex(ValueError, "temporary fixture"):
                    stop_fixture_agents(environment, Path("/tmp/fixture/project"))
            run.assert_not_called()

    def test_agent_cleanup_timeout_preserves_the_active_test_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            runtime = base / "runtime"
            runtime.mkdir()
            with (
                patch(
                    "ui_harness.subprocess.run", side_effect=subprocess.TimeoutExpired("service", 5)
                ),
                patch("ui_harness.sys.stderr"),
            ):
                try:
                    raise AssertionError("original test failure")
                except AssertionError as original:
                    self.assertFalse(
                        stop_fixture_agents({"RODE_SESSION_DIR": str(runtime)}, base / "project")
                    )
                    self.assertIs(sys.exc_info()[1], original)

    def test_cleanup_escalates_a_child_ignoring_termination_without_another_ui_close(self):
        child = subprocess.Popen(
            [
                sys.executable,
                "-c",
                "import signal,time;signal.signal(signal.SIGTERM,signal.SIG_IGN);print('ready',flush=True);time.sleep(600)",
            ],
            stdout=subprocess.PIPE,
            text=True,
        )
        try:
            self.assertEqual(child.stdout.readline().strip(), "ready")
            self.assertTrue(stop_process(child, timeout=0.1))
            self.assertIsNotNone(child.poll())
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
            child.stdout.close()

    def test_missing_log_has_no_acknowledgements(self):
        with tempfile.TemporaryDirectory() as directory:
            self.assertEqual(read_json_lines(Path(directory) / "missing.jsonl"), [])

    def test_partial_json_and_utf8_wait_for_the_completed_record(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "rpc.jsonl"
            first = b'{"id":1}\n'
            path.write_bytes(first + b'{"text":"\xce')
            self.assertEqual(read_json_lines(path), [{"id": 1}])
            path.write_bytes(first + '{"text":"\u03bb"}'.encode())
            self.assertEqual(read_json_lines(path), [{"id": 1}])
            with path.open("ab") as stream:
                stream.write(b"\n")
            self.assertEqual(read_json_lines(path), [{"id": 1}, {"text": "\u03bb"}])

    def test_malformed_completed_record_is_not_hidden(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "rpc.jsonl"
            path.write_bytes(b'{"id":1}\nmalformed\n')
            with self.assertRaises(json.JSONDecodeError):
                read_json_lines(path)


class WindowReadinessTests(unittest.TestCase):
    def setUp(self):
        self.process = Mock(pid=42)
        self.process.poll.return_value = None
        self.tree = patch("ui_harness.subprocess.check_output", return_value='0x123 "RODE"')
        self.attributes = patch("ui_harness.subprocess.run")
        self.sleep = patch("ui_harness.time.sleep")
        self.query_tree = self.tree.start()
        self.query_attributes = self.attributes.start()
        self.sleep.start()
        self.owner = patch("ui_harness.window_pid", return_value=42).start()
        self.addCleanup(patch.stopall)

    @staticmethod
    def state(value, returncode=0):
        return subprocess.CompletedProcess([], returncode, stdout="Map State: " + value)

    def test_waits_for_mapping_and_viewable_ancestors(self):
        self.query_attributes.side_effect = [
            self.state("IsUnMapped"),
            self.state("IsUnviewable"),
            self.state("IsViewable"),
        ]
        self.assertEqual(wait_for_window(self.process, "startup.log"), 0x123)
        self.assertEqual(self.query_attributes.call_count, 3)

    def test_checks_all_candidates_instead_of_picking_a_hidden_window(self):
        self.query_tree.return_value = '0x123 "RODE hidden"\n0x456 "RODE visible"'
        self.query_attributes.side_effect = [self.state("IsUnMapped"), self.state("IsViewable")]
        self.assertEqual(wait_for_window(self.process, "startup.log"), 0x456)

    def test_mapped_window_from_another_process_is_not_the_test_window(self):
        self.query_tree.return_value = '0x123 "RODE other process"\n0x456 "RODE fixture"'
        self.owner.side_effect = [41, 42]
        self.query_attributes.return_value = self.state("IsViewable")
        self.assertEqual(wait_for_window(self.process, "startup.log"), 0x456)
        self.assertEqual(self.query_attributes.call_count, 1)

    def test_named_child_requires_the_exact_title_and_owned_process(self):
        self.query_tree.return_value = (
            '0x111 "RODE · project"\n0x123 "RODE · Transfers"\n'
            '0x456 "RODE · Transfers"\n0x789 "RODE · Transfers old"'
        )
        self.owner.side_effect = [41, 42]
        self.query_attributes.return_value = self.state("IsViewable")
        self.assertEqual(
            wait_for_window(self.process, "startup.log", title="RODE · Transfers"), 0x456
        )
        self.assertEqual(self.owner.call_args_list, [call(0x123), call(0x456)])
        self.assertEqual(self.query_attributes.call_count, 1)

    def test_retries_a_window_that_disappeared_during_discovery(self):
        self.query_attributes.side_effect = [self.state("", 1), self.state("IsViewable")]
        self.assertEqual(wait_for_window(self.process, "startup.log"), 0x123)
        self.assertEqual(self.query_attributes.call_count, 2)

    def test_timeout_reports_map_state_and_log_path(self):
        self.query_attributes.return_value = self.state("IsUnMapped")
        with patch("ui_harness.time.monotonic", side_effect=[0, 0, 21]):
            with self.assertRaisesRegex(AssertionError, "IsUnMapped.*startup.log"):
                wait_for_window(self.process, "startup.log")

    def test_early_exit_reports_startup_log_before_querying_x(self):
        self.process.poll.return_value = 1
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "startup.log"
            log.write_text("renderer failed")
            with self.assertRaisesRegex(AssertionError, "renderer failed"):
                wait_for_window(self.process, log)
        self.query_tree.assert_not_called()

    def test_focus_waits_for_viewable_state_instead_of_raising_an_x11_badmatch(self):
        self.query_attributes.side_effect = [
            self.state("IsUnMapped"),
            self.state("IsUnviewable"),
            self.state("IsViewable"),
        ]
        with (
            patch("ui_harness.focus_request", return_value=True) as focus,
        ):
            focus_window(0x123)
            self.assertEqual(self.query_attributes.call_count, 3)
            focus.assert_called_once_with(0x123)

    def test_mapping_race_during_focus_is_retried_without_replaying_input(self):
        self.query_attributes.return_value = self.state("IsViewable")
        with patch("ui_harness.focus_request", side_effect=[False, True]) as focus:
            focus_window(0x123)
            self.assertEqual(focus.call_count, 2)

    def test_disappeared_window_does_not_terminate_the_python_test_process(self):
        self.assertFalse(focus_request(0))

    def test_project_waits_past_initial_mapping_and_pending_preparation(self):
        for suffix in ("", " [Sandbox]"):
            with self.subTest(suffix=suffix):
                self.query_attributes.reset_mock()
                self.query_attributes.side_effect = [
                    subprocess.CompletedProcess(
                        [], 0, stdout=f'xwininfo: Window id: 0x123 "{title}"\n'
                    )
                    for title in (
                        "RODE",
                        "RODE · project-other",
                        "RODE · project [SSH fixture · offline] ",
                        "RODE · project [Opening project]",
                        "RODE · project" + suffix,
                    )
                ]
                wait_for_project(0x123, self.process, "startup.log", "/tmp/project")
                self.assertEqual(self.query_attributes.call_count, 5)

    def test_project_snapshot_waits_for_the_host_guard_and_exact_root_without_trusting_titles(self):
        snapshots = [
            dict(pid=41, project=dict(root="/tmp/project", ready=True)),
            dict(pid=42, project=None),
            dict(pid=42, project=dict(root="/tmp/another", ready=True)),
            dict(pid=42, project=dict(root="/tmp/project", ready=False)),
            dict(pid=42, project=dict(root="/tmp/project", ready=True)),
        ]
        with patch("ui_harness.Path.read_text", side_effect=map(json.dumps, snapshots)) as read:
            result = wait_for_project(
                0x123, self.process, "startup.log", "/tmp/project", state_path="state.json"
            )
        self.assertEqual(result, snapshots[-1])
        self.assertEqual(read.call_count, len(snapshots))
        self.query_attributes.assert_not_called()

    def test_project_timeout_reports_pending_title(self):
        self.query_attributes.return_value = subprocess.CompletedProcess(
            [], 0, stdout='xwininfo: Window id: 0x123 "RODE · project [Opening project]"\n'
        )
        with patch("ui_harness.time.monotonic", side_effect=[0, 0, 21]):
            with self.assertRaisesRegex(AssertionError, r"Opening project.*startup.log"):
                wait_for_project(0x123, self.process, "startup.log", "/tmp/project")

    def test_focus_timeout_reports_the_state_without_calling_xsetinputfocus(self):
        self.query_attributes.return_value = self.state("IsUnMapped")
        with (
            patch("ui_harness.time.monotonic", side_effect=[0, 0, 21]),
            patch("ui_harness.x11.XSetInputFocus") as focus,
        ):
            with self.assertRaisesRegex(AssertionError, "0x123.*IsUnMapped"):
                focus_window(0x123)
            focus.assert_not_called()


class ViewportReadinessTests(unittest.TestCase):
    def test_equal_sized_windows_are_selected_by_title_and_process(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "widgets.json"
            state = {"pid": 42, "title": "RODE · Chat", "size": [900, 760]}
            root.write_text(json.dumps(state))
            (Path(str(root) + ".a.json")).write_text(
                json.dumps(dict(state, title="RODE · Terminal"))
            )
            (Path(str(root) + ".b.json")).write_text(json.dumps(dict(state, pid=41)))
            expected = Path(str(root) + ".c.json")
            expected.write_text(json.dumps(state))
            process = Mock(pid=42)
            process.poll.return_value = None
            self.assertEqual(viewport_state_path(process, "log", root, "RODE · Chat"), expected)

    def test_missing_child_snapshot_reports_observed_current_process_titles(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "widgets.json"
            Path(str(root) + ".child.json").write_text(
                json.dumps({"pid": 42, "title": "RODE · Terminal"})
            )
            process = Mock(pid=42)
            process.poll.return_value = None
            with (
                patch("ui_harness.time.monotonic", side_effect=[0, 0, 13]),
                patch("ui_harness.time.sleep"),
                self.assertRaisesRegex(AssertionError, "Chat.*Terminal.*log"),
            ):
                viewport_state_path(process, "log", root, "RODE · Chat")


class ButtonReadinessTests(unittest.TestCase):
    def setUp(self):
        self.process = Mock(pid=42)
        self.process.poll.return_value = None
        self.state = {
            "pid": 42,
            "pass": 10,
            "size": [800, 600],
            "pixels_per_point": 1.5,
            "buttons": [
                {
                    "name": "Install Codex",
                    "enabled": True,
                    "hovered": True,
                    "rect": [10, 20, 110, 40],
                }
            ],
        }
        self.read = patch("ui_harness.Path.read_text", return_value=json.dumps(self.state)).start()
        patch("ui_harness.window_geometry", return_value=(100, 200, 1200, 900)).start()
        self.move = patch("ui_harness.move_pointer").start()
        self.addCleanup(patch.stopall)

    def test_notice_first_line_accepts_context_but_exact_matching_and_wrong_errors_stay_strict(
        self,
    ):
        summary = "Save conflict: this file changed on disk."
        full = summary + '\nSave file "/different/project/notebook.ipynb" on SSH test-host.'
        template = self.state["buttons"][0]
        self.state["buttons"] = [
            dict(template, name=name + ":" + hashlib.sha256(value.encode()).hexdigest())
            for name, value in [("notice-value", full), ("notice-first-line", summary)]
        ]
        self.read.return_value = json.dumps(self.state)
        ui = NativeUI(0x123, self.process, "notice.log", "state")
        ui.notice(full)
        ui.notice(summary, first_line=True)
        with (
            feedback_timeout(),
            self.assertRaisesRegex(AssertionError, "notice-value:.*notice.log"),
        ):
            ui.notice(summary)
        with (
            feedback_timeout(),
            self.assertRaisesRegex(AssertionError, "notice-first-line:.*notice.log"),
        ):
            ui.notice("A different save error", first_line=True)

    def wait(self):
        return wait_for_button(0x123, self.process, "startup.log", "widgets.json", "Install Codex")

    def test_waits_for_current_process_and_enabled_visible_control(self):
        self.read.side_effect = [
            FileNotFoundError(),
            json.dumps(dict(self.state, pid=41)),
            json.dumps(dict(self.state, buttons=[])),
            json.dumps(dict(self.state, buttons=[dict(self.state["buttons"][0], enabled=False)])),
            json.dumps(
                dict(self.state, buttons=[dict(self.state["buttons"][0], rect=[0, 0, 0, 0])])
            ),
            json.dumps(self.state),
        ]
        self.assertEqual(self.wait(), (190, 245))
        self.assertEqual(self.read.call_count, 6)

    def test_waits_for_resized_layout_before_resolving_scaled_coordinates(self):
        self.read.side_effect = [
            json.dumps(dict(self.state, size=[600, 400])),
            json.dumps(self.state),
        ]
        self.assertEqual(self.wait(), (190, 245))
        self.assertEqual(self.read.call_count, 2)

    def test_disabled_placeholder_resolution_does_not_accept_an_enabled_tab(self):
        self.read.side_effect = [
            json.dumps(self.state),
            json.dumps(dict(self.state, buttons=[dict(self.state["buttons"][0], enabled=False)])),
        ]
        self.assertEqual(
            wait_for_button(0x123, self.process, "log", "state", "Install Codex", enabled=False),
            (190, 245),
        )
        self.assertEqual(self.read.call_count, 2)

    def test_click_uses_native_input_once_after_readiness(self):
        self.read.side_effect = [json.dumps(self.state), json.dumps({**self.state, "pass": 11})]
        with patch("ui_harness.focus_window") as focus, patch("ui_harness.click") as click:
            click_button(0x123, self.process, "startup.log", "widgets.json", "Install Codex")
            focus.assert_called_once_with(0x123)
            click.assert_called_once_with(190, 245, button=1)

    def test_click_waits_for_hover_acknowledgement_before_activating_once(self):
        waiting = dict(self.state, buttons=[dict(self.state["buttons"][0], hovered=False)])
        self.read.side_effect = [
            json.dumps(waiting),
            json.dumps(waiting),
            json.dumps({**self.state, "pass": 11}),
        ]
        with patch("ui_harness.focus_window"), patch("ui_harness.click") as click:
            click.side_effect = lambda *_, **__: self.assertEqual(self.read.call_count, 3)
            click_button(0x123, self.process, "log", "state", "Install Codex")
            self.move.assert_called_once_with(190, 245)
            click.assert_called_once_with(190, 245, button=1)

    def test_hover_follows_a_repositioned_control_without_retrying_clicks(self):
        waiting = dict(self.state, buttons=[dict(self.state["buttons"][0], hovered=False)])
        moved = dict(self.state, buttons=[dict(self.state["buttons"][0], rect=[30, 40, 130, 60])])
        moving = {**moved, "buttons": [dict(moved["buttons"][0], hovered=False)], "pass": 11}
        self.read.side_effect = [
            json.dumps(waiting),
            json.dumps(moving),
            json.dumps({**moved, "pass": 12}),
        ]
        with patch("ui_harness.focus_window"), patch("ui_harness.click") as click:
            click_button(0x123, self.process, "log", "state", "Install Codex")
            self.assertEqual(self.move.call_args_list, [call(190, 245), call(220, 275)])
            click.assert_called_once_with(220, 275, button=1)

    def test_hover_can_yield_to_a_scroller_if_reflow_removes_the_control(self):
        self.read.side_effect = [
            json.dumps(dict(self.state, pid=41, buttons=[])),
            json.dumps(self.state),
            json.dumps(dict(self.state, **{"pass": 11}, buttons=[])),
        ]
        with patch("ui_harness.click") as click:
            self.assertIsNone(
                wait_for_button(
                    0x123,
                    self.process,
                    "log",
                    "state",
                    "Install Codex",
                    hovered=True,
                    missing_ok=True,
                )
            )
            self.assertEqual(self.read.call_count, 3)
            self.move.assert_called_once_with(190, 245)
            click.assert_not_called()

    def test_partially_covered_input_uses_an_exposed_point_before_clicking_once(self):
        covered = dict(self.state, buttons=[dict(self.state["buttons"][0], hovered=False)])
        self.read.side_effect = [
            json.dumps({**covered, "pointer": [0, 0]}),
            json.dumps({**covered, "pass": 11, "pointer": [60, 30]}),
            json.dumps({**self.state, "pass": 12, "pointer": [35, 30]}),
        ]
        with patch("ui_harness.focus_window"), patch("ui_harness.click") as click:
            click_button(0x123, self.process, "log", "state", "Install Codex")
            self.assertEqual(self.move.call_args_list, [call(190, 245), call(152, 245)])
            click.assert_called_once_with(152, 245, button=1)

    def test_absent_hover_target_does_not_restore_an_inactive_window(self):
        self.read.return_value = json.dumps(dict(self.state, focused=False, buttons=[]))
        with patch("ui_harness.focus_window") as focus, patch("ui_harness.click") as click:
            self.assertIsNone(
                wait_for_button(
                    0x123,
                    self.process,
                    "log",
                    "state",
                    "Install Codex",
                    hovered=True,
                    missing_ok=True,
                )
            )
            focus.assert_not_called()
            self.move.assert_not_called()
            click.assert_not_called()

    def test_native_pointer_must_acknowledge_the_requested_point_before_accepting_hover(self):
        stale = {**self.state, "pointer": [0, 0]}
        self.read.side_effect = [
            json.dumps(stale),
            json.dumps({**stale, "pass": 11}),
            json.dumps({**self.state, "pass": 12, "pointer": [60, 30]}),
        ]
        with patch("ui_harness.focus_window"), patch("ui_harness.click") as click:
            click.side_effect = lambda *_, **__: self.assertEqual(self.read.call_count, 3)
            click_button(0x123, self.process, "log", "state", "Install Codex")
            self.move.assert_called_once_with(190, 245)
            click.assert_called_once_with(190, 245, button=1)

    def test_window_enter_cannot_leave_a_stale_pointer_blocking_native_hover_forever(self):
        stale = {**self.state, "pointer": [0, 0]}
        self.read.side_effect = [
            json.dumps(stale),
            json.dumps({**stale, "pass": 11}),
            json.dumps({**stale, "pass": 12}),
            json.dumps({**self.state, "pass": 13, "pointer": [35, 30]}),
        ]
        with patch("ui_harness.focus_window"), patch("ui_harness.click") as click:
            click_button(0x123, self.process, "log", "state", "Install Codex")
            self.assertEqual(self.move.call_args_list, [call(190, 245), call(152, 245)])
            click.assert_called_once_with(152, 245, button=1)

    def test_fully_covered_control_exhausts_bounded_probes_without_clicking_through(self):
        self.read.return_value = json.dumps(
            dict(self.state, buttons=[dict(self.state["buttons"][0], hovered=False)])
        )

        def acknowledge_motion(x, y):
            state = json.loads(self.read.return_value)
            state.update(pointer=[(x - 100) / 1.5, (y - 200) / 1.5])
            state["pass"] += 1
            self.read.return_value = json.dumps(state)

        self.move.side_effect = acknowledge_motion
        with (
            patch("ui_harness.focus_window"),
            patch("ui_harness.click") as click,
            feedback_timeout(lambda: self.move.call_count == 9),
            self.assertRaisesRegex(AssertionError, "Install Codex"),
        ):
            click_button(0x123, self.process, "log", "state", "Install Codex")
        self.assertEqual(self.move.call_count, 9)
        for motion in self.move.call_args_list:
            x, y = motion.args
            self.assertTrue(115 < x < 265 and 230 < y < 260, motion)
        click.assert_not_called()

    def test_context_menu_waits_for_the_row_after_it_moves_before_right_clicking_once(self):
        waiting = dict(self.state, buttons=[dict(self.state["buttons"][0], hovered=False)])
        moved = dict(self.state, buttons=[dict(self.state["buttons"][0], rect=[30, 40, 130, 60])])
        self.read.side_effect = [
            json.dumps(waiting),
            json.dumps({**moved, "pass": 11}),
            json.dumps({**moved, "pass": 12}),
        ]
        with patch("ui_harness.focus_window"), patch("ui_harness.click") as click:
            click_button(0x123, self.process, "log", "state", "Install Codex", mouse_button=3)
            self.assertEqual(self.move.call_args_list, [call(190, 245), call(220, 275)])
            click.assert_called_once_with(220, 275, button=3)

    def test_old_hover_is_not_an_acknowledgement_of_the_new_pointer_motion(self):
        self.read.side_effect = [
            json.dumps(self.state),
            json.dumps(self.state),
            json.dumps({**self.state, "pass": 11}),
        ]
        with patch("ui_harness.focus_window"), patch("ui_harness.click") as click:
            click.side_effect = lambda *_, **__: self.assertEqual(self.read.call_count, 3)
            click_button(0x123, self.process, "log", "state", "Install Codex")
            click.assert_called_once_with(190, 245, button=1)

    def test_session_click_wakes_idle_terminal_before_activating(self):
        # Rejected terminal input need not schedule another frame. Only the
        # pointer motion advances this snapshot and acknowledges the control's hover.
        self.state["buttons"][0].update(name="terminal-new-menu", hovered=False)
        idle = json.dumps(self.state)
        self.read.return_value = idle

        def native_motion(*_):
            self.assertEqual(self.read.return_value, idle)
            self.read.return_value = json.dumps(
                {
                    **self.state,
                    "pass": 11,
                    "buttons": [dict(self.state["buttons"][0], hovered=True)],
                }
            )

        self.move.side_effect = native_motion
        with patch("ui_harness.focus_window"), patch("ui_harness.click") as click:
            click_button(0x123, self.process, "log", "state", "terminal-new-menu")
            self.move.assert_called_once_with(190, 245)
            self.assertEqual(self.read.call_count, 2)
            click.assert_called_once_with(190, 245, button=1)

    def test_modal_blocked_control_cannot_be_clicked_until_it_accepts_hover(self):
        blocked = dict(self.state, buttons=[dict(self.state["buttons"][0], enabled=False)])
        self.read.side_effect = [
            json.dumps(blocked),
            json.dumps({**blocked, "pass": 11}),
            json.dumps({**self.state, "pass": 12}),
        ]
        with patch("ui_harness.focus_window"), patch("ui_harness.click") as click:
            click.side_effect = lambda *_, **__: self.assertEqual(self.read.call_count, 3)
            click_button(0x123, self.process, "log", "state", "Install Codex")
            click.assert_called_once_with(190, 245, button=1)

    def test_unacknowledged_hover_times_out_without_activating(self):
        self.state["buttons"][0]["hovered"] = False
        self.read.return_value = json.dumps(self.state)
        with (
            patch("ui_harness.focus_window"),
            patch("ui_harness.click") as click,
            feedback_timeout(),
        ):
            with self.assertRaisesRegex(AssertionError, "Install Codex"):
                click_button(0x123, self.process, "log", "state", "Install Codex")
            click.assert_not_called()

    def test_hover_focus_loss_reacquires_a_fresh_pointer_at_the_current_geometry(self):
        lost = dict(self.state, focused=False, pointer=None, **{"pass": 11})
        moved = dict(
            self.state,
            focused=True,
            pointer=None,
            **{"pass": 12},
            buttons=[dict(self.state["buttons"][0], rect=[20, 30, 120, 50])],
        )
        self.read.side_effect = [
            json.dumps(dict(self.state, focused=True)),
            json.dumps(lost),
            json.dumps(lost),  # A repeated inactive snapshot cannot acknowledge recovery.
            json.dumps(moved),
            json.dumps(dict(moved, pointer=[70, 40], **{"pass": 13})),
        ]
        with patch("ui_harness.focus_window") as focus, patch("ui_harness.click") as click:
            click_button(0x123, self.process, "log", "state", "Install Codex")
            self.assertEqual(focus.call_count, 2)
            self.assertEqual(self.move.call_args_list, [call(190, 245), call(205, 260)])
            click.assert_called_once_with(205, 260, button=1)

    def test_unacknowledged_hover_focus_recovery_never_moves_or_clicks(self):
        self.read.return_value = json.dumps(dict(self.state, focused=False, pointer=None))
        with (
            patch("ui_harness.focus_window") as focus,
            patch("ui_harness.click") as click,
            feedback_timeout(),
            self.assertRaisesRegex(AssertionError, "Install Codex"),
        ):
            try:
                click_button(0x123, self.process, "log", "state", "Install Codex")
            finally:
                self.assertEqual(focus.call_count, 2)
                self.move.assert_not_called()
                click.assert_not_called()

    def test_focused_control_waits_for_final_focus(self):
        focused = dict(self.state, buttons=[dict(self.state["buttons"][0], focused=True)])
        self.read.side_effect = [json.dumps(self.state), json.dumps(focused)]
        self.assertEqual(
            wait_for_button(0x123, self.process, "log", "state", "Install Codex", focused=True),
            (190, 245),
        )
        self.assertEqual(self.read.call_count, 2)

    def test_widget_focus_in_an_unfocused_window_is_not_keyboard_readiness(self):
        focused = dict(self.state, buttons=[dict(self.state["buttons"][0], focused=True)])
        self.read.side_effect = [
            json.dumps(focused),  # Missing native focus is not an acknowledgement.
            json.dumps(dict(focused, focused=False)),
            json.dumps(dict(focused, focused=True)),
        ]
        self.assertEqual(
            wait_for_button(
                0x123,
                self.process,
                "log",
                "state",
                "Install Codex",
                focused=True,
                native_focused=True,
            ),
            (190, 245),
        )
        self.assertEqual(self.read.call_count, 3)

    def test_inactive_views_can_still_report_their_widget_focus(self):
        self.state["focused"] = False
        self.state["buttons"][0]["focused"] = True
        self.read.return_value = json.dumps(self.state)
        self.assertEqual(
            wait_for_button(0x123, self.process, "log", "state", "Install Codex", focused=True),
            (190, 245),
        )

    def test_edit_barrier_waits_for_a_new_change_not_just_another_repaint(self):
        def snapshot(render_pass, changed):
            return json.dumps(
                {
                    **self.state,
                    "pass": render_pass,
                    "buttons": [dict(self.state["buttons"][0], changed_pass=changed)],
                }
            )

        self.read.side_effect = [
            snapshot(11, None),
            snapshot(12, 9),
            snapshot(13, 10),
            snapshot(14, 11),
        ]
        self.assertEqual(
            wait_for_button(0x123, self.process, "log", "state", "Install Codex", changed_after=10),
            (190, 245),
        )
        self.assertEqual(self.read.call_count, 4)

    def test_missing_edit_times_out_instead_of_sending_the_next_action(self):
        with feedback_timeout():
            with self.assertRaisesRegex(AssertionError, "Install Codex.*log"):
                wait_for_button(
                    0x123, self.process, "log", "state", "Install Codex", changed_after=10
                )

    def test_timeout_identifies_disabled_control_and_log(self):
        self.state["buttons"][0]["enabled"] = False
        self.read.return_value = json.dumps(self.state)
        with feedback_timeout():
            with self.assertRaisesRegex(AssertionError, "Install Codex.*False.*startup.log"):
                self.wait()


class NativeInteractionTests(unittest.TestCase):
    @staticmethod
    def dismissal_state(render_pass, *names):
        return json.dumps(
            {
                "pid": 42,
                "pass": render_pass,
                "buttons": [{"name": name} for name in names],
            }
        )

    def test_dismissal_waits_for_every_output_control_in_one_new_frame_without_mouse_input(self):
        process = Mock(pid=42)
        process.poll.return_value = None
        ui = NativeUI(1, process, "log", "state")
        close, output = "git-output-close", "git-output-view"
        states = [
            self.dismissal_state(10, close, output),
            self.dismissal_state(10),  # An older absence cannot acknowledge Return.
            self.dismissal_state(11, close, output),  # The key is still queued.
            self.dismissal_state(12, output),
            self.dismissal_state(13, close),
            self.dismissal_state(14),
        ]
        with (
            patch.object(ui, "hint") as hint,
            patch.object(ui, "control") as control,
            patch("ui_harness.focus_window"),
            patch("ui_harness.delayed_input", side_effect=lambda _: nullcontext()),
            patch("ui_harness.key") as key,
            patch("ui_harness.click") as click,
            patch("ui_harness.Path.read_text", side_effect=states) as read,
            patch("ui_harness.time.sleep"),
        ):
            key.side_effect = lambda *_: self.assertEqual(read.call_count, 1)
            state = ui.dismiss(close, label="Close", also_absent=(output,))
            self.assertEqual(state["pass"], 14)
            self.assertEqual(read.call_count, len(states))
            hint.assert_called_once_with("Close")
            control.assert_called_once_with(close, focused=True, native_focused=True)
            key.assert_called_once_with("Return", ())
            click.assert_not_called()

    def test_a_window_that_stays_open_fails_without_retrying_or_clicking_through_it(self):
        process = Mock(pid=42)
        process.poll.return_value = None
        ui = NativeUI(1, process, "log", "state")
        with (
            patch.object(ui, "hint"),
            patch.object(ui, "control"),
            patch("ui_harness.focus_window"),
            patch("ui_harness.delayed_input", side_effect=lambda _: nullcontext()),
            patch("ui_harness.key") as key,
            patch("ui_harness.click") as click,
            patch(
                "ui_harness.Path.read_text",
                return_value=self.dismissal_state(10, "git-output-close", "git-output-view"),
            ),
            patch("ui_harness.time.sleep"),
            feedback_timeout(),
            self.assertRaisesRegex(AssertionError, "did not dismiss.*git-output"),
        ):
            try:
                ui.dismiss("git-output-close", label="Close", also_absent=("git-output-view",))
            finally:
                key.assert_called_once_with("Return", ())
                click.assert_not_called()

    def test_missing_or_ambiguous_hint_labels_fail_without_typing_a_guessed_code(self):
        for choices in [[], [dict(label="Close", code="a"), dict(label="Close", code="b")]]:
            with self.subTest(choices=choices):
                ui = NativeUI(1, Mock(), "log", "state")
                with (
                    patch.object(ui, "navigate"),
                    patch.object(
                        ui, "layout", return_value=dict(keyboard=dict(mode="hints", hints=choices))
                    ),
                    patch("ui_harness.text") as text,
                    self.assertRaises(AssertionError),
                ):
                    try:
                        ui.hint("Close")
                    finally:
                        text.assert_not_called()

    def test_effect_waits_treat_only_missing_files_as_transient(self):
        process = Mock()
        process.poll.return_value = None
        ui = NativeUI(1, process, "log", "state")
        with patch("ui_harness.time.sleep"):
            check = Mock(side_effect=[FileNotFoundError(), False, "acknowledged"])
            self.assertEqual(ui.wait(check, "No result"), "acknowledged")
            with self.assertRaises(PermissionError):
                ui.wait(Mock(side_effect=PermissionError()), "Denied")

    def test_keyboard_actions_never_send_input_before_the_named_control_has_focus(self):
        ui = NativeUI(1, Mock(), "log", "state")
        with patch("ui_harness.focus_window"), patch("ui_harness.key") as key:
            with patch.object(ui, "control", side_effect=AssertionError("Not focused")):
                with self.assertRaisesRegex(AssertionError, "Not focused"):
                    ui.press("explorer-confirm-delete:folder", "Return")
            key.assert_not_called()

    def test_text_actions_fail_before_sending_keys_when_focus_is_unacknowledged(self):
        for action in ("fill", "edit", "copy"):
            ui = NativeUI(1, Mock(), "log", "state")
            with (
                self.subTest(action=action),
                patch.object(ui, "click"),
                patch.object(ui, "control", side_effect=AssertionError("Not focused")),
                patch("ui_harness.focus_window"),
                patch("ui_harness.key") as key,
                patch("ui_harness.text") as text,
            ):
                with self.assertRaisesRegex(AssertionError, "Not focused"):
                    getattr(ui, action)("field", "replacement")
                key.assert_not_called()
                text.assert_not_called()


class PaletteReadinessTests(unittest.TestCase):
    def setUp(self):
        # Simulated PIDs must never reach the real process-pause helper.
        delay = patch("ui_harness.delayed_input", side_effect=lambda _: nullcontext())
        delay.start()
        self.addCleanup(delay.stop)
        self.process = Mock(pid=42)
        self.process.poll.return_value = None
        self.read = patch("ui_harness.Path.read_text").start()
        patch("ui_harness.time.sleep").start()
        patch("ui_harness.window_geometry", return_value=(0, 0, 800, 600)).start()
        self.focus = patch("ui_harness.focus_window").start()
        patch("ui_harness.move_pointer").start()
        self.key = patch("ui_harness.key").start()
        self.text = patch("ui_harness.text").start()
        self.click = patch("ui_harness.click").start()
        self.addCleanup(patch.stopall)

    @staticmethod
    def state(*names, focused=True, window_focused=True, pid=42, render_pass=1):
        return json.dumps(
            {
                "pid": pid,
                "pass": render_pass,
                "size": [800, 600],
                "pixels_per_point": 1,
                "focused": window_focused,
                "buttons": [
                    {
                        "name": name,
                        "enabled": True,
                        "hovered": True,
                        "focused": focused,
                        "rect": [10, 20, 110, 40],
                    }
                    for name in names
                ],
            }
        )

    def command(self):
        palette_command(0x123, self.process, "log", "state", "Terminal: New terminal")

    def test_delayed_focus_and_partial_query_never_submit_the_default_command(self):
        input_name = "command-palette-input"
        self.read.side_effect = [
            self.state(input_name, focused=False),
            self.state(input_name),
            self.state(input_name),  # An unprocessed or partial query is not an acknowledgement.
            self.state(input_name, "command-match:New file"),
            self.state(input_name, "command-match:Terminal: New terminal"),
            self.state(input_name, "command-match:Terminal: New terminal", render_pass=2),
            self.state(input_name),  # Click is queued; do not start the next operation yet.
            self.state(),
        ]
        self.text.side_effect = lambda _: self.assertEqual(self.read.call_count, 2)
        self.click.side_effect = lambda *_, **__: self.assertEqual(self.read.call_count, 6)
        self.command()
        self.assertEqual(self.read.call_count, 8)
        self.key.assert_called_once_with("p", ("Control_L", "Shift_L"))
        self.text.assert_called_once_with("Terminal: New terminal")
        self.click.assert_called_once_with(60, 30, button=1)

    def test_missing_complete_query_fails_without_click_or_return_or_retry(self):
        self.read.return_value = self.state("command-palette-input")
        with feedback_timeout():
            with self.assertRaisesRegex(AssertionError, "command-match:Terminal: New terminal"):
                self.command()
        self.click.assert_not_called()
        self.key.assert_called_once_with("p", ("Control_L", "Shift_L"))
        self.text.assert_called_once()

    def test_native_focus_is_restored_and_acknowledged_before_typing(self):
        input_name = "command-palette-input"
        matched = "command-match:Terminal: New terminal"
        self.read.side_effect = [
            self.state(input_name, window_focused=False),
            self.state(input_name, window_focused=False),
            self.state(input_name),
            self.state(input_name, matched),
            self.state(input_name, matched, render_pass=2),
            self.state(),
        ]

        def typed(_value):
            self.assertEqual(self.read.call_count, 3)
            self.assertEqual(self.focus.call_args_list, [call(0x123), call(0x123)])

        self.text.side_effect = typed
        self.command()
        self.text.assert_called_once_with("Terminal: New terminal")
        self.key.assert_called_once_with("p", ("Control_L", "Shift_L"))
        self.click.assert_called_once_with(60, 30, button=1)

    def test_unacknowledged_window_focus_fails_before_typing_or_submission(self):
        self.read.return_value = self.state("command-palette-input", window_focused=False)
        with feedback_timeout(), self.assertRaisesRegex(AssertionError, "command-palette-input"):
            self.command()
        self.text.assert_not_called()
        self.click.assert_not_called()
        self.key.assert_called_once_with("p", ("Control_L", "Shift_L"))

    def test_keyboard_palette_waits_for_complete_query_and_never_clicks(self):
        input_name = "command-palette-input"
        matched = "command-match:Terminal: New terminal"
        self.read.side_effect = [
            self.state(input_name),
            self.state(input_name),
            self.state(input_name, matched),
            self.state(input_name, matched, window_focused=False),
            self.state(input_name, matched),
            self.state(input_name),
            self.state(),
        ]

        def sent(name, *_):
            if name == "Return":
                self.assertEqual(self.read.call_count, 5)
                self.assertEqual(self.focus.call_count, 3)

        self.key.side_effect = sent
        palette_command(
            0x123, self.process, "log", "state", "Terminal: New terminal", keyboard=True
        )
        self.click.assert_not_called()
        self.key.assert_has_calls([call("p", ("Control_L", "Shift_L")), call("Return")])
        self.assertEqual(self.key.call_count, 2)

    def test_absence_checks_reject_missing_malformed_and_other_process_snapshots(self):
        self.read.side_effect = [
            FileNotFoundError(),
            "{",
            self.state(pid=41),
            self.state("still-open"),
            self.state(),
        ]
        wait_for_ui_state(
            self.process, "log", "state", lambda state: not state["buttons"], "Dialog stayed open"
        )
        self.assertEqual(self.read.call_count, 5)


class ButtonPaintTests(unittest.TestCase):
    @staticmethod
    def image(scale=1, *, fill=(210, 130, 40), background=(25, 30, 35), outline=False):
        width, height = round(110 * scale), round(30 * scale)
        pixels = bytearray(bytes(background) * width * height)
        for y in range(round(4 * scale), round(26 * scale)):
            for x in range(round(4 * scale), round(46 * scale)):
                if (
                    not outline
                    or x < 6 * scale
                    or x >= 44 * scale
                    or y < 6 * scale
                    or y >= 24 * scale
                ):
                    offset = (y * width + x) * 3
                    pixels[offset : offset + 3] = bytes(fill)
        return bytes(pixels), width, height, (4, 4, 46, 26), (55, 4, 105, 26), scale

    def test_theme_colours_and_fractional_scaling_do_not_change_fill_detection(self):
        for scale in [1, 1.25, 2]:
            for colour in [(210, 130, 40), (100, 220, 170), (240, 100, 220)]:
                self.assertGreater(button_fill_contrast(*self.image(scale, fill=colour)), 0.5)

    def test_minor_raster_differences_are_tolerated_for_an_unfilled_button(self):
        self.assertLess(button_fill_contrast(*self.image(fill=(31, 26, 43))), 0.35)

    def test_missing_fill_and_focus_outline_cannot_satisfy_the_filled_check(self):
        for options in [dict(fill=(25, 30, 35)), dict(outline=True)]:
            self.assertLess(button_fill_contrast(*self.image(**options)), 0.5)

    def test_text_pixels_do_not_masquerade_as_fill_or_corrupt_the_reference(self):
        raw, width, height, rect, reference, scale = self.image(fill=(25, 30, 35))
        pixels = bytearray(raw)
        for left in [10, 61]:
            for y in range(10, 15):
                for x in range(left, left + 25):
                    offset = (y * width + x) * 3
                    pixels[offset : offset + 3] = bytes((230, 230, 230))
        self.assertLess(button_fill_contrast(pixels, width, height, rect, reference, scale), 0.35)

    def test_a_filled_button_cannot_satisfy_the_unfilled_check(self):
        self.assertGreater(button_fill_contrast(*self.image()), 0.35)

    def test_invalid_capture_or_control_geometry_is_not_treated_as_pending_paint(self):
        raw, width, height, rect, reference, scale = self.image()
        with self.assertRaisesRegex(AssertionError, "RGB data"):
            button_fill_contrast(raw[:-1], width, height, rect, reference, scale)
        for invalid in [(-10, 0, 10, 20), (0, 0, 3, 3), (0, 0, 1000, 1000)]:
            with self.assertRaisesRegex(AssertionError, "outside"):
                button_fill_contrast(raw, width, height, invalid, reference, scale)
        with self.assertRaisesRegex(AssertionError, "display scale"):
            button_fill_contrast(raw, width, height, rect, reference, 0)

    def test_screenshot_process_has_an_explicit_deadline(self):
        with patch.dict(os.environ, DISPLAY=":fixture"), patch("ui_harness.subprocess.run") as run:
            screenshot(0x123, "paint.png", timeout=1.5)
            self.assertEqual(run.call_args.kwargs["timeout"], 1.5)
            self.assertTrue(run.call_args.kwargs["check"])


class NativeUIReadinessTests(unittest.TestCase):
    def setUp(self):
        delay = patch("ui_harness.delayed_input", side_effect=lambda _: nullcontext())
        delay.start()
        self.addCleanup(delay.stop)
        self.process = Mock(pid=42)
        self.process.poll.return_value = None
        self.ui = NativeUI(0x123, self.process, "log", "state", "/project")

    def test_debugger_readiness_requires_matching_desktop_replay_without_a_visible_panel(self):
        snapshots = [
            None,
            dict(id="owned", ready=False, phase="Starting", error=""),
            dict(id="another", ready=True, phase="Paused", error=""),
            dict(id="owned", ready=False, phase="Paused", error=""),
            dict(id="owned", ready=True, phase="Paused", error=""),
        ]
        layouts = [
            json.dumps(dict(pid=42, debugger=snapshot, buttons=[], **{"pass": index}))
            for index, snapshot in enumerate(snapshots)
        ]
        with (
            patch("ui_harness.Path.read_text", side_effect=layouts) as read,
            patch("ui_harness.time.sleep"),
            patch("ui_harness.click") as click,
            patch("ui_harness.key") as key,
        ):
            self.assertEqual(self.ui.paused_debugger("owned"), snapshots[-1])
            self.assertEqual(read.call_count, len(snapshots))
            click.assert_not_called()
            key.assert_not_called()

    def test_debugger_failure_is_reported_without_retrying_or_waiting_for_a_timeout(self):
        failure = dict(id="owned", ready=False, phase="Ended", error="Runtime view disconnected")
        with (
            patch(
                "ui_harness.Path.read_text", return_value=json.dumps(dict(pid=42, debugger=failure))
            ),
            patch("ui_harness.time.sleep") as sleep,
        ):
            with self.assertRaisesRegex(AssertionError, "Runtime view disconnected"):
                self.ui.paused_debugger("owned")
            sleep.assert_not_called()

    def test_navigation_never_sends_the_second_chord_before_leader_acknowledgement(self):
        with (
            patch("ui_harness.focus_window") as focus,
            patch.object(self.ui, "layout", return_value={"pass": 10}),
            patch.object(self.ui, "control", side_effect=AssertionError("Leader never appeared")),
            patch("ui_harness.key") as key,
        ):
            with self.assertRaisesRegex(AssertionError, "Leader never appeared"):
                self.ui.navigate("t")
            focus.assert_called_once_with(self.ui.window)
            key.assert_called_once_with("space", ("Control_L",))

    def test_navigation_acknowledges_native_focus_before_sending_a_remapped_leader(self):
        observed = Mock()
        with (
            patch("ui_harness.focus_window", observed.focus),
            patch.object(self.ui, "layout", observed.layout),
            patch.object(self.ui, "control", observed.control),
            patch.object(self.ui, "absent", observed.absent),
            patch("ui_harness.key", observed.key),
        ):
            observed.layout.side_effect = [{"pass": 10}, {"pass": 12}]
            self.ui.navigate("t", leader="F12", leader_modifiers=("Control_L", "Shift_L"))
        self.assertEqual(
            observed.mock_calls,
            [
                call.focus(self.ui.window),
                call.layout(),
                call.key("F12", ("Control_L", "Shift_L")),
                call.control("navigation-leader", after_pass=10),
                call.layout(),
                call.key("t", ()),
                call.absent("navigation-leader", after_pass=12),
            ],
        )

    def test_terminal_readiness_requires_enabled_focused_input_without_clicking(self):
        def snapshot(*, ready=False, focused=False):
            return json.dumps(
                dict(
                    pid=42,
                    **{"pass": 1},
                    buttons=[dict(name="terminal-input:owned", enabled=ready, focused=focused)],
                )
            )

        with (
            patch(
                "ui_harness.Path.read_text",
                side_effect=[snapshot(), snapshot(ready=True), snapshot(ready=True, focused=True)],
            ) as read,
            patch("ui_harness.time.sleep"),
            patch("ui_harness.click") as click,
        ):
            self.assertEqual(self.ui.terminal_input(), "terminal-input:owned")
            self.assertEqual(read.call_count, 3)
            click.assert_not_called()

    def test_visible_controls_need_no_scrolling(self):
        state = dict(self.paint_state(0), buttons=[dict(name="release", enabled=True)])
        with (
            patch.object(self.ui, "layout", return_value=state),
            patch("ui_harness.focus_window"),
            patch("ui_harness.wait_for_button", return_value=(260, 280)) as hover,
            patch("ui_harness.click") as click,
        ):
            self.ui.scroll_to_control("release", over="list-child")
            hover.assert_called_once()
            self.assertTrue(hover.call_args.kwargs["hovered"])
            click.assert_not_called()

    def test_scrolling_recovers_when_resize_reflow_hides_a_previously_visible_control(self):
        states = [
            dict(self.paint_state(0), buttons=[dict(name="copy", enabled=True)]),
            dict(self.paint_state(1), buttons=[]),
            dict(self.paint_state(2), buttons=[dict(name="copy", enabled=True)]),
        ]
        with (
            patch.object(self.ui, "layout", side_effect=states),
            patch.object(self.ui, "control", return_value=(245, 367)) as control,
            patch("ui_harness.wait_for_button", side_effect=[None, (260, 280)]) as hover,
            patch("ui_harness.focus_window"),
            patch("ui_harness.click") as click,
        ):
            self.ui.scroll_to_control("copy", over="list-child", direction="up")
            control.assert_called_once()
            self.assertEqual(control.call_args.args, ("list-child",))
            click.assert_called_once_with(245, 367, button=4)
            self.assertEqual(hover.call_count, 2)
            for attempt in hover.call_args_list:
                self.assertTrue(attempt.kwargs["hovered"])
                self.assertTrue(attempt.kwargs["missing_ok"])

    def test_scrolling_uses_the_live_anchor_and_observes_each_wheel_event(self):
        states = [
            dict(self.paint_state(0), buttons=[]),
            dict(self.paint_state(1), buttons=[dict(name="release", enabled=False)]),
            dict(self.paint_state(2), buttons=[dict(name="release", enabled=True)]),
        ]
        with (
            patch.object(self.ui, "layout", side_effect=states),
            patch.object(self.ui, "control", return_value=(245, 367)) as control,
            patch("ui_harness.wait_for_button", return_value=(260, 280)),
            patch("ui_harness.focus_window"),
            patch("ui_harness.click") as click,
        ):
            self.ui.scroll_to_control("release", over="list-child")
            self.assertEqual(control.call_args.args, ("list-child",))
            self.assertEqual(click.call_args_list, [call(245, 367, button=5)] * 2)

    def test_upward_scrolling_uses_the_same_acknowledged_input_path(self):
        states = [
            dict(self.paint_state(0), buttons=[]),
            dict(self.paint_state(1), buttons=[dict(name="refresh", enabled=True)]),
        ]
        with (
            patch.object(self.ui, "layout", side_effect=states) as layout,
            patch.object(self.ui, "control", return_value=(245, 367)),
            patch("ui_harness.wait_for_button", return_value=(260, 280)),
            patch("ui_harness.focus_window"),
            patch("ui_harness.click") as click,
        ):
            self.ui.scroll_to_control("refresh", over="list-child", direction="up")
            click.assert_called_once_with(245, 367, button=4)
            acknowledged = layout.call_args.args[0]
            self.assertFalse(acknowledged(states[0]))
            self.assertTrue(acknowledged(states[1]))
            self.assertFalse(acknowledged(dict(states[1], scrolling=True)))

    def test_scrolling_waits_for_the_previous_image_to_leave_the_viewport(self):
        target = dict(name="last-image", enabled=True)
        previous = dict(name="first-image", enabled=True)
        states = [
            dict(self.paint_state(0), buttons=[previous, target]),
            dict(self.paint_state(1), buttons=[previous, target]),
            dict(self.paint_state(2), buttons=[target]),
        ]
        with (
            patch.object(self.ui, "layout", side_effect=states),
            patch.object(self.ui, "control", return_value=(245, 367)),
            patch("ui_harness.wait_for_button", return_value=(260, 280)) as hover,
            patch("ui_harness.focus_window"),
            patch("ui_harness.click") as click,
        ):
            self.ui.scroll_to_control("last-image", over="list-child", also_absent=("first-image",))
            self.assertEqual(click.call_args_list, [call(245, 367, button=5)] * 2)
            hover.assert_called_once()

    def test_visual_background_waits_for_painted_pixels_without_a_fixed_render_delay(self):
        with (
            patch.object(
                self.ui,
                "pixels",
                side_effect=[
                    PixelImage(1, 1, b"\x00\x00\x00"),
                    PixelImage(1, 1, b"\x10\x10\x10"),
                ],
            ) as capture,
            patch("ui_harness.time.sleep"),
        ):
            background(self.ui, "theme.png", (16, 16, 16))
            self.assertEqual(capture.call_count, 2)
            capture.assert_called_with("theme.png", "pane-Editor")

    @staticmethod
    def paint_state(number, *, moved=False):
        return {
            "pid": 42,
            "pass": number,
            "size": [110, 30],
            "pixels_per_point": 1,
            "buttons": [
                dict(
                    name="toggle",
                    enabled=True,
                    hovered=False,
                    rect=[4 if not moved else 5, 4, 46, 26],
                ),
                dict(name="reference", enabled=True, hovered=False, rect=[55, 4, 105, 26]),
            ],
        }

    def test_fill_waits_for_two_captures_without_demanding_idle_repaints_or_activating_input(self):
        # A correct idle UI need not repaint after acknowledging the pointer.
        states = [self.paint_state(0)] + [self.paint_state(1)] * 6
        with (
            patch.object(self.ui, "layout", side_effect=states),
            patch("ui_harness.window_geometry", return_value=(0, 0, 110, 30)),
            patch("ui_harness.move_pointer") as move,
            patch("ui_harness.screenshot") as capture,
            patch("ui_harness.subprocess.check_output", return_value=b"pixels"),
            patch("ui_harness.button_fill_contrast", side_effect=[0.1, 0.8, 0.8]),
            patch("ui_harness.click") as click,
            patch("ui_harness.key") as key,
        ):
            self.ui.button_fill("toggle", "reference", "paint.png", filled=True)
            self.assertEqual(capture.call_count, 3)
            move.assert_called_once_with(4, 4)
            click.assert_not_called()
            key.assert_not_called()

    def test_capture_spanning_a_layout_change_is_discarded(self):
        states = [self.paint_state(number, moved=number >= 2) for number in range(7)]
        with (
            patch.object(self.ui, "layout", side_effect=states),
            patch("ui_harness.window_geometry", return_value=(0, 0, 110, 30)),
            patch("ui_harness.move_pointer"),
            patch("ui_harness.screenshot") as capture,
            patch("ui_harness.subprocess.check_output", return_value=b"pixels"),
            patch("ui_harness.button_fill_contrast", return_value=0.8) as contrast,
        ):
            self.ui.button_fill("toggle", "reference", "paint.png", filled=True)
            self.assertEqual(capture.call_count, 3)
            self.assertEqual(contrast.call_count, 2)

    def test_capture_timeout_reports_the_artifact_and_log(self):
        with (
            patch.object(self.ui, "layout", side_effect=[self.paint_state(0), self.paint_state(1)]),
            patch("ui_harness.window_geometry", return_value=(0, 0, 110, 30)),
            patch("ui_harness.move_pointer"),
            patch("ui_harness.screenshot", side_effect=subprocess.TimeoutExpired("capture", 3)),
            self.assertRaisesRegex(AssertionError, "paint.png.*log"),
        ):
            self.ui.button_fill("toggle", "reference", "paint.png", filled=True)

    def test_missing_or_stuck_fill_fails_with_contrast_and_artifact_diagnostics(self):
        for filled, contrast in [(True, 0.1), (False, 0.8)]:
            with self.subTest(filled=filled):
                ticks = iter(number / 100 for number in range(100))
                with (
                    patch("ui_harness.time.monotonic", side_effect=lambda: next(ticks)),
                    patch.object(
                        self.ui,
                        "layout",
                        side_effect=[self.paint_state(0)] + [self.paint_state(1)] * 30,
                    ),
                    patch("ui_harness.window_geometry", return_value=(0, 0, 110, 30)),
                    patch("ui_harness.move_pointer"),
                    patch("ui_harness.screenshot"),
                    patch("ui_harness.subprocess.check_output", return_value=b"pixels"),
                    patch("ui_harness.button_fill_contrast", return_value=contrast),
                    self.assertRaisesRegex(AssertionError, "contrast=.*paint.png.*log"),
                ):
                    self.ui.button_fill(
                        "toggle", "reference", "paint.png", filled=filled, timeout=0.25
                    )

    def test_complete_path_not_just_the_first_edit_is_required_before_submission(self):
        path = "folder/file with spaces.txt"
        digest = hashlib.sha256(path.encode()).hexdigest()
        with (
            patch.object(self.ui, "command") as command,
            patch.object(self.ui, "control") as control,
            patch.object(self.ui, "layout", return_value={"pass": 10}),
            patch.object(self.ui, "absent") as absent,
            patch("ui_harness.focus_window"),
            patch("ui_harness.key") as key,
            patch("ui_harness.text") as text,
        ):

            def ready(name, **_):
                if name == "file-dialog-path-value:" + digest:
                    self.assertNotIn(call("Return"), key.call_args_list)

            control.side_effect = ready
            self.ui.open_file(path)
            command.assert_called_once_with("Open file by path")
            text.assert_called_once_with(path)
            key.assert_has_calls([call("a", ("Control_L",)), call("Return")])
            self.assertIn(
                call("file-dialog-path-value:" + digest, focused=True), control.call_args_list
            )
            absolute = hashlib.sha256(("/project/" + path).encode()).hexdigest()
            control.assert_any_call("active-document:" + absolute)
            absent.assert_called_once_with("file-dialog-path", after_pass=10)

    def test_partial_or_unfocused_path_times_out_without_submitting_or_retrying(self):
        with (
            patch.object(self.ui, "command"),
            patch.object(self.ui, "control") as control,
            patch.object(self.ui, "layout", return_value={"pass": 10}),
            patch("ui_harness.focus_window"),
            patch("ui_harness.key") as key,
            patch("ui_harness.text"),
        ):

            def ready(name, **_):
                if name.startswith("file-dialog-path-value:"):
                    raise AssertionError("Complete path did not arrive")

            control.side_effect = ready
            with self.assertRaisesRegex(AssertionError, "Complete path"):
                self.ui.open_file("file.txt")
            key.assert_called_once_with("a", ("Control_L",))

    def test_absence_cannot_acknowledge_a_snapshot_from_before_the_action(self):
        states = [
            {"pid": 41, "pass": 20, "buttons": []},
            {"pid": 42, "pass": 10, "buttons": []},
            {"pid": 42, "pass": 11, "buttons": [{"name": "dialog"}]},
            {"pid": 42, "pass": 12, "buttons": []},
        ]
        with (
            patch("ui_harness.Path.read_text", side_effect=[json.dumps(s) for s in states]) as read,
            patch("ui_harness.time.sleep"),
        ):
            self.assertEqual(self.ui.absent("dialog", after_pass=10)["pass"], 12)
            self.assertEqual(read.call_count, 4)


if __name__ == "__main__":
    unittest.main()
