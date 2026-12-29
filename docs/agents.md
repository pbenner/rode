# Agent chat

Open **Project tools → Chat** or press **Ctrl+Shift+A**. Choose a provider, type a
message and press **Enter** or **Send**. **Shift+Enter** inserts a newline.
[Set up your provider](agent-setup.md) before the first message.

Use **Tone** to select a reply style. For Codex, RODE merges the selected tone
with Codex's existing custom instructions and configures it when opening a new
or saved chat. Changing Tone leaves an active Codex conversation as it is; choose
**New chat** to apply the new selection. Claude Code uses native output styles
when opening a new or saved chat, with its coding instructions retained. Default
inherits Claude's own configured style. Other ACP agents apply the selected tone
to the next message. Tools, permissions and reasoning stay the same.

The agent runs on the computer hosting the project, in that project's folder.
Opening Chat starts no conversation. Check the displayed host and sandbox mode,
especially when working over SSH. Agents read saved files; use **Save all** when
the composer reports unsaved editor buffers.

## Messages and attachments

Follow-ups continue the same conversation. **New chat** starts over once the
agent is idle; use **Stop** first if it is still working. A changed host, provider
or interpreter may require a new chat or reattachment rather than sending your
draft to a different context.

Use **Attach…** for images, PDFs and UTF-8 documents. The picker starts on **This
computer**; an SSH chat can also browse **Project host**. **Ctrl+V** pastes desktop
clipboard images or copied files into the prompt. Plain text, paths and URLs stay
text. Remove an unsent attachment with **×**.

PDF attachments supply extracted text, not their page artwork. Scanned PDFs need
image attachments or OCR text. Export Office documents to text or PDF first.
Each message accepts up to eight files; oversized content is rejected. Images may
be reduced. See [attachment limits](agent-reference.md#attachments-and-display-limits).

Replies from all agent backends support selectable Markdown, code, tables,
LaTeX equations and inline project images. For example, `![Result](plots/result.png)`
displays an image relative to the project folder. Absolute paths and local file
URLs refer to the project host, including SSH projects. Click an image to open
the full viewer; right-click to reload it or copy its path. Sandbox restrictions
still apply, and external image URLs are not downloaded automatically.

Interactive HTML visualizations returned by agents appear directly in the chat.
Drag the grip along the bottom to adjust the height; double-click it to reset.
Use **Reload** to reread the file or **Open** for the full HTML viewer. External
scripts and styles require **Web resources** and the project's network permission.
The HTML file and linked assets are read on the project host, including over SSH.

Code examples keep their literal contents. Copy a
selection or use **Copy response**. Completed successful tools collapse into
**Completed activity**; expand a group to inspect it. Enable **Agent settings →
Keep completed tool activity visible** to keep every tool row visible.

Use **Agent settings → Automatically reopen the last conversation** to return
to the chat you last had open for each project and agent. This desktop-wide
option is enabled by default and can be turned off. It reconnects a free running
chat or restores that exact conversation from backend history, without sending a
message. Chats controlled by another window require an explicit takeover in
**Running**. **New chat** clears the remembered conversation for the current
project and agent. RODE saves only
opaque conversation references; transcripts remain with the backend on its host.
If no conversation has been remembered yet, open one from **History** or start a
chat once.

Drag the divider above the Send toolbar to resize the composer; double-click to
reset. With the divider focused, **Up/Down** resizes and **Home** resets it. At the
start of the input (**Ctrl+Home**), **Up/Down** recalls earlier prompts; Down past
the newest restores your draft.

## Skills and commands

Use **Skills…** beside **Attach…** to search the selected agent's skills and
commands. Selecting an entry, or pressing **Enter** in the search field, inserts
its invocation into your draft; add arguments and send when ready. Typing a
standalone **$** in Codex or **/** in an ACP chat opens the same picker.

Codex can list skills before the first message; **Refresh** reloads them from the
project host. Claude Code and other ACP agents advertise commands after a
conversation starts and update that list automatically. Scope and source paths
appear when the backend supplies them. Skills must be installed and accessible
where the agent runs, including inside the project's sandbox.

## Model and access controls

**Model** and **Access** / **Permissions** sit in the Send toolbar, left of
**Persist**. Stop the active turn before changing them. Settings are saved per
host/project; the current chat shows the host's acknowledged choices.

Codex's Model menu groups advertised models and reasoning efforts in matching
submenus. The Model submenu also accepts a custom ID. **Refresh models** expires
Codex's cached list on this host and asks for updated choices. It preserves your
conversation, selection, credentials and settings. The existing sandbox must
allow updating the cache; previous choices remain available if refresh fails.
The list reflects what the installed agent advertises; an older Codex may need
an update before it can advertise newly released models. Model-server
connections use the model ID served by the selected endpoint. Claude and other
ACP agents supply their own available controls. A listed model does not guarantee
account access to it.

Chat checks account metadata without starting a conversation. Codex reports its
account directly; Claude Code and other ACP agents use their advertised account
status capability. Missing sign-in shows **Account settings** and **Check again**.
Unsupported or unavailable checks show **Account status unknown**, and sending
remains possible. **Settings → Account → Check account** retries the check. Local
model-server connections skip cloud sign-in checks.

| Codex access | Effect |
| --- | --- |
| Read only | Disallows tool escalation and project writes |
| Edit project files only | Uses confined native file tools; no agent-requested commands |
| Project access | Ordinary workspace editing, with permission requests when needed |
| Full access | Uses the permissions left inside the enclosing project policy; in Normal mode, ordinary host permissions |

With an active RODE sandbox, ordinary coding is shown as **Access: Project
sandbox**. The stricter read-only and file-only choices remain available.
Agent approvals never widen the outer sandbox. **Never ask** declines permission
requests; it does not grant extra access. See [access and networking](agent-reference.md)
for file-only requirements and using a model with offline command execution.

## Questions and queued follow-ups

Structured questions appear in an answer form that preserves your draft and
attachments. Choose a suggested option or enter text, then **Send answers**.
**Enter** submits; **Shift+Enter** adds a newline. Some questions allow partial
answers while the agent continues independent work. Selecting an option never
sends it automatically.

Unanswered questions pause queued follow-ups. If delivery fails, the answer draft
stays available. Unconfirmed delivery is not automatically resent; wait for its
acknowledgement or use the offered Stop/dismiss action. Ordinary questions written
in prose are answered with a normal follow-up.

While the agent is busy, **Enter** or **Queue** adds a follow-up instead of
interrupting it. Up to 16 queued messages run sequentially after successful turns.
Each retains its own attachment snapshots.

- Use **↑ / ↓** to reorder, **Edit** to change a prompt, or **Delete** to remove it.
- In a prompt edit, **Enter** saves and **Shift+Enter** inserts a newline.
- **Pause queue / Resume queue** controls dispatch. Stop, failed turns and lost
  backends pause remaining messages; resume them explicitly.
- Drag the divider above **Queued** to resize the list independently of the composer.

Queues belong to their conversation and remain in host memory. Auto/On sessions
can continue them after the view disconnects; unanswered questions and edited or
paused prompts still need your input.

## Undo last edits

After a prompt finishes, **Undo last edits** reverses all its recorded text-file
changes on the original project host, including supported created/deleted files.
Repeated edits to a file are undone together, restoring its contents before that
prompt; changes from earlier prompts remain.
Save or discard unsaved buffers first. If an affected file has changed since the
record was prepared, Undo refuses to overwrite the later edits.

Undo works locally and with either SSH backend, including outside a Git
repository; the host needs Git as a patch engine. It does not change repository
history or send another model prompt. Binary files, command side effects and
unreported edits are not covered. The record belongs to the latest prompt and
is lost when that session ends. See [Undo scope and limits](agent-reference.md#undo-scope-and-limits).

## Background agents

**Persist** controls what happens when the controlling view closes or disconnects:

| Mode | After detachment |
| --- | --- |
| Auto (default) | Finishes accepted work and queued prompts, then exits; questions or held work remain available |
| On | Also retains an idle conversation until explicitly ended |
| Off | Stops the agent |

Hiding Chat or minimizing the window does not detach it. A mode change takes
effect when the host acknowledges it. Running jobs retain their original host,
environment and sandbox policy.

Use **Running → Attach** to continue a live session under its original project
and policy. **End → Confirm end** stops it and its tools. If a crashed desktop
left a controlling attachment, **Take over → Confirm takeover** replaces that
view while preserving the conversation and process. It also disconnects a healthy
old view, so use it only when you intend to take control.

After a crash or network loss, attachment expiry can take up to 45 seconds.
Encrypted-project locking stops an idle Auto agent; running/held Auto work must
finish or be ended, and On agents require explicit End.

## Saved conversations

**History** browses conversations saved by the selected backend. **Running** lists
live RODE agents; the two lists serve different purposes.

History starts with the current project. Use **Show → All projects on this host**
to inspect the backend's other folders, **Load more conversations** for older
entries and **Refresh** after ownership changes. Foreign-project rows cannot
restore into the current project.

Restoring continues a saved conversation. Stop active work first. Deletion is
confirmed and protects open/active conversations; end the owning session before
deleting its history. Cancellation leaves completed deletions in effect.
Capabilities vary by provider. File-only mode permits browsing but not saved-chat
restore/deletion.

RODE displays a bounded recent transcript while the backend retains full context.
It does not keep a separate transcript database. **New chat** does not delete
saved conversations.

## Response personalities

Use **Tone** to select Default, Jackson Lamb or Panne. The choice applies to the
next message, including follow-ups, without changing tools, permissions or model.
Default clears RODE's extra style guidance. Delivery varies with the backend and
model; it is guidance rather than a guarantee about wording.

If **Tone not applied** appears, resolve the reported host setting before sending.
Your draft and queue remain intact. See [provider differences](agent-reference.md#response-style-and-provider-controls).

## Recovering after a failure

**Recover agent** reconnects to the saved backend conversation without repeating
the interrupted prompt. Check which work completed before sending again, then
resume the paused queue explicitly.

If restoration is unavailable, **Recovery options → Start new context · keep queue**
preserves queued work and the draft without sending earlier displayed messages
as context. A failed operation never retries outside its project policy.

For setup errors, check [provider installation](agent-setup.md), [SSH authentication](remote.md)
and [agent policies and limits](agent-reference.md).
