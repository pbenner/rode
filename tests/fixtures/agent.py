#!/usr/bin/python3 -I
"""Deterministic peer using the policy-covered system Python, independent of PATH.

Never calls a model or external service.
"""

import json
import os
import signal
import subprocess
import sys
import time
from datetime import datetime
from pathlib import Path

root = Path.cwd()
acp = False
thread_id = "thread-1"
session_id = "session-1"
counter = 0
pending = None
waiting = None
child = None
model_choices = ["fixture-fast", "fixture-deep"]
if "--managed-model" in sys.argv:
    model_choices = list(dict.fromkeys([os.environ["ANTHROPIC_MODEL"], *model_choices]))
option_values = {
    "model": model_choices[0],
    "mode": "ask",
    "effort": "low",
    "automatic": False,
}


def history_options():
    path = root / "history-fixture.json"
    return json.loads(path.read_text()) if path.exists() else {}


def advertise_commands():
    path = root / "commands-catalog.json"
    if path.exists():
        notify(
            "session/update",
            {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": json.loads(path.read_text()),
                },
            },
        )


def deleted_history():
    path = root / "history-deleted.json"
    return set(json.loads(path.read_text())) if path.exists() else set()


def response_style():
    path = root / "saved-response-style.txt"
    return path.read_text() if path.exists() else ""


def saved(identity):
    """Agent-owned history, with a deliberately foreign row to check client isolation."""
    options = history_options()
    hint = response_style()
    suffix = "\n\n" + hint if hint else ""
    title = options.get("titles", {}).get(identity, "Saved conversation " + identity + suffix)
    return {
        "id": identity,
        "sessionId": identity,
        "cwd": options.get("cwd", str(root)),
        "modelProvider": "rode_local"
        if any("model_providers.rode_local" in a for a in sys.argv)
        else "openai",
        "name": title,
        "title": title,
        "preview": options.get("previews", {}).get(
            identity, "Earlier work on this project" + suffix
        ),
        "updatedAt": options.get("updated", {}).get(identity, 1700000000),
        "status": {"type": "idle"},
    }


def controls():
    """Advertise dependent model/effort choices and a permission mode without inference."""
    options = []
    for name, category, values in [
        ("model", "model", model_choices),
        ("mode", "mode", ["ask", "code"]),
        (
            "effort",
            "thought_level",
            ["low", "high"] if option_values["model"] == "fixture-deep" else ["low"],
        ),
    ]:
        options.append(
            {
                "id": name,
                "name": name.title(),
                "category": category,
                "type": "select",
                "currentValue": option_values[name],
                "options": [{"value": value, "name": value} for value in values],
            }
        )
    options.append(
        {
            "id": "automatic",
            "name": "Automatic mode",
            "category": "mode",
            "type": "boolean",
            "currentValue": option_values["automatic"],
        }
    )
    return options


def metadata(name, text, append=False):
    """Publish complete snapshots; JSONL logs retain their separate append protocol."""
    path = root / name
    try:
        if append:
            with path.open("a") as stream:
                stream.write(text)
        else:
            pending = path.with_name(f".{path.name}.{os.getpid()}.tmp")
            try:
                pending.write_text(text)
                pending.replace(path)
            finally:
                pending.unlink(missing_ok=True)
    except OSError:
        pass


def emit(value):
    print(json.dumps(value), flush=True)


def response(request, result):
    emit({"jsonrpc": "2.0", "id": request["id"], "result": result})


def notify(method, params):
    emit({"jsonrpc": "2.0", "method": method, "params": params})


def reply(text, message_id=None):
    if acp:
        update = {
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": text},
        }
        if message_id is not None:
            update["messageId"] = message_id
        notify(
            "session/update",
            {
                "sessionId": session_id,
                "update": update,
            },
        )
    else:
        notify(
            "item/agentMessage/delta",
            {"threadId": thread_id, "itemId": message_id or f"reply-{counter}", "delta": text},
        )


def finish(text, interrupted=False):
    global waiting, child
    if child:
        child.terminate()
        child.wait()
        child = None
    reply(text)
    if acp:
        response(waiting, {"stopReason": "cancelled" if interrupted else "end_turn"})
    else:
        notify(
            "turn/completed",
            {
                "threadId": thread_id,
                "turn": {
                    "id": f"turn-{counter}",
                    "status": "interrupted" if interrupted else "completed",
                },
            },
        )
    waiting = None


try:
    for line in sys.stdin:
        request = json.loads(line)
        metadata("agent-rpc.jsonl", json.dumps(request) + "\n", append=True)
        method = request.get("method")
        params = request.get("params", {})
        if method in ("session/new", "session/load"):
            native = params.get("_meta", {}).get("claudeCode", {}).get("options", {})
            if style := native.get("settings", {}).get("outputStyle"):
                plugin = Path(native["plugins"][-1]["path"])
                name = "jackson_lamb" if style.endswith("Jackson Lamb") else "panne"
                text = (plugin / "output-styles" / (name + ".md")).read_text()
                assert "keep-coding-instructions: true" in text
                assert native["env"]["CLAUDE_CODE_SIMPLE_SYSTEM_PROMPT"] == "0"
                metadata("claude-style.json", json.dumps({"plugin": str(plugin), "coding": True}))
                if (root / "record-environment").exists():
                    metadata(
                        "claude-environment.json",
                        json.dumps(
                            {"path": os.environ["PATH"], "venv": os.environ.get("VIRTUAL_ENV")}
                        ),
                    )
        startup_error = root / "agent-startup-error"
        if method == "initialize" and startup_error.exists():
            emit(
                {
                    "id": request["id"],
                    "error": {"code": -32603, "message": startup_error.read_text()},
                }
            )
            continue
        if method in ("thread/resume", "session/load"):
            identity = params["threadId" if method == "thread/resume" else "sessionId"]
            options = history_options()
            if options.get("resume_error") == identity:
                emit(
                    {
                        "id": request["id"],
                        "error": {
                            "code": -32000,
                            "message": options.get(
                                "resume_error_message",
                                f"thread {identity} already has an active writer",
                            ),
                        },
                    }
                )
                continue
        if method == "initialize":
            if warning := history_options().get("startup_stderr"):
                print(warning, file=sys.stderr, flush=True)
            acp = "protocolVersion" in params
            if acp:
                assert request.get("jsonrpc") == "2.0", "ACP requests require JSON-RPC framing"
            response(
                request,
                {
                    "protocolVersion": 1,
                    "agentCapabilities": {}
                    if "--no-history" in sys.argv
                    else {
                        "loadSession": True,
                        "sessionCapabilities": dict(
                            {"list": {}},
                            **(
                                {"delete": {}}
                                if history_options().get("delete_supported", True)
                                else {}
                            ),
                        ),
                        "promptCapabilities": {"image": "--image-input" in sys.argv},
                        **(
                            {"auth": {"status": {}}}
                            if history_options().get("auth_status_supported", True)
                            else {}
                        ),
                    },
                    "authMethods": [{"id": "fixture-login", "name": "Fixture sign-in"}],
                }
                if acp
                else {
                    "userAgent": "fixture",
                    "codexHome": history_options().get(
                        "codex_home",
                        str(
                            Path(
                                os.environ.get("CODEX_HOME", str(Path.home() / ".codex"))
                            ).resolve()
                        ),
                    ),
                },
            )
            if acp and history_options().get("auth_status_supported", True):
                notify(
                    "auth/status_update",
                    {"state": history_options().get("auth_state", "authenticated")},
                )
        elif method == "auth/status":
            options = history_options()
            if options.get("auth_status_error"):
                emit(
                    {
                        "id": request["id"],
                        "error": {
                            "code": options["auth_status_error"],
                            "message": "Account check failed",
                        },
                    }
                )
            else:
                response(request, {"state": options.get("auth_state", "authenticated")})
        elif method == "account/read":
            options = history_options()
            if not options.get("account_read_supported", True):
                emit({"id": request["id"], "error": {"code": -32601, "message": "Unknown method"}})
                continue
            mode = options.get("auth_mode", "chatgpt")
            response(
                request,
                {
                    "account": {"type": mode} if mode else None,
                    "requiresOpenaiAuth": options.get("requires_auth", True),
                },
            )
        elif method == "config/read":
            assert params["cwd"] == str(root), params
            options = history_options()
            if options.get("config_read_error"):
                emit(
                    {
                        "id": request["id"],
                        "error": {"code": -32000, "message": "Codex configuration unavailable"},
                    }
                )
            else:
                response(
                    request,
                    {
                        "config": {
                            "developer_instructions": options.get("developer_instructions", "")
                        }
                    },
                )
        elif method in ("thread/start", "session/new"):
            assert params["cwd"] == str(root), params
            try:
                (root.parent / "private.txt").read_text()
                private_readable = True
            except OSError:
                private_readable = False
            metadata(
                "agent-scope.json",
                json.dumps(
                    {
                        "cwd": str(root),
                        "python": os.environ.get("VIRTUAL_ENV"),
                        "private_visible": (root.parent / "private.txt").exists(),
                        "private_readable": private_readable,
                        "argv": sys.argv[1:],
                    }
                ),
            )
            result = {"thread": {"id": thread_id}}
            if acp:
                result = {"sessionId": session_id}
                result["configOptions"] = controls()
                advertise_commands()
            response(request, result)
        elif method in ("thread/list", "session/list"):
            assert params.get("cwd", str(root)) == str(root)
            options = history_options()
            if options.get("refresh_error") and deleted_history():
                emit(
                    {
                        "id": request["id"],
                        "error": {"code": -32000, "message": "List refresh failed"},
                    }
                )
                continue
            if params.get("archived"):
                rows = [saved("archived-1")] if options.get("archived") else []
                next_cursor = None
            elif options.get("count"):
                start = int(params.get("cursor", "0"))
                stop = min(start + 32, options["count"])
                rows = [saved(f"saved-{n}") for n in range(start, stop)]
                next_cursor = str(stop) if stop < options["count"] else None
                if not start:
                    rows.insert(0, dict(saved("foreign"), cwd=str(root.parent)))
            elif params.get("cursor"):
                rows = [saved("saved-2")]
                next_cursor = None
            else:
                foreign = dict(saved("foreign"), cwd=str(root.parent))
                rows = [foreign, saved("saved-1"), saved("saved-1")]
                if options.get("include_open"):
                    rows.append(saved(session_id if acp else thread_id))
                next_cursor = "history-page-2"
            if options.get("repeat_cursor"):
                next_cursor = "history-page-2"
            for row in rows:
                if options.get("wrong_root"):
                    row["cwd"] = str(root.parent)
                if row["id"] in options.get("active", []):
                    row["status"] = {"type": "active"}
                if row["id"] in options.get("other_provider", []):
                    row["modelProvider"] = "rode_local"
            rows = [row for row in rows if row["id"] not in deleted_history()]
            response(
                request,
                {
                    "sessions" if acp else "data": rows,
                    "nextCursor": next_cursor,
                },
            )
            if options.get("exit_after_list"):
                break
        elif method == "thread/read":
            row = saved(params["threadId"])
            options = history_options()
            if row["id"] in deleted_history() or options.get("read_error") == row["id"]:
                emit(
                    {"id": request["id"], "error": {"code": -32600, "message": "Thread not found"}}
                )
                continue
            if parent := options.get("parents", {}).get(row["id"]):
                row["parentThreadId"] = parent
            if "--wrong-history-root" in sys.argv:
                row["cwd"] = str(root.parent)
            if options.get("wrong_root"):
                row["cwd"] = str(root.parent)
            if row["id"] in options.get("active", []):
                row["status"] = {"type": "active"}
            response(request, {"thread": row})
        elif method in ("thread/delete", "session/delete"):
            options = history_options()
            identity = params["sessionId" if acp else "threadId"]
            if not options.get("delete_supported", True):
                emit(
                    {
                        "id": request["id"],
                        "error": {"code": -32601, "message": "Deletion unsupported"},
                    }
                )
            elif options.get("delete_error") == identity:
                emit(
                    {
                        "id": request["id"],
                        "error": {
                            "code": -32000,
                            "message": options.get("delete_error_message", "Delete failed"),
                        },
                    }
                )
            else:
                removed = {identity}
                if options.get("cascade") and not acp:
                    parents = options.get("parents", {})
                    while (
                        children := {
                            child for child, parent in parents.items() if parent in removed
                        }
                        - removed
                    ):
                        removed |= children
                deleted = deleted_history() | removed
                metadata("history-deleted.json", json.dumps(sorted(deleted)))

                def deleted_notifications():
                    if not acp:
                        for removed_id in sorted(removed):
                            notify("thread/deleted", {"threadId": removed_id})
                            if options.get("duplicate_notifications"):
                                notify("thread/deleted", {"threadId": removed_id})

                if options.get("notifications_first"):
                    deleted_notifications()
                if options.get("missing_delete"):
                    emit(
                        {
                            "id": request["id"],
                            "error": {"code": -32002, "message": "Session not found"},
                        }
                    )
                else:
                    response(request, {})
                if not options.get("notifications_first"):
                    deleted_notifications()
        elif method == "thread/resume":
            thread_id = params["threadId"]
            response(request, {"thread": saved(thread_id)})
        elif method == "thread/turns/list":
            assert params["threadId"] == thread_id
            total = history_options().get("history_turns", 2)
            n = int(params["cursor"]) if params.get("cursor") else total
            hint = response_style()
            content = [{"type": "text", "text": f"Earlier question {n}"}]
            if hint:
                if n == 1:
                    content[0]["text"] += "\n\n" + hint
                else:
                    content.append({"type": "text", "text": hint})
            replay_tools = [
                dict(
                    id=f"replayed-tool-{n}-{i}",
                    type="commandExecution",
                    command="fixture tool",
                    aggregatedOutput="Saved tool output",
                )
                for i in range(history_options().get("replay_tools", 0))
            ]
            response(
                request,
                {
                    "data": [
                        {
                            "id": f"saved-turn-{n}",
                            "items": [
                                {
                                    "id": f"user-{n}",
                                    "type": "userMessage",
                                    "content": content,
                                },
                                {
                                    "id": f"tool-{n}",
                                    "type": "commandExecution",
                                    "command": "pwd",
                                    "aggregatedOutput": "Saved tool output\n"
                                    + "x" * history_options().get("replay_bytes", 0)
                                    if history_options().get("replay_bytes")
                                    else str(root),
                                },
                                {
                                    "id": f"agent-{n}",
                                    "type": "agentMessage",
                                    "text": f"Earlier answer {n}",
                                },
                                *replay_tools,
                            ],
                        }
                    ],
                    "nextCursor": str(n - 1) if n > 1 else None,
                },
            )
        elif method == "session/load":
            session_id = params["sessionId"]
            if "--wait-history" in sys.argv:
                continue
            for n in range(1, history_options().get("history_turns", 2) + 1):
                for kind, content in (
                    ("user_message_chunk", f"Earlier question {n}"),
                    ("agent_message_chunk", f"Earlier answer {n}"),
                ):
                    chunks = [content]
                    hint = response_style()
                    if kind == "user_message_chunk" and hint:
                        # Replayed text blocks can be coalesced and fragmented by ACP peers.
                        chunks += ["\n" + hint[: len(hint) // 2], hint[len(hint) // 2 :]]
                    for chunk in chunks:
                        notify(
                            "session/update",
                            {
                                "sessionId": session_id,
                                "update": {
                                    "sessionUpdate": kind,
                                    "messageId": f"{kind}-{n}",
                                    "content": {"type": "text", "text": chunk},
                                },
                            },
                        )
                for i in range(history_options().get("replay_tools", 0)):
                    notify(
                        "session/update",
                        dict(
                            sessionId=session_id,
                            update=dict(
                                sessionUpdate="tool_call",
                                toolCallId=f"replayed-tool-{n}-{i}",
                                status="completed",
                            ),
                        ),
                    )
            advertise_commands()
            response(request, {"configOptions": controls()})
        elif method == "skills/list":
            assert params["cwds"] == [str(root)], params
            options = history_options()
            if options.get("skills_error"):
                emit(
                    {
                        "id": request["id"],
                        "error": {
                            "code": options["skills_error"],
                            "message": "Skill discovery unavailable",
                        },
                    }
                )
            else:
                path = root / "skills-catalog.json"
                skills = json.loads(path.read_text()) if path.exists() else []
                response(request, {"data": [{"cwd": str(root), "skills": skills, "errors": []}]})
        elif method == "model/list":
            if (root / "model-catalog-error").exists():
                emit(
                    {"id": request["id"], "error": {"code": -32601, "message": "No model catalog"}}
                )
                continue
            if (root / "model-catalog.json").exists():
                models = json.loads((root / "model-catalog.json").read_text())
                if history_options().get("model_cache"):
                    cache = (
                        Path(os.environ.get("CODEX_HOME", str(Path.home() / ".codex")))
                        / "models_cache.json"
                    )
                    cached = json.loads(cache.read_text()) if cache.exists() else {}
                    fetched = cached.get("fetched_at")
                    if (
                        fetched
                        and time.time()
                        - datetime.fromisoformat(fetched.replace("Z", "+00:00")).timestamp()
                        < 300
                    ):
                        models = cached["models"]
                    else:
                        cache.write_text(
                            json.dumps({"fetched_at": "2099-01-01T00:00:00Z", "models": models})
                        )
                response(
                    request,
                    {
                        "data": models,
                        "nextCursor": None,
                    },
                )
                continue
            models = (
                []
                if params.get("cursor")
                else [
                    {
                        "id": "fixture-fast",
                        "model": "fixture-fast",
                        "displayName": "Fixture Fast",
                        "isDefault": True,
                        "supportedReasoningEfforts": [
                            {"reasoningEffort": "low", "description": "Less reasoning"}
                        ],
                    },
                    {"id": "hidden", "model": "hidden", "hidden": True},
                ]
            )
            if params.get("cursor"):
                models = [
                    {
                        "id": "fixture-deep",
                        "model": "fixture-deep",
                        "displayName": "Fixture Deep",
                        "supportedReasoningEfforts": [
                            {"reasoningEffort": "low"},
                            {"reasoningEffort": "high"},
                        ],
                    }
                ]
            response(
                request,
                {"data": models, "nextCursor": None if params.get("cursor") else "second-page"},
            )
        elif method == "session/set_config_option":
            name = params["configId"]
            valid = next(option for option in controls() if option["id"] == name)
            if "--wait-controls" in sys.argv:
                continue
            # Hold the reply until the UI has observed pending controls. This
            # exercises a delayed acknowledgement without a scheduling race.
            if (root / "slow-controls").exists():
                with (root / "slow-controls").open("rb", buffering=0) as gate:
                    assert gate.read(1) == b"!"
            if valid["type"] == "boolean":
                assert params["type"] == "boolean" and isinstance(params["value"], bool)
            else:
                assert params["value"] in [option["value"] for option in valid["options"]]
            if "--ignore-controls" not in sys.argv:
                option_values[name] = params["value"]
            response(request, {"configOptions": controls()})
        elif method in ("turn/start", "session/prompt"):
            if acp and history_options().get("auth_state") == "unauthenticated":
                emit(
                    {
                        "id": request["id"],
                        "error": {"code": -32000, "message": "Authentication required"},
                    }
                )
                continue
            counter += 1
            waiting = request
            content = params.get("prompt", params.get("input"))
            message = content[0]["text"]
            if not acp:
                response(request, {"turn": {"id": f"turn-{counter}"}})
            if message == "try-write":
                try:
                    (root / "blocked.txt").write_text("must be blocked in read-only mode")
                    finish("Write succeeded.")
                except OSError:
                    finish("Write blocked by the project sandbox.")
            elif message == "wait":
                child = subprocess.Popen(
                    [
                        sys.executable,
                        "-c",
                        "import time; time.sleep(60)",
                        str(root / "agent-child.pid"),
                    ]
                )
                (root / "agent-child.pid").write_text(str(child.pid))
                reply("Working on a long task…")
            elif message == "queue-gated":
                (root / "queue-started").touch()
                while not (root / "queue-continue").exists():
                    time.sleep(0.05)
                finish("Queued gate released.")
            elif message == "approve":
                pending = "approval"
                emit(
                    {
                        "id": 400,
                        "method": "session/request_permission"
                        if acp
                        else "item/commandExecution/requestApproval",
                        "params": {
                            "sessionId": session_id,
                            "threadId": thread_id,
                            "turnId": f"turn-{counter}",
                            "itemId": "tool-1",
                            "command": "create approved.txt",
                            "toolCall": {"title": "Create approved.txt"},
                            "options": [
                                {"optionId": "yes", "name": "Allow once", "kind": "allow_once"},
                                {"optionId": "no", "name": "Decline", "kind": "reject_once"},
                            ],
                        },
                    }
                )
            elif message in ("async-question", "async-question-finished"):
                notify(
                    "item/completed",
                    {
                        "threadId": thread_id,
                        "turnId": f"turn-{counter}",
                        "item": {
                            "id": f"async-question-{counter}",
                            "type": "agentMessage",
                            "text": "I need your sandbox network setting.",
                            "questions": [
                                {
                                    "title": "Is network access enabled?",
                                    "options": ["Enabled", "Disabled"],
                                },
                                {"title": "Which setting should I use?"},
                            ],
                        },
                    },
                )
                metadata("async-work-continued", "yes")
                if message == "async-question-finished":
                    finish("The independent work finished. The question still needs an answer.")
                else:
                    reply("Independent work is continuing while you answer.")
            elif message.startswith("Answers to your questions:"):
                metadata("async-answers.json", json.dumps(content))
                finish("The answer reached a new turn.")
            elif message == "question":
                pending = "question"
                emit(
                    {
                        "id": 401,
                        "method": "item/tool/requestUserInput",
                        "params": {
                            "threadId": thread_id,
                            "turnId": f"turn-{counter}",
                            "itemId": "question-1",
                            "isBlocking": True,
                            "questions": [
                                {
                                    "id": "test_mode",
                                    "header": "Tests",
                                    "question": "Which tests?",
                                    "options": [
                                        {"label": "All", "description": "Run the full suite"}
                                    ],
                                }
                            ],
                        },
                    }
                )
            elif message == "bad-protocol":
                print("this is not JSON-RPC", flush=True)
            elif message == "overflow":
                # A real oversized JSON frame, rather than malformed stdout.
                reply("x" * (32 * 1024 * 1024))
            elif message == "large-output":
                # Diagnostics have no framing contract or trailing newline.
                sys.stderr.write("startup noise " * 180000)
                sys.stderr.write("\napply_patch verification failed: source changed 界🦀")
                sys.stderr.flush()
                output = "apply_patch verification failed: source changed\n" + "x" * (
                    5 * 1024 * 1024
                )
                if acp:
                    notify(
                        "session/update",
                        {
                            "sessionId": session_id,
                            "update": {
                                "sessionUpdate": "tool_call_update",
                                "toolCallId": "large-tool",
                                "title": "Fixture patch",
                                "status": "failed",
                                "rawOutput": output,
                            },
                        },
                    )
                else:
                    notify(
                        "item/completed",
                        {
                            "threadId": thread_id,
                            "turnId": f"turn-{counter}",
                            "item": {
                                "type": "commandExecution",
                                "id": "large-tool",
                                "command": "Fixture patch",
                                "aggregatedOutput": output,
                                "exitCode": 1,
                            },
                        },
                    )
                finish("Large tool output handled; patch failure remains visible.")
            elif message == "history-burst" and not acp:
                # Evict earlier prompts from the bounded display transcript.
                for index in range(140):
                    notify(
                        "item/commandExecution/outputDelta",
                        {"itemId": f"history-tool-{index}", "delta": "Fixture tool output"},
                    )
                finish("History burst complete.")
            elif message == "exit":
                finish("Last reply before exit.")
                break
            elif message == "markdown-tables":
                # The sample ends without a newline. A later message's heading
                # must not be joined to the closing fence and become literal code.
                reply("```markdown\n**literal example**\n```", message_id=f"example-{counter}")
                for line in (root / "markdown-response.md").read_text().splitlines(keepends=True):
                    reply(line, message_id=f"reply-{counter}")
                finish("")
            else:
                if message == "rewrite":
                    (root / "main.py").write_text("# written by the agent\n")
                (root / "agent-created.txt").write_text(message)
                reply("Project agent response: ")
                finish(f"{message} (turn {counter}).\n\n```python\nprint('hello')\n```")
        elif method == "turn/steer":
            assert params["expectedTurnId"] == f"turn-{counter}"
            metadata("async-answers.json", json.dumps(params["input"]))
            response(request, {"turnId": f"turn-{counter}"})
            finish("The answer reached the active turn.")
        elif method in ("turn/interrupt", "session/cancel"):
            if "id" in request:
                response(request, {})
            finish("Task stopped.", interrupted=True)
        elif method is None and pending:
            if pending == "approval":
                result = request["result"]
                if (
                    result.get("decision") == "cancel"
                    or result.get("outcome", {}).get("outcome") == "cancelled"
                ):
                    pending = None
                    continue
                allowed = (
                    result.get("decision") == "accept"
                    or result.get("outcome", {}).get("optionId") == "yes"
                )
                if allowed:
                    (root / "approved.txt").write_text("approved")
                finish("Approved." if allowed else "Declined.")
            else:
                (root / "answers.json").write_text(json.dumps(request["result"]))
                finish("Answer received.")
            pending = None
        elif method == "initialized":
            pass
        elif method:
            response(request, {})
finally:
    if child:
        try:
            os.kill(child.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
