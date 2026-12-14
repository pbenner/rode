# Agent policies and limits

Use [Agent chat](agents.md) for normal operation and [Agent setup](agent-setup.md)
for installation. This reference explains restrictions and failure behavior that
matter when choosing an execution mode.

## Access and permission requests

The project's active sandbox is the outer boundary for the agent and its tools.
An approval cannot add filesystem or network access beyond it. With no active
sandbox, ordinary agent modes run with the user's host permissions. A requested
but unavailable sandbox is shown as Normal mode.

Codex **Project access** and **Full access** share RODE's enforced boundary when
it is active; the menu shows **Access: Project sandbox**. **Use project sandbox**
selects ordinary project access. Merely opening the menu does not change the saved
Normal-mode preference. Read-only projects retain their restriction in every mode.

**Ask when needed** displays requests sent by the provider; it does not force a
prompt for every already permitted action. **Never ask** declines requests rather
than escalating access. Questions still require an answer.

## Edit project files only

This Codex-specific mode provides native listing, literal-text search and UTF-8
file creation/replacement/deletion within the project. Agent-requested commands,
code execution, hooks, external tools, plugins, apps, subagents and MCP integrations
are disabled. Project mise launchers are bypassed because they can execute code.
Unsupported effective Codex configuration stops startup before a model turn.

The file boundary requires Linux `openat2` and Landlock ABI 1+ and fails closed
when unavailable. It excludes symlinks, nested mounts, special/binary files,
`.git`, `.codex`, effective Codex private-state paths and the active executable.
Custom wrappers must expose their actual state location rather than secretly
placing private state in the editable project tree.

Reads return content revisions; replacement/deletion requires the matching
revision, and creation never overwrites an existing file. Files are limited to
1 MiB; searches scan at most 1,000 entries and 8 MiB. Encoded file-tool replies
retain a separate 4 MiB budget, independent of user attachments. The project
sandbox's hidden and read-only subpaths also apply. This mode still starts trusted
helpers and the configured Codex runtime; it does not configure an
organization-wide IT policy.

Entering/leaving starts a fresh conversation. Live sessions can persist and
reattach with their original restrictions. Saved-history browsing is available,
but restore/deletion is disabled because older history APIs cannot safely replace
stored tool definitions. ACP providers cannot use this mode.

## Model connection with offline tools

For Codex and **Codex · model server**, the trusted controller can contact its
model while agent-requested commands keep the project's offline network policy:

1. Enable a project sandbox, turn off **Allow network access**, and apply it.
2. In Chat, select **Access → Agent networking → Model connection only**.
3. Start a fresh conversation. The selected sandbox must actually be active and
   offline; unavailable enforcement cannot satisfy this mode.

The controller keeps filesystem restrictions but receives a network exception.
This is not a destination firewall: prompts, code and tool results travel to the
configured provider. Built-in/external execution integrations are disabled and
checked before a turn. Native file tools retain their confined boundaries.

**Project access** / **Full access** also offer `rode_run_command`, launched under
the original offline project plan. Read-only/file-only access and read-only
projects do not receive it. Commands are noninteractive, with a default 30-second
timeout, maximum 120 seconds, 32 KiB command text and 256 KiB output per stream.
Timeout, cancellation and overflow stop the owned process group.

Claude and other ACP providers do not support this exception; use their ordinary
project network policy. Loopback model servers and authentication endpoints still
need networking. An offline-policy note on an error explains the active context;
it does not prove that networking caused the failure. No failure retries outside
an active sandbox.

## Background lifetime and recovery

The native host owns Auto/On/Off behavior and queued prompts. Attached idle chats
remain available in every mode. Detached Auto sessions finish accepted work,
while questions, paused prompts and edit holds require reattachment. On retains
idle sessions; Off stops at controlling-view loss.

The desktop renews attachment leases while idle or hidden. After a crash or
half-open connection, 45 seconds without input/heartbeats releases control.
Display-connection loss also causes bounded desktop shutdown. Neither minimizing
nor hiding Chat counts as disconnection.

Running sessions retain their original executable, environment and policy.
Reattachment requires the same project and access rules. **Take over** confirms
the observed owner before replacing its attachment; an ownership change invalidates
a stale confirmation. Older services may require the original view to detach;
RODE does not restart their jobs automatically.

**Recover agent** restores backend context without replaying the interrupted
prompt. **Start new context · keep queue** is the fallback when restoration is
unsupported. A queue remains paused until explicitly resumed. Completed work must
be checked before retrying an uncertain operation.

## History and Undo

History is owned by the backend on the project host. RODE browses it through a
separate connection without requesting inference. A failed/cancelled restore
leaves the current chat intact. Current explicit model/access settings and the
outer sandbox govern continuation.

Restore/deletion capabilities vary by provider. Deleting protects open chats and
active descendants; bulk deletion may leave partial confirmed results. Refresh
after ownership changes or partial failure. Current display browsing retains at
most 256 conversations, 32 pages and 1 MiB of row data; deletion discovery has its
own larger bounded scan. Backend history is not limited by this display window.

### Undo scope and limits

Only the latest prompt's recorded text changes are reversible. Codex turn diffs,
completed ACP full-file edits and RODE native file tools can supply records.
Unsupported, incomplete or oversized records disable Undo.

Undo requires Git on the project host, using a private disposable Git directory
without changing the real index/history. It checks post-turn contents and modes
before applying a reverse patch. Later edits, unsaved buffers and read-only
permissions can prevent it. Command side effects, binary changes and unsupported
move/copy records are outside its scope.

Records allow 512 KiB of patch data, 64 paths, 16 MiB per affected file and 64 MiB
of total verification; full-file records also have a 256 KiB source-text budget.
They live in the host session's memory, survive persistent reattachment and are
replaced by the next prompt. Ending/replacing the conversation discards them.

## Attachments and display limits

| Item | Limit or behavior |
| --- | --- |
| Typed prompt | 32 KiB |
| Attachments per message | Eight files, 12 MiB serialized total, including JSON escaping |
| Attachment read | 32 MiB per file |
| Extracted document text | 8 MiB per file, including PDF text; oversized documents are rejected |
| Images | Normalized PNG/JPEG, longest side at most 2048 pixels; default encoded budget 5 MB (5,000,000 bytes), RODE ceiling 8 MiB |
| Displayed history | 128 messages / 512 KiB; Codex replay also limits recent turns |
| Incoming/outgoing agent lines | 32 MiB / 16 MiB, including newline |
| Displayed tool output | Explicitly shortened to 16 KiB |

RODE combines its transport and memory ceilings with the selected backend's
capabilities. The **Attach…** tooltip shows effective limits and their sources;
rejections identify a RODE ceiling, a backend-advertised limit or a compatibility
default. The selected model's context window still applies separately.

Codex model metadata and ACP initialization report content support. Current
bundled backends do not advertise attachment byte limits, so RODE uses reviewed
compatibility defaults for unknown sizes. Backend updates require a compatibility
review in the tests. Future protocol adapters can supply numeric limits through
the same policy without changing the composer, clipboard or host admission.

Large protocol records are decoded completely or rejected; identifiers, permissions
and executable arguments are never silently truncated. Stderr is retained as a
bounded diagnostic stream separately from JSON-RPC. Use the offered error details
when diagnosing startup or backend failures.

Attachment snapshots belong to their submitted/queued message. Desktop-pasted
files always come from this computer, including in SSH chats. PDFs contribute
extracted text; scanned-only content needs images or OCR. Submitted content may
be retained by the provider; RODE preferences do not store it.

## Response style and provider controls

Codex receives built-in tone guidance as named application context. ACP receives
a separate user-text reminder, subject to that provider's instruction priority.
Tone affects replies, not execution policy or code/documentation style. RODE hides
its hints from displayed history, although the backend may retain them.

Controls apply only after host/provider acknowledgement. Rejected settings keep
the draft and block submission; **Reset saved agent controls** restores defaults.
Codex model/access changes generally apply to the next turn. Clearing an explicit
model/effort override, changing executable/provider or switching specialized tool
modes can require a new conversation. ACP choices come from advertised session
capabilities rather than a universal permission model.

After an editor/helper update, existing live agents retain their loaded controller.
End/start a chat to apply new host behavior. See [validation](validation.md#real-agent-compatibility)
for deterministic protocol checks.
