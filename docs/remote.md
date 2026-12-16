# Remote connections

RODE connects through its embedded Rust SSH client by default. You can explicitly
choose OpenSSH for configuration the embedded client does not support. Files and
project tools run where the project lives; credentials stay on their host.

## Connect and open a project

1. Open **Connections** in the left rail and choose **Connect SSH…**.
2. Enter a host or SSH alias and connect. If authentication needs input, RODE opens
   **SSH authentication** automatically. Enter the response and press **Enter** or
   **Continue**. **Cancel connection** or **Escape** stops the login.
3. Choose **Open project folder**, browse the remote host and confirm **Open project**.
4. Use **Explorer** for files and **Project tools** for Chat, Terminal and other tools.

The bottom status bar separates **SSH · user@host**, the project path and the
actual access mode. Connecting/reconnecting preserves the selected view, sidebar
width and detached windows. Open Terminal when you need login output or a shell.

Blank optional fields defer to SSH configuration. The form supports user/port,
identity file, ProxyJump, an alternative SSH config, backend, X11 settings and an
optional remote helper path. Give a connection a name if you prefer a label to
its address.

## Saved connections and projects

**Save profile** stores connection settings, not passwords. Click a saved SSH
connection to connect; right-click it to edit, rename, remove or reorder it.
Dragging rows also changes their order. Removing a saved profile leaves SSH
configuration, keys and an active connection intact.

Saved projects reopen a folder and its access choices, reusing a matching live
connection. Use the small bookmark icon beside **Saved projects** to save the
current project. See [project bookmarks](extensions.md#project-bookmarks), including
encrypted projects and optional shared-folder recipes.

The Connections sidebar is independent of Explorer. It can detach through its
activity-icon context menu without changing the open project.

## Command-line connections

An existing alias works directly:

```sh
rode --ssh workstation --remote-path '~/projects/simulation'
```

A direct connection can include a jump host:

```sh
rode --ssh compute.internal \
  --user researcher --identity ~/.ssh/id_ed25519 \
  --jump researcher@login.example.org \
  --remote-path /scratch/researcher/simulation
```

Use `--ssh-config FILE` for an alternative configuration and
`--ssh-backend openssh` for the compatibility client. Literal aliases from the main
config appear in the picker; aliases in included files can be entered manually.
See [client compatibility](ssh-reference.md#client-compatibility).

## Disconnect and reconnect

Choose **Disconnect** in the top header, **Disconnect SSH** from the status badge,
or **Remote: Disconnect SSH** in the palette. Explicit disconnect closes file tabs
across editor windows after unsaved-change/save checks. Explorer returns to the
local working directory in Normal mode; view placement stays as it was.

Unexpected connection loss keeps open files and unsaved edits as disconnected
buffers. **Save As** creates a local copy; **Remote: Reconnect SSH** reconnects to
the original project and can restore their bindings. Remote paths are never used
for local file access. Check uncertain writes before repeating them.

Agents, terminals, kernels and debugger jobs follow their individual persistence
settings. Retained jobs remain on their original host and policy; reconnect and
reattach through the relevant tool. See [terminal lifetime](terminals.md) and
[background agents](agents.md#background-agents).

If login fails, Terminal retains a read-only **SSH ERROR / host** view. Right-click
for **Copy visible output**. This is diagnostic output, not a local shell; use
**New terminal → Outside sandbox** for a fresh local terminal. Retry through
Reconnect after correcting the cause.

## Project folders and sandbox mode

**Open project folder** browses the connected host. **Open local folder** explicitly
switches back to this computer. Remote project changes reuse the authenticated
connection and protect unsaved buffers.

Enable sandboxing in the project picker or project settings. The selected backend
is probed on the host. **Normal · unavailable** means the requested policy could
not be enforced; an already active sandbox never retries a failed operation
outside it. See [sandbox access](sandbox.md) and [encrypted projects](encrypted-projects.md).

## Host-service backends

Remote operations require a compatible native `rode-sessiond` helper on a Linux
x86_64 or aarch64 host. RODE can reuse a preinstalled helper or deploy a matching
verified binary supplied with the desktop installation. It never implicitly
builds/downloads a helper or requires Python for general file and shell operations.

Use [SSH helper setup](ssh-reference.md#host-service-backends) for prerequisites,
explicit paths, architecture/libc differences and upgrades.

## File transfers

The [file manager](file-manager.md) supports local/local, remote/remote and mixed
panes, drag and drop, copy/cut/paste, moves and confirmed file operations.

## Shared folders

[Shared folders](shared-folders.md) expose a folder live on the other host through
SSHFS. They are project tools, with explicit access and unmounting requirements.

## Compute-node return tunnels

[Return tunnels](tunnels.md) keep a route through a relay to a host that may become
unreachable directly. Saved setups and running tunnels have separate lifetimes.

## X11 applications

Enable **Forward X11 when available** in the connection form to use remote X
applications. The [X11 reference](ssh-reference.md#x11-applications) explains required
server tools, trust settings and what happens on disconnect.
