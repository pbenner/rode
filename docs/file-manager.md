# File manager

Open **File transfers** in the left rail or use **Remote: File transfers** in the
palette. It works locally without SSH. For a remote pane, select the connected
host under **SSH connection**. Enable the File transfers extension if these
controls are hidden.

## Browse and select

Each resizable pane independently shows **This computer** or the selected SSH
host. Both panes can be local, both remote, or one of each. Browsing does not
change your project or its tools.

On first opening, the left pane starts in the current project folder on its
local or SSH host. Use **Current project folder** beside either pane's host
selector to jump back, including to an encrypted project's decrypted mount.
It switches that pane's host when needed and uses the project's permissions
when selecting a new SSH context. The shortcut waits for active file work;
ordinary project changes keep your browsed folders.

Type a path and press **Enter**, use **Parent folder**, or double-click a folder.
The **···** menu offers Home, Refresh, hidden files, New folder and selection
actions. **List view** and **Icon view** are independent per pane; switching keeps
your checked items. Use **Select this folder** to copy the current directory itself.

Click rows to check several entries. With the list focused:

| Key | Action |
| --- | --- |
| Arrows | Move the keyboard cursor; Right enters folders in List view |
| Space | Check/uncheck the current entry |
| Enter | Enter a folder |
| Backspace | Open the parent folder in Icon view |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy / cut / paste files |
| F2 | Rename one item |
| Delete | Open deletion confirmation |

Folders have a distinct background; checked items have a filled checkmark and
accented selection. The keyboard cursor is separate from checked selection.

## Copy and move

- **Copy** / **Move** sends checked entries to the opposite pane.
- Right-click for **Copy** or **Cut**, navigate to a destination and **Paste** from
  its empty-space menu or **···** menu. The file clipboard survives navigation.
- Drag to the opposite pane or a folder row to copy; hold **Shift** when dropping
  to move. A highlighted destination indicates a valid target; Escape cancels.
- Files/folders dragged from the desktop file manager always copy, leaving their
  originals intact. They must be real local filesystem paths.

Directory trees and empty folders are included. Copies/moves reject symbolic links
and special files rather than following them. Operations use saved disk contents;
save editor changes first. Unsaved source edits block moves, and unsaved destination
buffers block replacement on the same host and account. Identical paths on other hosts remain independent.

Existing files require **Skip**, **Replace** or **Rename**, optionally for remaining
conflicts. A blank rename chooses a free name. Existing directories merge rather
than being replaced by files.

## Rename and delete

Use the context menu or a pane's **···** menu for checked entries. Rename refuses
an existing destination. Delete is permanent, includes folder contents and asks
for confirmation naming the host/items; Cancel is initially focused. Deleting a
symbolic link preserves its target.

After a successful rename, affected project-editor paths update. Deletion keeps
open buffers available for **Save As**. File operations are disabled during active
copies. Selecting the current folder for copying never authorizes deleting that root.

## Progress and layout

The **Activity** tray shows queued work, progress, cancellation and **Retry…** for
failed jobs. Drag the pane/queue dividers to resize; double-click or press Home
with a divider focused to reset. Focused dividers also resize with arrow keys.
Short windows show a compact **Activity…** control.

Right-click the File transfers activity icon and choose **Open in separate window**
to detach it. **Reattach** or closing that window returns it. Folders, selection
and running work stay with the view's controller.

## Access and interrupted operations

The local browser uses this computer's ordinary permissions. For SSH, choose:

| Access choice | Scope |
| --- | --- |
| Use current project permissions | Captures the active project's filesystem grants; expires when it changes |
| Use host access (outside project sandbox) | Explicit ordinary access on that SSH connection, surviving project switches |

Neither browsing nor a failed operation widens access. A host/policy reset clears
the file clipboard. Shared folders use a separate project policy; see
[live sharing](shared-folders.md).

Same-host moves use renames when possible. Other moves publish verified copies
before removing unchanged sources; skipped or newly changed sources remain.
A batch is not all-or-nothing. Cancellation abandons the current stage while
completed files/moves remain. After a lost acknowledgement, inspect both sides
before retrying. Automatic synchronization and resumable partial copies are not
implemented.

Project-scoped work cancels when its project changes. Disconnecting its host,
locking an encrypted project or disabling the extension cancels related work.
Normal exit waits for local cleanup. SSH transfers reuse the existing connection
and native helper; no separate transfer tool, remote Python or SFTP subsystem is
required.
