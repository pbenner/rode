#!/usr/bin/python3
"""Deterministic Colibri/vLLM/Ollama HTTP/ACP peer; no model download or GPU required."""

import argparse
import json
import os
import socket
import subprocess
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def publish(path, value):
    """Existence acknowledges a complete JSON record, including under heavy load."""
    pending = path.with_suffix(".pending")
    pending.write_text(json.dumps(value))
    pending.replace(path)


def server():
    ollama = sys.argv[1:] == ["serve"]
    vllm = "VLLM_API_KEY" in os.environ
    parser = argparse.ArgumentParser()
    parser.add_argument("serve")
    if not ollama:
        parser.add_argument("model" if vllm else "--model", type=Path)
        parser.add_argument("--host")
        parser.add_argument("--port", type=int)
    if vllm:
        parser.add_argument("--served-model-name", dest="model_id", required=True)
        parser.add_argument("--max-model-len", dest="ctx", required=True)
        parser.add_argument("--generation-config", choices=["vllm"], required=True)
        parser.add_argument("--override-generation-config", type=json.loads, required=True)
        parser.add_argument("--tensor-parallel-size", type=int, required=True)
        parser.add_argument("--distributed-executor-backend", choices=["mp"], required=True)
        parser.add_argument("--gpu-memory-utilization", type=float, required=True)
        parser.add_argument("--dtype", required=True)
        parser.add_argument("--enable-auto-tool-choice", action="store_true", required=True)
        parser.add_argument("--tool-call-parser", required=True)
        parser.add_argument("--reasoning-parser")
    elif not ollama:
        parser.add_argument("--model-id")
        parser.add_argument("--ctx")
        parser.add_argument("--ngen")
        parser.add_argument("--gpu")
    args = parser.parse_args()
    if ollama:
        args.host, port = os.environ["OLLAMA_HOST"].rsplit(":", 1)
        args.port = int(port)
        args.model = Path(os.environ["OLLAMA_MODELS"])
        args.model_id = "fixture:latest"
        args.ctx = os.environ["OLLAMA_CONTEXT_LENGTH"]
        args.gpu = "none" if os.environ.get("OLLAMA_LLM_LIBRARY") == "cpu" else "auto"
        assert args.host == "127.0.0.1" and args.port != 11434
        assert os.environ["OLLAMA_NO_CLOUD"] == "1"
        assert os.environ["OLLAMA_NOPRUNE"] == "1"
        assert os.environ["OLLAMA_KEEP_ALIVE"] == "-1"
        assert os.environ["OLLAMA_NUM_PARALLEL"] == "1"
    child = subprocess.Popen([sys.executable, "-c", "import signal; signal.pause()"])
    if vllm:
        args.gpu = "none" if os.environ.get("CUDA_VISIBLE_DEVICES") == "" else "auto"
    key = None if ollama else os.environ["VLLM_API_KEY" if vllm else "COLI_API_KEY"]
    publish(
        args.model / "worker.json",
        {
            "pid": os.getpid(),
            "visible": os.environ.get("CUDA_VISIBLE_DEVICES"),
            "job": os.environ.get("SLURM_JOB_ID"),
            "gpu": args.gpu,
            "backend": "ollama" if ollama else "vllm" if vllm else "colibri",
            "child_pid": child.pid,
            "args": vars(args) | {"model": str(args.model)},
        },
    )
    if not ollama and not vllm and (args.model / "no-gpu").exists():
        print("[qtier] no visible CUDA devices -> CPU path", file=sys.stderr, flush=True)

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def reply(self, body, status=200):
            data = json.dumps(body).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            if (
                not ollama
                and not (vllm and self.path == "/health")
                and self.headers.get("Authorization") != "Bearer " + key
            ):
                return self.reply({"error": "unauthorized"}, 401)
            if (args.model / "delay-ready").exists() and not (args.model / "model-ready").exists():
                return self.reply({"status": "loading"}, 503)
            if ollama:
                if self.path == "/api/version":
                    return self.reply({"version": "0.99.0"})
                if self.path == "/api/ps":
                    cpu = args.gpu == "none"
                    if (args.model / "wrong-processor").exists():
                        cpu = not cpu
                    return self.reply(
                        {
                            "models": [
                                {
                                    "name": args.model_id,
                                    "context_length": int(args.ctx),
                                    "size_vram": 0 if cpu else 1024,
                                }
                            ]
                        }
                    )
                return self.reply({"error": "unknown route"}, 404)
            if self.path == "/health":
                if vllm:
                    self.send_response(200)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return None
                return self.reply({"status": "ok"})
            self.reply({"data": [{"id": args.model_id}]})

        def do_POST(self):
            if not ollama and self.headers.get("Authorization") != "Bearer " + key:
                return self.reply({"error": "unauthorized"}, 401)
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if ollama:
                assert self.headers.get("Authorization") is None, (
                    "The gateway leaked its capability"
                )
                if self.path == "/api/show":
                    if body["model"] not in (args.model_id, "fixture"):
                        return self.reply({"error": "model not found"}, 404)
                    return self.reply(
                        {
                            "capabilities": []
                            if (args.model / "no-tools").exists()
                            else ["completion", "tools"],
                            "parameters": "num_ctx 1024"
                            if (args.model / "wrong-context").exists()
                            else "",
                        }
                    )
                if self.path == "/api/generate":
                    assert body["stream"] is False and body["keep_alive"] == -1
                    assert body["options"]["num_ctx"] == int(args.ctx)
                    if args.gpu == "none":
                        assert body["options"]["num_gpu"] == 0
                    publish(args.model / "load.json", body)
                    until = time.monotonic() + 30
                    while (args.model / "delay-load").exists():
                        assert time.monotonic() < until
                        time.sleep(0.01)
                    return self.reply({"model": args.model_id, "done": True})
                assert self.path in ("/v1/messages", "/v1/chat/completions"), (
                    "Unexpected model-management request"
                )
                assert body["model"] == args.model_id
                assert (
                    body["max_tokens"]
                    <= json.loads((args.model / "load.json").read_text())["options"]["num_predict"]
                )
            if self.path == "/v1/chat/completions":
                assert body["stream"] is True
                assert body["max_tokens"] <= 4096
                assert body["model"] == args.model_id
                publish(args.model / "codex-request.json", {"body": body})
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Connection", "close")
                self.end_headers()
                if any(m["role"] == "tool" for m in body["messages"]):
                    delta = {"content": "MANAGED_CODEX_OK"}
                    reason = "stop"
                else:
                    function = body["tools"][0]["function"]
                    arguments = '{"value":2}'
                    if (args.model / "real-codex").exists():
                        function = next(
                            t["function"]
                            for t in body["tools"]
                            if t["function"]["description"].splitlines()[0].split(".")[-1] == "exec"
                        )
                        arguments = json.dumps(
                            {
                                "input": 'const result = await tools.exec_command({cmd: "printf RODE_TOOL_OK > rode-tool-result.txt"}); text(result.output);'
                            }
                        )
                    delta = {
                        "tool_calls": [
                            {
                                "index": 0,
                                "id": "call-one",
                                "type": "function",
                                "function": {"name": function["name"], "arguments": arguments},
                            }
                        ]
                    }
                    reason = "tool_calls"
                chunk = {"choices": [{"delta": delta, "finish_reason": reason}]}
                self.wfile.write(("data: " + json.dumps(chunk) + "\n\ndata: [DONE]\n\n").encode())
                self.wfile.flush()
                self.close_connection = True
                return
            if body.get("fixture_disconnect"):
                self.close_connection = True
                self.connection.shutdown(socket.SHUT_RDWR)
                return
            publish(args.model / "request.json", {"body": body, "key_present": not ollama})
            if body.get("stream"):
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Connection", "close")
                self.end_headers()
                if body.get("fixture_short_stream"):
                    self.wfile.write(b"data: FIRST\n\n")
                    self.wfile.flush()
                    until = time.monotonic() + 10
                    while not (args.model / "continue-stream").exists():
                        assert time.monotonic() < until, "First token was buffered by the gateway"
                        time.sleep(0.01)
                # Cross many relay packets so framing and backpressure cannot
                # accidentally be validated by a single short HTTP response.
                for _ in range(body.get("fixture_blocks", 0)):
                    self.wfile.write(b"data: RELAY_DATA_" + b"x" * 1024 + b"\n\n")
                self.wfile.write(b'data: {"delta":{"text":"MANAGED_MODEL_OK"}}\n\ndata: [DONE]\n\n')
                self.wfile.flush()
                self.close_connection = True
            else:
                self.reply({"content": [{"type": "text", "text": "MANAGED_MODEL_OK"}]})

    print("fixture model loading", file=sys.stderr, flush=True)
    ThreadingHTTPServer((args.host, args.port), Handler).serve_forever()


def agent():
    model = os.environ.get("ANTHROPIC_MODEL", "fixture-colibri")
    mode = "auto"

    def controls():
        return [
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": model,
                "options": [{"value": model, "name": model}],
            },
            {
                "id": "mode",
                "name": "Mode",
                "category": "mode",
                "type": "select",
                "currentValue": mode,
                "options": [
                    {"value": value, "name": name}
                    for value, name in [("default", "Manual"), ("auto", "Auto"), ("plan", "Plan")]
                ],
            },
        ]

    def emit(value):
        print(json.dumps({"jsonrpc": "2.0", **value}), flush=True)

    for line in sys.stdin:
        message = json.loads(line)
        identity = message.get("id")
        method = message.get("method")
        if method == "initialize":
            result = {"protocolVersion": 1, "agentCapabilities": {}}
        elif method == "session/new":
            assert message["params"]["configOptions"] == [{"configId": "mode", "value": "default"}]
            settings = message["params"]["_meta"]["claudeCode"]["options"]["settings"]
            assert settings["disableAutoMode"] == "disable"
            assert settings["useAutoModeDuringPlan"] is False
            # Advertise Auto to exercise RODE's acknowledgement guard even when
            # an adapter ignores the requested initial options.
            result = {
                "sessionId": "model-agent",
                "configOptions": controls(),
            }
        elif method == "session/set_config_option":
            assert message["params"]["configId"] == "mode"
            mode = message["params"]["value"]
            assert mode != "auto"
            result = {"configOptions": controls()}
        elif method == "session/prompt":
            assert mode != "auto", "Auto mode must be changed before submitting a prompt"
            token = os.environ.get("ANTHROPIC_AUTH_TOKEN")
            api_key = os.environ["ANTHROPIC_API_KEY"]
            if token:
                assert token == api_key, "Managed provider credentials disagree"
            endpoint = os.environ["ANTHROPIC_BASE_URL"]
            with urlopen(
                Request(endpoint + "/v1/models", headers={"Authorization": "Bearer " + api_key}),
                timeout=10,
            ) as response:
                owner = json.load(response)["data"][0].get("owned_by")
                gateway = owner in ("ollama", "colibri", "vllm")
            if gateway:
                with urlopen(
                    Request(endpoint + "/v1/models", headers={"x-api-key": api_key}), timeout=10
                ) as response:
                    assert json.load(response)["data"][0]["id"] == model
                valid = {"x-api-key": api_key, "Content-Type": "application/json"}
                for headers, path, body, status, kind in [
                    ({}, "/v1/models", None, 401, "authentication_error"),
                    (
                        {"Authorization": "Bearer wrong"},
                        "/v1/models",
                        None,
                        401,
                        "authentication_error",
                    ),
                    (valid, "/api/delete", {"model": model}, 404, "invalid_request_error"),
                    (
                        valid,
                        "/v1/messages",
                        {"model": "another-model", "max_tokens": 1},
                        400,
                        "invalid_request_error",
                    ),
                    (
                        valid,
                        "/v1/messages",
                        {"model": model, "max_tokens": 1, "fixture_disconnect": True},
                        502,
                        "api_error",
                    ),
                ]:
                    try:
                        urlopen(
                            Request(
                                endpoint + path,
                                headers=headers,
                                data=None if body is None else json.dumps(body).encode(),
                            ),
                            timeout=10,
                        )
                        raise AssertionError("Gateway accepted an invalid request")
                    except HTTPError as error:
                        if error.code != status:
                            publish(
                                Path("model-agent-used.json"),
                                {
                                    "error": "Gateway status",
                                    "path": path,
                                    "actual": error.code,
                                    "expected": status,
                                },
                            )
                        assert error.code == status, (path, error.code, status)
                        assert json.load(error)["error"]["type"] == kind
            req = Request(
                endpoint + "/v1/messages",
                data=json.dumps(
                    {
                        "model": os.environ["ANTHROPIC_MODEL"],
                        "max_tokens": 8192,
                        "thinking": {"type": "adaptive", "display": "omitted"},
                        "output_config": {"effort": "xhigh"},
                        "stream": True,
                        "fixture_blocks": 512,
                        "fixture_short_stream": gateway,
                    }
                ).encode(),
                headers={
                    "Authorization": "Bearer " + (token or api_key),
                    "Content-Type": "application/json",
                },
            )
            with urlopen(req, timeout=10) as response:
                if gateway:
                    assert response.read(len(b"data: FIRST\n\n")) == b"data: FIRST\n\n"
                    Path("model/continue-stream").touch()
                chunks = response.read().decode()
            assert "MANAGED_MODEL_OK" in chunks and chunks.count("RELAY_DATA_") == 512, (
                "Truncated model stream"
            )
            publish(
                Path("model-agent-used.json"),
                {
                    "model": os.environ["ANTHROPIC_MODEL"],
                    "context": os.environ["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
                    "file_read_tokens": os.environ["CLAUDE_CODE_FILE_READ_MAX_OUTPUT_TOKENS"],
                    "mcp_output_tokens": os.environ["MAX_MCP_OUTPUT_TOKENS"],
                    "bash_output_characters": os.environ["BASH_MAX_OUTPUT_LENGTH"],
                    "auth_token_present": bool(token),
                    "gateway_owner": owner,
                    "permission_mode": mode,
                },
            )
            emit(
                {
                    "method": "session/update",
                    "params": {
                        "sessionId": "model-agent",
                        "update": {
                            "sessionUpdate": "agent_message_chunk",
                            "content": {"type": "text", "text": "MANAGED_MODEL_OK"},
                        },
                    },
                }
            )
            result = {"stopReason": "end_turn"}
        else:
            result = {}
        if identity is not None:
            emit({"id": identity, "result": result})


def codex():
    """Exercise the resolved native endpoint through the Codex app-server contract."""
    settings = {}
    for i, arg in enumerate(sys.argv[:-1]):
        if arg == "-c":
            name, value = sys.argv[i + 1].split("=", 1)
            settings[name] = json.loads(value)
    assert settings["model_providers.rode_local.env_key"] == "RODE_MODEL_API_KEY"
    assert settings["model_context_window"] == 32768
    endpoint = settings["model_providers.rode_local.base_url"]
    model = settings["model"]
    secret = os.environ["RODE_MODEL_API_KEY"]
    assert not any(secret in arg for arg in sys.argv)

    def emit(value):
        print(json.dumps({"jsonrpc": "2.0", **value}), flush=True)

    def inference(body):
        with urlopen(
            Request(
                endpoint + "/responses",
                data=json.dumps(body).encode(),
                headers={"Authorization": "Bearer " + secret, "Content-Type": "application/json"},
            ),
            timeout=10,
        ) as response:
            events = [
                json.loads(line[6:])
                for line in response.read().decode().splitlines()
                if line.startswith("data: ")
            ]
        assert events[-1]["type"] == "response.completed", events
        return events[-1]["response"]["output"]

    for line in sys.stdin:
        message = json.loads(line)
        method = message.get("method")
        result = {}
        if method == "initialize":
            result = {"userAgent": "model-fixture"}
        elif method == "thread/start":
            result = {"thread": {"id": "managed-codex"}}
        elif method == "model/list":
            result = {"data": []}
        elif method == "turn/start":
            body = {
                "model": model,
                "input": "Use a tool",
                "stream": True,
                "tools": [
                    {"type": "function", "name": "inspect", "parameters": {"type": "object"}}
                ],
            }
            output = inference(body)
            assert output[0]["type"] == "function_call" and output[0]["name"] == "inspect", output
            body["input"] = [
                output[0],
                {"type": "function_call_output", "call_id": "call-one", "output": "2"},
            ]
            output = inference(body)
            assert output[0]["content"][0]["text"] == "MANAGED_CODEX_OK", output
            publish(
                Path.cwd() / "codex-model-used.json",
                {"model": model, "context": settings["model_context_window"]},
            )
            result = {"turn": {"id": "managed-turn"}}
            emit({"id": message["id"], "result": result})
            emit(
                {
                    "method": "item/agentMessage/delta",
                    "params": {
                        "threadId": "managed-codex",
                        "turnId": "managed-turn",
                        "itemId": "answer",
                        "delta": "MANAGED_CODEX_OK",
                    },
                }
            )
            emit(
                {
                    "method": "turn/completed",
                    "params": {
                        "threadId": "managed-codex",
                        "turn": {"id": "managed-turn", "status": "completed"},
                    },
                }
            )
            continue
        if "id" in message:
            emit({"id": message["id"], "result": result})


if __name__ == "__main__":
    if "serve" in sys.argv:
        server()
    elif "app-server" in sys.argv:
        codex()
    elif "--version" in sys.argv:
        print("fixture 1.0")
    else:
        agent()
