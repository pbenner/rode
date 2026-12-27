# Agent setup

Choose a provider in [Agent chat](agents.md). Its executable and authentication
belong to the **project host**: your desktop for local projects, the SSH host for
remote projects. RODE does not copy desktop credentials to remote machines.

Codex and Claude Code both default to **auto**. When the selected executable is
missing, Chat shows a centred **Install Codex** or **Install Claude Code** button,
with progress, Cancel and retry in the same place. Opening Chat never downloads
software or starts a conversation. Account/model metadata checks can start a
short-lived backend process. Settings still accept custom executable paths.
Clicking Install selects automatic discovery for that provider.

Installation and authentication are separate. Once the executable is available,
open Chat's **Settings** and choose **Sign in with ChatGPT** or **Sign in to Claude
Code**. The action opens a temporary login terminal in Chat on the current project
host. Follow the provider's prompts and open or copy its browser URL.
**Cancel sign-in** ends only this login; your project terminal and conversation
are retained. RODE does not read tokens
into its preferences or transcript, and never resends a failed message automatically.
When the command finishes, check its output, return to Chat and retry or choose
**Recover agent**. A finished command alone is not proof of successful authentication.

Existing accounts and API-key configurations can be used without clicking Sign in.
After an authentication error, open **Settings** to sign in again. Custom
executables must support their provider's normal login arguments; other ACP
providers retain their own setup procedure.

## Codex

Use the chat panel's **Install Codex** action or an existing Codex installation.
Leave **Codex executable** set to `auto` for managed discovery, or enter a custom
executable on the project host.

For a local project, **Sign in with ChatGPT** uses browser login. **Use device code**
provides an alternative when a local browser callback is unsuitable. Device-code
authentication may need enabling in your ChatGPT account or workspace security
settings; see [Codex authentication](https://developers.openai.com/codex/auth).

Choose the authentication method for your account:

- **Sign in with ChatGPT** uses your ChatGPT subscription. Complete the browser
  authorization, or use the displayed device code for SSH projects.
- **Use OpenAI API key** opens a masked key field for separately billed OpenAI API
  access. Paste a key from the OpenAI Platform dashboard and click **Use API key**.
  Codex saves it in its credential store on the current project host. RODE sends
  it over private stdin and does not put it in chat, preferences or process arguments.
  Start a new chat after switching authentication methods.

You can also authenticate and check discovery from a terminal:

```sh
rode --codex login
rode --codex --version
```

These commands forward to Codex without opening the editor. Existing `~/.codex`
authentication/configuration remains usable. VS Code, Node.js and npm are not
required for the managed native runtime.

### Install from RODE

**Install Codex** in the conversation area downloads the version pinned
by this editor and verifies its artifacts. It needs no administrator access.
**Cancel** stops setup without replacing the previous verified installation.
Installation prepares executables; it does not sign in or start a conversation.

The user installation is under `$XDG_DATA_HOME/rode/codex/VERSION/ARCH`
(default `~/.local/share/rode/codex/VERSION/ARCH`). It is separate from Codex's
configuration/authentication directory and survives an editor reinstall.
Ordinary startup, Model selection, Send and History never download a missing runtime.

An explicit `RODE_CODEX_BUNDLE` disables managed installation; custom executables
remain selected until you edit them or explicitly click Install.
Portable/system runtimes can take precedence over a user installation; clear
custom overrides when you intend to use the managed installer.

### SSH projects

Model discovery, Send or History may deploy an already prepared, verified runtime
over the existing SSH connection. The remote cache is
`~/.cache/rode/codex/VERSION/ARCH/RUNTIME_SHA256/`. **Sign in with ChatGPT** deploys the
same runtime when needed and runs `login --device-auth` on the SSH host. Use the
displayed URL and code in your desktop browser. You can also run the cached
`codex login --device-auth` there yourself.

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

## Model server connections

Codex remains the coding agent; a separately managed model server supplies inference.

1. Install/start Ollama on the host reachable from your project and explicitly
   install a tool-capable model that fits its hardware.
2. Select **Codex · model server** in RODE.
3. In the visible **Model server** selector below the agent selector, choose
   **Custom endpoint**. Set **API base URL** to `http://127.0.0.1:11434/v1` for
   the usual Ollama endpoint and enter the exact installed model name.
   Alternatively, choose a ready managed server; RODE fills in its model and
   private connection on the project host.
4. Send a message. This provider does not require OpenAI authentication or fall
   back to an OpenAI model.

**Localhost means the project host.** For SSH projects it refers to the remote
machine, not your desktop. Custom endpoints remain independently managed;
RODE does not start them. Custom servers must implement Codex-compatible Responses streaming and tools;
a chat-completions-only endpoint is insufficient.

The server needs network access even over loopback. Use the normal project
network policy or Codex's [Model connection only](agent-reference.md#model-connection-with-offline-tools)
mode. Model-server installation and model downloads are explicit user actions.

## Claude Code

Select **Claude Code**. RODE uses the Claude ACP adapter, with Claude's
own coding tools, on the captured project host. Codex is not required.

1. Leave **Claude executable** set to `auto`. If no adapter is found, click
   **Install Claude Code** in the middle of Chat. The pinned native release is
   `claude-agent-acp` 0.115.0, including its adjacent Claude Code executable.
   Linux x86-64 and ARM64 hosts with glibc are supported; no Node.js or npm is needed.
2. Open Chat's **Settings** and click **Sign in to Claude Code**. It invokes the
   adapter's adjacent Claude CLI through `--cli auth login` on the project host.
   Complete its browser or pasted-code prompts, or supply `ANTHROPIC_API_KEY`
   through that host's environment.
   Installation does not sign in, store credentials or start a conversation.
3. Send a message. Model and Permissions options come from that session.

Local managed files live under `$XDG_DATA_HOME/rode/claude/0.115.0/ARCH`
(default `~/.local/share/rode/claude/0.115.0/ARCH`). Run the adjacent `claude`
executable there to sign in. Existing authentication remains separate, normally
under `~/.claude` and `~/.claude.json`.

For SSH projects, Install prepares the host architecture on the desktop. Model
discovery, Send or History deploys the verified adapter and CLI together over the
existing connection into `~/.cache/rode/claude/VERSION/ARCH/RUNTIME_SHA256/`.
The Chat sign-in action uses that same SSH host. Desktop credentials
are never copied. Only the verified runtime directory is added read-only to the
existing sandbox; grant the required Claude configuration/cache paths separately.

An installed `claude-agent-acp` on PATH or in `~/.local/bin` is also discovered.
For a custom adapter or wrapper, enter its path in Agent settings. Optional
arguments are a JSON array, passed literally. `RODE_CLAUDE_BUNDLE` selects an
explicit prepared bundle and disables managed installation. Keep `claude` and
`claude-agent-acp` together in standalone distributions.

The adapter's [pinned release](https://github.com/agentclientprotocol/claude-agent-acp/releases/tag/v0.115.0)
provides the executables. The adapter is Apache-2.0; Claude Code remains subject to
[Anthropic's terms](https://code.claude.com/docs/en/legal-and-compliance). RODE
packages contain pins/notices rather than these executables. Downloads happen
only after the explicit Install action, with size and SHA-256 verification before
publication. Other platforms can use a compatible custom adapter.

History, image and control availability depend on ACP capabilities. Codex's
file-only and model-only-network modes are unavailable for ACP providers.

### Managed model servers

[vLLM](https://docs.vllm.ai/en/latest/serving/integrations/claude_code/),
[Ollama](https://docs.ollama.com/api/anthropic-compatibility) or
[Colibri](https://github.com/JustVugg/colibri) supplies inference through its
Messages or Chat Completions endpoint while **Claude Code · model server** or
**Codex · model server** supplies coding tools.
In **Project tools → Model servers**, use **Start model server…**, choose the
engine and model profile, then select **Project host** or a Slurm allocation. See
[model server setup](model-servers.md) for shared paths and GPU requirements.

Once the server shows **Ready**, choose **Codex · model server** or
**Claude Code · model server** and select the server directly in Chat.
**Manage model servers…** opens the server manager;
these controls remain visible with Agent settings closed. Start a new chat.
RODE configures the endpoint, private API key, model and token limits on the
project host. Install the selected Codex or Claude runtime as usual; no agent
wrapper or API key entry is needed. The agent and its tools stay
on the project host even when inference runs on a compute node.

**Claude Code** retains the ordinary provider login. Existing saved
Claude configurations with a managed server open as **Claude Code · model server**.
This connection requires a ready managed server and does not fall back to Anthropic.
Codex can also use its explicit custom endpoint. Small models
can have limited coding ability or insufficient context for Claude's tool prompt.
Colibri was checked with Qwen3-4B Q4_K_M on an H100 and the native 0.115.0 Claude
ACP adapter. vLLM and Ollama launch, authentication, streaming and lifecycle are covered by
local/Slurm peer fixtures; these checks do not measure model coding quality.

## Authentication inside a sandbox

**Sign in with ChatGPT** uses your ChatGPT account and subscription through Codex's
browser login. In the sign-in view, use **Open sign-in in browser** or
**Copy sign-in link** if the CLI cannot open your desktop browser. These use the
complete authorization URL printed by Codex, including its callback and state.
For SSH projects, use the displayed device link and code in your desktop browser.
An API key is a separate, optional login method.

If **Send** is disabled, hover it to see the reason. A nonempty draft also shows
the reason beside the send controls when there is room. For example, an ended
connection needs recovery or a new chat; loading attachments or pending settings
need their acknowledgement. Your draft is retained.

Login uses the captured project sandbox and environment. It never silently adds
grants or switches to normal mode. Network access must be enabled for the login;
Codex's explicitly selected Model connection only mode retains its controller
network exception. Credential directories must have persistent **Read + write**
access: normally `~/.codex` (or `CODEX_HOME`) for Codex, and `~/.claude` plus
`~/.claude.json` for Claude. Create missing paths on the project host and apply
the required Sandbox settings before retrying. Without persistent access, a
login written into a sandbox's temporary home would disappear on exit.

Claude can keep its configuration together under an explicitly configured
`CLAUDE_CONFIG_DIR`. Set it to an absolute directory on the project host and
grant that directory Read + write access; the same project environment must be
used for sign-in and Chat. This also allows atomic replacement of Claude's
account file, which may fail when only `~/.claude.json` is individually mounted.
Changing this variable selects a different account store; RODE does not migrate
existing credentials. See [Claude's configuration directory](https://code.claude.com/docs/en/claude-directory).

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
