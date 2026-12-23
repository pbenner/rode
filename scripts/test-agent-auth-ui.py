#!/usr/bin/env python3
"""Exercise both Codex account choices without a real credential or inference."""

import hashlib
import os
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CASE = os.environ.get("RODE_AGENT_AUTH_CASE", "local")
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/agent-auth-ui" / CASE)
from fixture_support import write_python_launcher
from ui_fixture import native_session, project_args
from ui_harness import fixture_directory, fixture_environment, text

with fixture_directory(prefix="rode-agent-auth-") as base:
    project = base / "project"
    project.mkdir()
    program = project / "codex-fixture"
    write_python_launcher(
        program,
        """import hashlib, json, pathlib, sys
login = False
for line in sys.stdin:
    request = json.loads(line)
    if request['method'] == 'initialize':
        login = request['params']['clientInfo']['name'] == 'rode_login'
        if login:
            pathlib.Path('login-argv.json').write_text(json.dumps(sys.argv[1:]))
    with pathlib.Path('login-methods' if login else 'account-methods').open('a') as log:
        log.write(request['method'] + '\\n')
    if request['method'] == 'initialize':
        print(json.dumps({'id': request['id'], 'result': {}}), flush=True)
    elif request['method'] == 'account/read':
        account = {'type': 'apiKey'} if pathlib.Path('login-digest').exists() else None
        print(json.dumps({'id': request['id'], 'result': {'account': account, 'requiresOpenaiAuth': True}}), flush=True)
    elif request['method'] == 'model/list':
        print(json.dumps({'id': request['id'], 'result': {'data': [], 'nextCursor': None}}), flush=True)
    elif request['method'] == 'account/login/start':
        assert request['params']['type'] == 'apiKey'
        key = request['params']['apiKey']
        pathlib.Path('login-digest').write_text(hashlib.sha256(key.encode()).hexdigest())
        print(json.dumps({'id': request['id'], 'result': {'type': 'apiKey'}}), flush=True)
""",
    )
    environment = fixture_environment(base)
    args = project_args(project, remote=CASE != "local")
    if CASE != "local":
        assert CASE in {"russh", "openssh"}
        args += ["--ssh-backend", CASE]
    with native_session(args, environment, project, "login") as ui:
        ui.command("Agent: Chat")
        ui.click("agent-settings")
        ui.edit("agent-codex-executable", str(program))
        ui.click("agent-settings")
        ui.absent("agent-codex-executable")
        ui.absent("agent-sign-in")
        ui.absent("agent-sign-in-api-key")
        ui.click("agent-settings")
        ui.scroll_to_control("agent-sign-in-api-key", over="agent-settings-panel")
        ui.control("agent-sign-in")
        ui.click("agent-sign-in-api-key")
        ui.control("agent-api-key")
        assert not (project / "login-argv.json").exists(), "Opening the key form started Codex"
        ui.click("agent-login-close")
        ui.absent("agent-api-key")
        ui.click("agent-sign-in-api-key")
        ui.resize(850, 560)
        ui.click("agent-api-key")
        ui.control("agent-api-key", focused=True)
        before = ui.layout()["pass"]
        secret = "sk-fixture-ui-no-real-account"
        text(secret)
        ui.control("agent-api-key", focused=True, changed_after=before)
        ui.click("agent-api-key-submit")
        ui.control("agent-login-complete")
        assert (project / "login-digest").read_text() == hashlib.sha256(secret.encode()).hexdigest()
        for path in [
            project / "login-argv.json",
            base / "data/rode/app.ron",
            Path(environment["RODE_UI_TEST_STATE"]),
            ui.log_path,
        ]:
            assert secret not in path.read_text(), f"Key leaked into {path.name}"
        ui.click("agent-login-close")
        ui.control("agent-composer")
        ui.click("agent-settings")
        ui.absent("agent-sign-in")
        ui.absent("agent-sign-in-api-key")
        ui.wait(
            lambda: (
                (project / "account-methods").exists()
                and "model/list" in (project / "account-methods").read_text().splitlines()
            ),
            "Chat did not recheck the account after login",
        )
        ui.absent("agent-sign-in-required")
        checks_before = (project / "account-methods").read_text().splitlines().count("account/read")
        ui.click("agent-settings")
        ui.scroll_to_control("agent-account-check", over="agent-settings-panel")
        ui.click("agent-account-check")
        ui.wait(
            lambda: (
                (project / "account-methods").read_text().splitlines().count("account/read")
                > checks_before
            ),
            "Checking the account incorrectly required a model-cache home",
        )
        ui.control("agent-account-status-SignedIn")
        ui.click("agent-settings")
        assert (project / "login-methods").read_text().splitlines() == [
            "initialize",
            "initialized",
            "account/login/start",
        ], "Sign-in submitted an unexpected request"

print(
    f"Agent authentication ({CASE}): distinct methods, masked key entry, cancellation and private RPC passed."
)
