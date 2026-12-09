#!/usr/bin/python3
"""Deterministic Colibri HTTP/ACP peer; no model download, GPU or timed startup sleep."""

import argparse
import json
import os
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
    parser = argparse.ArgumentParser()
    parser.add_argument("serve")
    parser.add_argument("--model", type=Path)
    parser.add_argument("--host")
    parser.add_argument("--port", type=int)
    parser.add_argument("--model-id")
    parser.add_argument("--ctx")
    parser.add_argument("--ngen")
    parser.add_argument("--gpu")
    args = parser.parse_args()
    publish(
        args.model / "worker.json",
        {
            "pid": os.getpid(),
            "visible": os.environ.get("CUDA_VISIBLE_DEVICES"),
            "job": os.environ.get("SLURM_JOB_ID"),
            "gpu": args.gpu,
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
            if self.headers.get("Authorization") != "Bearer " + os.environ["COLI_API_KEY"]:
                return self.reply({"error": "unauthorized"}, 401)
            if (args.model / "delay-ready").exists() and not (args.model / "model-ready").exists():
                return self.reply({"status": "loading"}, 503)
            if self.path == "/health":
                return self.reply({"status": "ok"})
            self.reply({"data": [{"id": args.model_id}]})

        def do_POST(self):
            if self.headers.get("Authorization") != "Bearer " + os.environ["COLI_API_KEY"]:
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
            req = Request(
                os.environ["ANTHROPIC_BASE_URL"] + "/v1/messages",
                data=json.dumps(
                    {"model": os.environ["ANTHROPIC_MODEL"], "stream": True, "fixture_blocks": 512}
                ).encode(),
                headers={
                    "Authorization": "Bearer " + os.environ["ANTHROPIC_API_KEY"],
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
