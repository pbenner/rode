# Agent setup

Choose a provider in [Agent chat](agents.md). Its executable and authentication
belong to the **project host**: your desktop for local projects, the SSH host for
remote projects. RODE does not copy desktop credentials to remote machines.

## Codex

Use the optional `rode-codex` package, an existing Codex installation, or the chat
panel's **Install Codex** action. Leave **Codex executable** set to `auto` for
managed discovery, or enter a custom executable on the project host.

For a local project, authenticate and check discovery from a terminal:

```sh
rode --codex login
rode --codex --version
```

These commands forward to Codex without opening the editor. Existing `~/.codex`
authentication/configuration remains usable. VS Code, Node.js and npm are not
required for the managed native runtime.

### Install from RODE

**Install Codex**, also available in Agent settings, downloads the version pinned
by this editor and verifies its artifacts. It needs no administrator access.
**Cancel** stops setup without replacing the previous verified installation.
Installation prepares executables; it does not sign in or start a conversation.

The user installation is under `$XDG_DATA_HOME/rode/codex/VERSION/ARCH`
(default `~/.local/share/rode/codex/VERSION/ARCH`). It is separate from Codex's
configuration/authentication directory and survives an editor reinstall.
Ordinary startup, Model selection, Send and History never download a missing runtime.

An explicit `RODE_CODEX_BUNDLE` or custom executable overrides automatic setup.
Portable/package runtimes can take precedence over a user installation; clear
custom overrides when you intend to use the managed installer.

### SSH projects

Model discovery, Send or History may deploy an already prepared, verified runtime
over the existing SSH connection. The remote cache is
`~/.cache/rode/codex/VERSION/ARCH/RUNTIME_SHA256/`. Authenticate there using its
`codex` executable, for example with `login --device-auth`.

The runtime must match the remote CPU architecture. **Install Codex** can prepare
that architecture on the desktop before transfer. A custom remote installation
is also supported. Missing runtimes do not cause execution on the desktop.
Grant required runtime, configuration and cache paths in the [sandbox settings](sandbox.md).

### Scripted and packaged setup

The optional preparation script supports source/offline workflows:

```sh
python3 scripts/bundle-codex.py --install
python3 scripts/bundle-codex.py --install --architecture aarch64
```

It may reuse a cached archive. Without `--install`, preparation uses the checkout's
`target/codex/` cache. `RODE_CODEX_BUNDLE` selects an explicit prepared
version/architecture directory containing the executable, manifest and notices.
See [packaging](packaging.md#optional-codex-runtime) for distribution layout and
[configuration](configuration.md) for shared settings.

## Local models with Ollama

Codex remains the coding agent; a separately managed model server supplies inference.

1. Install/start Ollama on the host reachable from your project and explicitly
   install a tool-capable model that fits its hardware.
2. Select **Codex · local model** in RODE.
3. Set **Local model API base URL** to `http://127.0.0.1:11434/v1` for the usual
   Ollama endpoint and enter the exact installed model name.
4. Send a message. This provider does not require OpenAI authentication or fall
   back to an OpenAI model.

**Localhost means the project host.** For SSH projects it refers to the remote
machine, not your desktop. RODE does not create model tunnels or start Ollama.
Other servers must implement Codex-compatible Responses streaming and tools;
a chat-completions-only endpoint is insufficient.

The server needs network access even over loopback. Use the normal project
network policy or Codex's [Model connection only](agent-reference.md#model-connection-with-offline-tools)
mode. Model-server installation and model downloads are explicit user actions.

## Claude Code / Anthropic

Select **Claude Code · Anthropic**. RODE uses the Claude ACP adapter, with Claude's
own coding tools, on the captured project host. Codex is not required.

1. Install `claude-agent-acp` on that host. The adapter release used in RODE's
   integration checks is `@agentclientprotocol/claude-agent-acp@0.100.0`; its npm
   installation needs Node.js 22+. Standalone adapter distributions can include
   the Claude CLI without requiring Node; keep their executables together.
2. Authenticate before using Chat: run `claude-agent-acp --cli` and use `/login`,
   or supply `ANTHROPIC_API_KEY` through the host environment.
3. Set **Claude ACP adapter on this host** to the installed command or wrapper.
   Optional arguments are a JSON array, passed literally.
4. Choose the Model/Permissions options advertised by that session.

For the npm distribution used in the integration checks:

```sh
npm install --global @agentclientprotocol/claude-agent-acp@0.100.0
```

The adapter's [release page](https://github.com/agentclientprotocol/claude-agent-acp/releases)
provides standalone distributions.

RODE does not run `npx`, install the adapter, store API keys or perform an
interactive login in Chat. For sandboxed projects, grant the adapter/runtime and
required Claude configuration paths, commonly `~/.claude` and `~/.claude.json`.
History, image and control availability depend on ACP capabilities. Codex's
file-only and model-only-network modes are unavailable for ACP providers.

## Other agents

Choose **Other agent · ACP** and supply an installed ACP command and valid JSON
arguments, for example `["acp", "--verbose"]`. Use that agent's documented ACP
launch mode, not its ordinary interactive terminal command. Authenticate it first.

RODE supports ACP v1 sessions, streaming, permission requests and cancellation.
The agent must run its own tools; RODE does not advertise ACP client filesystem
or terminal tools. Arbitrary interactive CLIs and ACP v2 drafts are not supported
by this chat client. Use the integrated terminal for ordinary agent CLIs.

## When setup fails

- Check the displayed host, executable and authentication there.
- In a sandbox, verify configuration, cache and tool grants plus network access.
- For Codex model-only networking or file-only access, check their
  [additional requirements](agent-reference.md).
- Update the native helper alongside the editor, and start a new chat to replace
  an older loaded controller. Updating files does not update a running agent.

[Real protocol checks](validation.md#real-agent-compatibility) can validate a
Codex installation against a local deterministic server without a model account.
