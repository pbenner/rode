# Editing

Open a file with **Ctrl+P**, create one with **Ctrl+N**, and save with **Ctrl+S**.
The same workflow serves local and SSH projects. Use **Ctrl+Shift+P** for commands
and the [shortcut reference](shortcuts.md) for all default keys and editing styles.

## Files, tabs and saves

The shared file browser supports path entry, hidden files, parent navigation and
keyboard selection. Double-click a folder/file, or use arrows and Enter. Save As
lets you choose a new destination. Browsing uses the displayed host and project
access rules.

Clicking a file in Explorer reuses an italic preview tab. Editing it keeps the tab
open automatically. Double-click the file or its tab, or right-click the tab and
choose **Keep open**, to retain it while browsing other files. Files opened with
**Ctrl+P** stay open too.

Tabs support drag reordering, middle-click close and previous/next cycling with
**Ctrl+PageUp/PageDown** or **Ctrl+Shift+Tab / Ctrl+Tab**. Overflow controls reveal
hidden tabs. **Ctrl+F** opens literal find/replace, with case-sensitive or
Unicode-aware case-insensitive matching.

A save checks the original content revision and preserves newer typing. An
external-change conflict keeps your edits open; save a separate copy or deliberately
reload disk contents. Save As does not silently overwrite an unrelated file.
See [concurrent saves and crash recovery](configuration.md).

Text/binary documents have no fixed file-size ceiling and load into RAM. Raster,
tool-input and directory limits remain separate. LSP and recursive project search
are not implemented.

## Text editing menus

Right-click a text field or press **Shift+F10** while it is focused for **Cut**,
**Copy**, **Paste** and **Select all**. Cut/paste edits use the normal undo history.
This includes chat prompts, Git commit messages, searches and settings. Opening
the menu preserves the caret and selection. Password fields disable copying/cutting;
read-only fields allow selection/copying. The prompt's Paste also accepts images
and files as attachments.

## Word wrap

Use **View → Word wrap**, **Alt+Z**, or **Editor: Toggle word wrap**. Wrapping is off
by default and saved across editor windows. It reflows long lines without editing
source, changing native undo or inserting newlines. Line numbers, Git markers and
diagnostics continue to use original file lines.

## Git line changes

With Git enabled and available, green bars mark added lines, blue bars modified
lines and red triangles deletions. Click a marker for the change preview; Previous/
Next navigates changes, and Escape closes it.

**Revert change** edits only that buffer block back toward HEAD. Save to publish
it; ordinary Undo/Redo reverses/repeats the edit. The staging area is unchanged.
For a new file, reverting its added block clears the buffer without deleting it.

Markers compare HEAD with current text, including staged and unsaved changes.
Staging/saving alone does not clear them. Unavailable Git, denied reads, binary
entries omit markers. Sources above 1 MiB or 50,000 lines and comparisons over
the time budget also omit them. Git reads follow the project policy independently
of the Git panel's chosen execution mode.

## Explorer context menu

Right-click a file/folder or use **Shift+F10** with it focused:

| Action | Behavior |
| --- | --- |
| Open as project | Prefills the project picker on the same host; normal guards still apply |
| Open as encrypted project… | Prefills the encrypted-project form without unlocking/creating storage |
| New file / New folder | Creates a named entry in the chosen folder |
| Rename | Updates affected open paths while preserving buffers |
| Duplicate | Copies saved contents to a new name, refusing an existing destination |
| Delete | Confirms permanent removal; open buffers remain available for Save As |
| Copy path / Copy relative path / Refresh | Uses the selected host entry |
| Open as hex / inspect binary | Opens the file's byte representation |

Folder deletion is recursive; deleting a symlink preserves its target. Explorer
duplication preserves links as links (file-manager transfers have a different
symlink policy). Mutations follow project permissions and are unavailable during
conflicting file operations. A name retained by an open buffer cannot be reused;
close it or Save As first.

## Workspace layout

The left rail's **Explorer** and **Connections** share one resizable sidebar.
**Project tools** opens the full-width tool view, initially Chat, then remembers
your chosen tab. Close tools or open a file to return to editing. Application
views such as file management, monitoring and Stocks are separate from project tools.
Disabled extensions hide their controls.

The header offers **Open project…**, **Close project**, or **Close & lock** according
to the active context. **Ctrl+Shift+O** opens another folder. The footer separates
connection, project path and access mode; SSH also exposes Disconnect. See
[remote connections](remote.md) and [encrypted projects](encrypted-projects.md).

Implicit startup prepares CWD in Normal mode and shows Welcome with Explorer
hidden. The RODE logo / **View → Welcome** shows that page without discarding files,
drafts or jobs. Empty editors use the same Welcome view.

Welcome lists live RODE services across all projects on this computer, or on the
connected SSH host. The scrollable list shows chats, terminals, Slurm allocations
(including queued requests), kernels, debuggers and model servers, with their
status, attached views and project path. It refreshes automatically while visible;
**Manage chats**, **Manage terminals** and **Slurm** open the existing controls.
Viewing the list does not start or attach to services.

Right-click file tabs to move them to additional editor windows. Those windows
share the project/documents; closing one returns its tabs to the main window.
**Detach** moves the whole tools view; **Detach tab** / **Open in separate window**
moves one tool. Reattach or close its window to return it without restarting work.
Application views offer equivalent actions through their rail context menu.

## Keyboard pane navigation

With Standard defaults, press **Ctrl+Space**, release Ctrl, then **A** to show
keyboard hints, or **G** to find a visible control by name. Choosing a hint/result
focuses it; press Enter/Space to activate normally. Escape cancels.

**View → Keyboard shortcuts…** selects Standard/Emacs/Vim and edits bindings.
Emacs/Vim source panes use their own leader; terminals/dialogs retain Ctrl+Space.
See [pane commands and keymaps](shortcuts.md#pane-and-control-navigation).

## Interface and text size

**View → Interface scale** resizes the whole GUI relative to monitor DPI, with
50–200% presets and 5% Smaller/Larger actions. **Ctrl+0** resets to system scaling
outside the terminal. **View → Editor font size** or **Ctrl+Plus/Minus** adjusts
source/terminal text separately; the source default is 15 pt. Existing saved sizes
are retained. Image canvases use their own zoom when focused.

Appearance changes preserve buffers and running sessions and save on the desktop.
See [themes](themes.md), [document viewers](pdf.md) and [terminal controls](terminals.md)
for their specialized display settings.
