# Configuration and multiple windows

RODE saves preferences on the desktop, including for SSH projects. Separate
processes have independent workspaces and connections; additional editor windows
within one process share its project and document collection. See
[workspace layout](editing.md#workspace-layout) for moving tabs and tools.

## Files and saved settings

| Linux location | Contents |
| --- | --- |
| `${XDG_DATA_HOME:-~/.local/share}/rode/app.ron` | Interface, project, agent and extension preferences, bookmarks and layout defaults |
| `${XDG_DATA_HOME:-~/.local/share}/rode/recovery/` | Private unsaved-draft checkpoints |
| `${XDG_CONFIG_HOME:-~/.config}/rode/connections.json` | Saved SSH profiles |
| `${XDG_CONFIG_HOME:-~/.config}/rode/themes/` | Custom interface/terminal themes |
| `${XDG_CONFIG_HOME:-~/.config}/rode/syntax-themes/` | Custom syntax themes |
| `${XDG_CONFIG_HOME:-~/.config}/rode/extensions/` | Installed extension manifests |

Settings from different windows merge field by field. If both explicitly change
the same setting, its last completed save wins; lists such as path grants are
one setting. Closing an unchanged older window does not revert newer choices.
Unknown fields are retained.

Existing windows keep their in-memory preferences until changed or restarted;
SSH profiles reload when the picker opens. RODE does not continuously watch
configuration or change an active policy behind your back. Custom themes also
load at startup.

Writes happen in the background. Errors preserve malformed/unwritable files and
remain visible; correct the cause and edit the setting again to retry. New files
are private. Stable adjacent `.lock` files coordinate writers and can remain after
exit; do not remove them while RODE runs. They are not evidence of a live process.

Preferences have an 8 MiB size guard, agent settings 128 entries / 256 KiB and SSH
profiles 128 entries / 1 MiB. These configuration bounds are separate from draft
recovery. Use matching RODE versions for concurrently running instances.

## Project settings

Open **Project: Settings and sandbox access** in the palette, or **Project tools →
Settings**. Categories depend on enabled extensions:

| Category | Purpose |
| --- | --- |
| Code tools | Formatting/checking and save hooks |
| Environment | Runtime paths, project variables and Python environments |
| Sandbox | Host filesystem, device and network access |
| LaTeX | Compiler and related tool settings |
| Presentations | Marp build/export settings |

A dot marks unapplied edits. Switching categories preserves drafts. **Save changes**
and **Discard changes** affect the selected category; Environment uses **Apply
environment**, and Sandbox uses **Apply sandbox settings** with a policy probe.
Existing persistent jobs keep their captured environment/policy.

These choices are saved per host/project. [Host monitoring](monitor.md) is configured
separately under **App settings → Host monitor**. See [project tools](project-tools.md)
and [sandboxing](sandbox.md) for each workflow.

## Editing the same document

Local/SSH saves check the submitted content revision and publish atomically.
Conflicting saves preserve the losing buffer and report a conflict. Save As
refuses to overwrite a file created by another writer. Existing permissions and
symlinks are preserved.

For a conflict, save a separate copy or deliberately reload the disk version.
Other applications retain their own locking rules, so external-change detection
is best effort. RODE needs POSIX file locks and atomic publication; unavailable
operations or lock timeouts report errors rather than unsafe overwrites.

## Preference keys

Use the UI for normal configuration. These patterns help when inspecting stored
preferences; all follow the same explicit-change merge rules above.

| Preference | Meaning |
| --- | --- |
| `color_theme`, `syntax_theme` | Independent interface and source palettes |
| `font_size`, `ui_scale` | Source/terminal points and interface scale relative to native DPI; scale range 0.5–2 |
| `terminal_color.<theme-id>.*` | Per-theme foreground/background, ANSI colors and minimum contrast; `theme` restores a default |
| `keyboard.style`, `keyboard.*` | Standard/Emacs/Vim selection and bindings; styles retain separate profiles |
| `host_monitor_interval`, `host_monitor_chart` | Desktop-wide sampling and chart choices |
| `agent_preferences[workspace].personality` | Per-project `default`, `jackson_lamb` or `panne` response guidance |
| `agent_show_completed_tools` | Desktop-wide string `"true"` keeps completed rows visible; default `"false"` groups them |

Window focus, pending keyboard sequences, monitor Start/Stop intent and live
controller state are transient. Preference storage does not make work persistent.
See [shortcuts](shortcuts.md), [themes](themes.md) and [agent policies](agent-reference.md)
for behavior and supported controls.

## Crash recovery

RODE checkpoints unsaved source, structured notebooks and agent composer drafts
in private files. **There is no fixed checkpoint byte-size cap.** Writes run in
the background; a failure reports an error and preserves the last completed copy.
Checkpoints contain plaintext, including remote contents, and are separate from
shared configuration.

After an interrupted window, choose **Recover drafts** or **Discard drafts**.
Recovery opens unbound unsaved buffers with original names for reference. It does
not reconnect SSH, restart jobs or write original files. Use **Save As** when ready.
Live checkpoints cannot be claimed by another window; normal confirmed exit
removes its own checkpoint.

Encrypted-project buffers and composer drafts entered while encrypted work is
active are excluded, including retained disconnected encrypted buffers. Binary
buffers, unedited files, submitted chat history and attachments are excluded too.
Save those explicitly. Recovery covers the latest completed checkpoint, so edits
still being processed at a crash may be absent.
