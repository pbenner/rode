"""Exercise bridge accounting without requiring an installed Jupyter kernel."""

import contextlib
import io
import json
import sys
import unittest

bridge = {"__name__": "rode_notebook_bridge_test"}
exec(compile(sys.argv[1], "notebook_kernel.py", "exec"), bridge)
limits = {"bytes": 2048, "overhead": 128, "chunk_chars": 32, "message": 4096, "max_bytes": 4096}


class Manager:
    def __init__(self):
        self.interrupts = 0

    def interrupt_kernel(self):
        self.interrupts += 1


class Client:
    def __init__(self, events):
        self.events = iter(events)

    def execute(self, *_args, **_kwargs):
        return "execution"

    def get_iopub_msg(self, **_kwargs):
        kind, content = next(self.events)
        return {
            "parent_header": {"msg_id": "execution"},
            "msg_type": kind,
            "content": content,
        }

    def get_shell_msg(self, **_kwargs):
        return {"parent_header": {"msg_id": "execution"}, "content": {"status": "ok"}}


class OutputPolicy(unittest.TestCase):
    def test_ram_allowance_is_captured_per_execution_and_rejects_invalid_requests(self):
        policy = dict(
            limits,
            bytes=2 * 1024 * 1024,
            message=2 * 1024 * 1024,
            max_bytes=4 * 1024**4,
            chunk_chars=65536,
        )
        for allowance, warning in [
            (1024 * 1024, True),
            (2 * 1024 * 1024, False),
            (4 * 1024**4, False),
        ]:
            manager = Manager()
            client = Client(
                [("stream", {"text": "x" * (1536 * 1024)}), ("status", {"execution_state": "idle"})]
            )
            stream = io.StringIO()
            with contextlib.redirect_stdout(stream):
                bridge["execute"](
                    manager,
                    client,
                    {"id": 17, "code": "print(value)", "output_budget": allowance},
                    policy,
                )
            events = [json.loads(line) for line in stream.getvalue().splitlines()]
            self.assertEqual(any(event["kind"] == "warning" for event in events), warning)
            self.assertEqual(events[-1]["status"], "ok")
            self.assertEqual(manager.interrupts, 0)
        for invalid in [False, 0, -1, 4 * 1024**4 + 1]:
            with self.assertRaises(ValueError):
                bridge["execute"](
                    Manager(), Client([]), {"id": 17, "code": "", "output_budget": invalid}, policy
                )

    def test_stream_fragments_share_one_record_and_match_json_byte_accounting(self):
        budget = bridge["OutputBudget"](dict(limits, bytes=1024 * 1024))
        joined = ""
        for fragment in ["日", "🦀", "\n", '"', "\\"] * 70:
            output = dict(output_type="stream", name="stdout", text=fragment)
            self.assertTrue(budget.accept(output, None, False), budget.reason)
            joined += fragment
        retained = dict(output_type="stream", name="stdout", text=joined)
        size = len(bridge["compact"](retained).encode("utf-8"))
        self.assertEqual(len(budget.entries), 1)
        self.assertEqual(budget.entries[0][0], size + limits["overhead"])
        for output in [
            dict(output_type="stream", name="stderr", text="error"),
            dict(output_type="display_data", data={"text/plain": "result"}),
            dict(output_type="stream", name="stdout", text="after display"),
        ]:
            self.assertTrue(budget.accept(output, None, False), budget.reason)
        # Record count is not a separate retention limit.
        for _ in range(350):
            self.assertTrue(
                budget.accept(
                    dict(output_type="display_data", data={"text/plain": "small"}), None, False
                )
            )
        self.assertEqual(len(budget.entries), 354)

    def test_updates_replace_and_clear_reclaims_retained_bytes(self):
        budget = bridge["OutputBudget"](limits)
        image = {"output_type": "display_data", "data": {"image/png": "a" * 1200}}
        self.assertTrue(budget.accept(image, "plot", False))
        for _ in range(20):
            self.assertTrue(budget.accept(image, "plot", True))
        before = list(budget.entries)
        self.assertFalse(budget.accept(image, "other", False))
        self.assertEqual(budget.entries, before)
        self.assertFalse(budget.accept({"text": "x" * 3000}, None, False, clear=True))
        self.assertEqual(budget.entries, before)
        self.assertTrue(budget.accept(image, "other", False, clear=True))
        self.assertEqual(len(budget.entries), 1)
        budget.clear()
        self.assertEqual(budget.entries, [])

    def test_large_unicode_output_fragments_preserve_the_complete_event(self):
        output = {"data": {"image/png": "a" * 1200, "text/plain": "日本語 🦀"}}
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            bridge["emit_output"](limits, id=17, output=output, update=False, display_id="plot")
        chunks = [json.loads(line) for line in stream.getvalue().splitlines()]
        self.assertTrue(all(chunk["kind"] == "output_chunk" for chunk in chunks))
        self.assertTrue(chunks[-1]["last"])
        result = json.loads("".join(chunk["data"] for chunk in chunks))
        self.assertEqual(result["output"], output)

    def test_limits_omit_only_rejected_output_without_interrupting_the_cell(self):
        client = Client(
            [
                ("stream", {"text": "earlier output"}),
                ("stream", {"text": "x" * 3000}),
                ("stream", {"text": "later output"}),
                ("stream", {"text": "x" * 4000}),
                ("clear_output", {"wait": True}),
                ("stream", {"text": "x" * 3000}),
                ("display_data", {"data": {"image/png": "a" * 1200}}),
                ("status", {"execution_state": "idle"}),
            ]
        )
        manager = Manager()
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            bridge["execute"](manager, client, {"id": 17, "code": "print(value)"}, limits)
        events = [json.loads(line) for line in stream.getvalue().splitlines()]
        self.assertEqual(manager.interrupts, 0)
        self.assertFalse(bridge["closed"].is_set())
        self.assertEqual(events[-1]["status"], "ok")
        self.assertEqual(sum(event["kind"] == "warning" for event in events), 1)
        self.assertEqual(sum(event["kind"] == "clear" for event in events), 1)
        outputs, pending = [], ""
        for event in events:
            if event["kind"] == "output":
                outputs.append(event["output"])
            elif event["kind"] == "output_chunk":
                pending += event["data"]
                if event["last"]:
                    outputs.append(json.loads(pending)["output"])
                    pending = ""
        self.assertEqual(outputs[0]["text"], "earlier output")
        self.assertEqual(outputs[1]["text"], "later output")
        self.assertEqual(outputs[2]["data"]["image/png"], "a" * 1200)
        warning = next(event["message"] for event in events if event["kind"] == "warning")
        self.assertIn("output RAM allowance", warning)
        self.assertIn("Computation continues", warning)

    def test_immediate_clear_replaces_a_pending_deferred_clear(self):
        manager = Manager()
        client = Client(
            [
                ("stream", {"text": "old"}),
                ("clear_output", {"wait": True}),
                ("clear_output", {"wait": False}),
                ("stream", {"text": "new"}),
                ("status", {"execution_state": "idle"}),
            ]
        )
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            bridge["execute"](manager, client, {"id": 18, "code": "clear_output()"}, limits)
        events = [json.loads(line) for line in stream.getvalue().splitlines()]
        self.assertEqual(sum(event["kind"] == "clear" for event in events), 1)
        self.assertEqual(events[-1]["status"], "ok")
        self.assertEqual(manager.interrupts, 0)


class WidgetProtocol(unittest.TestCase):
    def setUp(self):
        self.widgets = bridge["Widgets"](None, dict(limits, bytes=8 * 1024 * 1024))

    def message(self, kind, model, state=None, buffers=None, paths=None):
        return dict(
            msg_type=kind,
            content=dict(
                comm_id=model,
                target_name="jupyter.widget",
                data=dict(method="update", state=state or {}, buffer_paths=paths or []),
            ),
            buffers=buffers or [],
        )

    def test_frontend_changes_work_without_echoes_and_ignore_older_echo_updates(self):
        from types import SimpleNamespace

        sent = []
        self.widgets.client = SimpleNamespace(
            session=SimpleNamespace(msg=lambda kind, content: dict(kind=kind, content=content)),
            shell_channel=SimpleNamespace(send=sent.append),
        )
        self.widgets.handle(
            self.message("comm_open", "slider", {"_model_name": "IntSliderModel", "value": 0})
        )
        for value in (1, 2):
            self.widgets.send(
                dict(comm_id="slider", data=dict(method="update", state={"value": value}))
            )
        self.assertEqual(self.widgets.models["slider"]["state"]["value"], 2)
        echo = self.message("comm_msg", "slider", {"value": 1})
        echo["content"]["data"]["method"] = "echo_update"
        self.widgets.handle(echo)
        self.assertEqual(self.widgets.models["slider"]["state"]["value"], 2)
        self.widgets.handle(self.message("comm_msg", "slider", {"value": 3}))
        self.assertEqual(self.widgets.models["slider"]["state"]["value"], 3)
        self.assertEqual(len(sent), 2)

    def test_malformed_optional_widget_data_does_not_break_other_outputs(self):
        for data in [
            None,
            "ordinary text",
            {},
            {bridge["WIDGET_VIEW"]: None},
            {bridge["WIDGET_VIEW"]: "bad view"},
        ]:
            output = dict(output_type="display_data", data=data)
            self.assertIsNone(self.widgets.decorate(output))
            self.assertEqual(output["data"], data)
        for data in [None, [], "invalid"]:
            event = self.message("comm_open", "bad")
            event["content"]["data"] = data
            self.assertTrue(self.widgets.handle(event))
        self.assertEqual(self.widgets.used, 0)

    def test_lowering_the_budget_keeps_nongrowing_updates_and_display_metadata(self):
        widgets = self.widgets
        widgets.handle(
            self.message(
                "comm_open",
                "root",
                {"_model_name": "LabelModel", "value": "x" * 4000, "counter": 0},
            )
        )
        original = dict(
            output_type="display_data",
            metadata={"custom": "preserve me"},
            data={bridge["WIDGET_VIEW"]: {"model_id": "root"}},
        )
        widgets.decorate(original)
        used = widgets.used
        widgets.limits = dict(widgets.limits, bytes=100)
        widgets.handle(self.message("comm_msg", "root", {"counter": 1}))
        self.assertEqual(widgets.used, used)
        self.assertEqual(widgets.models["root"]["state"]["counter"], 1)
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            widgets.flush()
        chunks = [json.loads(line) for line in stream.getvalue().splitlines()]
        event = json.loads("".join(chunk["data"] for chunk in chunks))
        self.assertEqual(event["output"]["metadata"], original["metadata"])

    def test_buffers_partial_updates_graph_links_and_closed_comms(self):
        widgets = self.widgets
        for model, state in [
            ("picture", {"_model_name": "ImageModel", "format": "png"}),
            ("play", {"_model_name": "PlayModel", "value": 0}),
            ("slider", {"_model_name": "IntSliderModel", "value": 0}),
            (
                "root",
                {"_model_name": "VBoxModel", "children": ["IPY_MODEL_picture", "IPY_MODEL_play"]},
            ),
            (
                "link",
                {
                    "_model_name": "LinkModel",
                    "source": ["IPY_MODEL_play", "value"],
                    "target": ["IPY_MODEL_slider", "value"],
                },
            ),
            ("unrelated", {"_model_name": "IntSliderModel"}),
        ]:
            widgets.handle(self.message("comm_open", model, state))
        pixels = b"\x89PNG" + b"x" * (2 * 1024 * 1024)
        widgets.handle(
            self.message("comm_msg", "picture", buffers=[memoryview(pixels)], paths=[["value"]])
        )
        output = dict(
            output_type="display_data", data={bridge["WIDGET_VIEW"]: {"model_id": "root"}}
        )
        self.assertEqual(widgets.decorate(output), "rode-widget:root")
        graph = output["data"][bridge["WIDGET_STATE"]]["state"]
        self.assertEqual(set(graph), {"root", "picture", "play", "slider", "link"})
        self.assertEqual(
            graph["picture"]["buffers"][0]["data"], bridge["base64"].b64encode(pixels).decode()
        )
        widgets.handle(self.message("comm_msg", "picture", {"width": "320"}))
        self.assertEqual(widgets.models["picture"]["buffers"], graph["picture"]["buffers"])
        widgets.handle(
            self.message("comm_msg", "picture", buffers=[b"replacement"], paths=[["value"]])
        )
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            widgets.flush()
        chunks = [json.loads(line) for line in stream.getvalue().splitlines()]
        event = json.loads("".join(chunk["data"] for chunk in chunks))
        self.assertEqual(event["id"], 0)
        self.assertTrue(event["update"])
        self.assertEqual(event["display_id"], "rode-widget:root")
        self.assertEqual(len(widgets.models["picture"]["buffers"]), 1)
        widgets.handle(self.message("comm_close", "picture"))
        self.assertNotIn("picture", widgets.graph("root"))
        widgets.handle(self.message("comm_close", "play"))
        widgets.handle(self.message("comm_close", "slider"))
        widgets.handle(self.message("comm_close", "link"))
        widgets.handle(self.message("comm_close", "root"))
        widgets.handle(self.message("comm_close", "unrelated"))
        self.assertEqual(widgets.used, 0)

    def test_invalid_buffers_and_over_budget_updates_preserve_the_last_state(self):
        widgets = self.widgets
        widgets.handle(self.message("comm_open", "picture", {"_model_name": "ImageModel"}))
        original = widgets.models["picture"]
        for paths in [[[]], [[[]]], [[False]], [list(range(33))]]:
            widgets.handle(self.message("comm_msg", "picture", buffers=[b"pixels"], paths=paths))
            self.assertEqual(widgets.models["picture"], original)
        widgets.limits = dict(widgets.limits, bytes=128)
        with contextlib.redirect_stdout(io.StringIO()):
            widgets.handle(
                self.message("comm_msg", "picture", buffers=[b"x" * 1024], paths=[["value"]])
            )
        self.assertEqual(widgets.models["picture"], original)


unittest.main(argv=[sys.argv[0]])
