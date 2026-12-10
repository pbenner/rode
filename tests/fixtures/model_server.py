#!/usr/bin/python3
"""Deterministic Colibri/vLLM HTTP/ACP peer; no model download or GPU required."""

import argparse
import json
import os
import subprocess
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.request import Request, urlopen


def publish(path, value):
    """Existence acknowledges a complete JSON record, including under heavy load."""
    pending = path.with_suffix(".pending")
    pending.write_text(json.dumps(value))
    pending.replace(path)


def server():
    vllm = "VLLM_API_KEY" in os.environ
    parser = argparse.ArgumentParser()
    parser.add_argument("serve")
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
    else:
        parser.add_argument("--model-id")
        parser.add_argument("--ctx")
        parser.add_argument("--ngen")
        parser.add_argument("--gpu")
    args = parser.parse_args()
    child = None
    if vllm:
        child = subprocess.Popen([sys.executable, "-c", "import signal; signal.pause()"])
        args.gpu = "none" if os.environ.get("CUDA_VISIBLE_DEVICES") == "" else "auto"
    key = os.environ["VLLM_API_KEY" if vllm else "COLI_API_KEY"]
    publish(
        args.model / "worker.json",
        {
            "pid": os.getpid(),
            "visible": os.environ.get("CUDA_VISIBLE_DEVICES"),
            "job": os.environ.get("SLURM_JOB_ID"),
            "gpu": args.gpu,
            "backend": "vllm" if vllm else "colibri",
            "child_pid": child.pid if child else None,
            "args": vars(args) | {"model": str(args.model)},
        },
    )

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
                not (vllm and self.path == "/health")
                and self.headers.get("Authorization") != "Bearer " + key
            ):
                return self.reply({"error": "unauthorized"}, 401)
            if (args.model / "delay-ready").exists() and not (args.model / "model-ready").exists():
                return self.reply({"status": "loading"}, 503)
            if self.path == "/health":
                if vllm:
                    self.send_response(200)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return None
                return self.reply({"status": "ok"})
            self.reply({"data": [{"id": args.model_id}]})

        def do_POST(self):
            if self.headers.get("Authorization") != "Bearer " + key:
                return self.reply({"error": "unauthorized"}, 401)
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            publish(args.model / "request.json", {"body": body, "key_present": True})
            if body.get("stream"):
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Connection", "close")
                self.end_headers()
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
    def emit(value):
        print(json.dumps({"jsonrpc": "2.0", **value}), flush=True)

    for line in sys.stdin:
        message = json.loads(line)
        identity = message.get("id")
        method = message.get("method")
        if method == "initialize":
            result = {"protocolVersion": 1, "agentCapabilities": {}}
        elif method == "session/new":
            model = os.environ.get("ANTHROPIC_MODEL", "fixture-colibri")
            result = {
                "sessionId": "model-agent",
                "configOptions": [
                    {
                        "id": "model",
                        "name": "Model",
                        "category": "model",
                        "type": "select",
                        "currentValue": model,
                        "options": [{"value": model, "name": model}],
                    }
                ],
            }
        elif method == "session/prompt":
            token = os.environ.get("ANTHROPIC_AUTH_TOKEN")
            api_key = os.environ["ANTHROPIC_API_KEY"]
            if token:
                assert token == api_key, "Managed provider credentials disagree"
            req = Request(
                os.environ["ANTHROPIC_BASE_URL"] + "/v1/messages",
                data=json.dumps(
                    {"model": os.environ["ANTHROPIC_MODEL"], "stream": True, "fixture_blocks": 512}
                ).encode(),
                headers={
                    "Authorization": "Bearer " + (token or api_key),
                    "Content-Type": "application/json",
                },
            )
            with urlopen(req, timeout=10) as response:
                chunks = response.read().decode()
            assert "MANAGED_MODEL_OK" in chunks and chunks.count("RELAY_DATA_") == 512, (
                "Truncated model stream"
            )
            publish(
                Path("model-agent-used.json"),
                {
                    "model": os.environ["ANTHROPIC_MODEL"],
                    "context": os.environ["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
                    "auth_token_present": bool(token),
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


if __name__ == "__main__":
    if "serve" in sys.argv:
        server()
    elif "--version" in sys.argv:
        print("fixture 1.0")
    else:
        agent()
