# Persistent terminals

Open **Project tools → Terminal** or press **Ctrl+Shift+T**. Local and SSH shells
run in a native host service, independently of their views; tmux/screen is not
required. Hiding tools leaves the view attached and its shell running.

## Everyday use

Open **New terminal**, choose **Project host** or a running Slurm job, then choose
**Sandboxed** or **Outside sandbox**. Selecting a target alone creates no shell.
New terminals start with **Persist: off**; existing terminals stay intact.
Sandboxed creation requires an active project policy. Run/Build/tasks continue
to use the project policy even if your current shell runs outside it.

Switch shells through the terminal tabs. New shells receive the applied project
environment; existing/reattached shells keep their original one. Changing a
selector never injects activation into a running command.

**Terminals** lists running shells on this host. Use Attach, Rename or End there.
Exited sessions disappear automatically; their already displayed output remains
in its tab. The same manager lists notebook/debugger runtimes separately.

### Selection and keyboard input

Drag to select output. **Ctrl+C** copies a selection; with no selection it
interrupts the program. **Ctrl+Shift+C**, **Terminal: Copy output**, or the right-click
menu copy the selection/visible output. Scrolling, resizing or changing output
can clear selection so it cannot copy unrelated text.

**Ctrl+Left/Right** forwards word-motion keys to shells that support them. Tab,
arrows and ordinary control keys belong to the shell outside RODE navigation
sequences. Use the [shortcut reference](shortcuts.md) for pane commands.

## Keep and reattach a session

**Persist: on** keeps a shell after its last attached view closes. Switch it at
any time without restarting work; wait for acknowledgement before leaving.
It belongs to the session and updates across shared views. The control becomes
available after its connection is established and waits for pending changes.

**Detach session** releases only this view and requires persistence first.
In narrow panes, it and Manage terminals are under **More**. By contrast,
**Detach tab** / **Open in separate window** merely moves the UI; Reattach or
closing that window docks it without ending the shell.

Reopen the original host/project and choose **Terminals → Attach**. Sandboxed
sessions require their original access policy. Reattachment preserves shell PID,
commands and environment. Several windows may share a session: keystrokes go to
the same shell and its dimensions follow the smallest attached view.

## Closing RODE

After protecting unsaved documents, terminal lifetime follows the host's setting:

| Session | After its last view closes/disconnects |
| --- | --- |
| Persist on | Remains available through Terminals |
| Persist off | Ends its shell and owned work |
| Temporary shell | Stops with its owning window/project; cannot enable persistence |

Closing one view does not end a session still attached elsewhere. **End** explicitly
stops the shared shell for every view. Startup/persistence operations still pending
must finish; failures remain visible and can block a waiting exit.

For compute shells, **Persist: on** also retains their [Slurm allocation](slurm.md)
while the shell is alive. The allocation's **Keep after disconnect** preserves an
unused reservation; it is not required for a live persistent shell. Ending a
shell ends its step. The allocation remains while its view, another consumer or
**Keep after disconnect** retains it; otherwise it is released automatically.
Persistence cannot survive node reboot, service termination, allocation expiry or
site logout policies that kill user processes.

## Bash prompts and colors

RODE renders your shell's existing prompt (`PS1` for Bash); it does not replace
shell startup files. Bold basic ANSI foregrounds use bright palette entries, so
bold black/blue prompts use **Bright black/blue**. Bash's `\[...\]` markers still
need to surround nonprinting escape sequences for correct cursor widths.

Use **View → Terminal colors…** to adjust swatches and contrast without restarting
commands. See [theme controls](themes.md#terminal-colors). SSH X applications have
separate [forwarding requirements](ssh-reference.md#x11-applications); after a
reconnect, create a new terminal for the new display environment.

## Remote helper and packaging

`cargo xtask install` and normal packages supply a matching helper. See
[SSH helper setup](ssh-reference.md#host-service-backends) for explicit paths,
static/cross-architecture builds, discovery and upgrades. A current editor/helper
protocol match is required; updating files does not replace a running service.
Account for retained work before restarting it.

## Lifetime and limits

The per-user service uses a private host-specific runtime directory, normally
`~/.cache/rode/session-<host-hash>/`, and may be shared by RODE processes on that
host. `RODE_SESSION_DIR` explicitly selects another private absolute directory.
Do not remove service locks/control metadata while jobs run.

An empty service exits automatically; live terminals, agents, kernels, debuggers
and return tunnels retain it. List polling and completed tabs do not. Jobs remain
in host memory, not a durable terminal-log store.

There are up to 32 live terminal sessions, eight attached views per session and
16 terminal views per window. Scrollback is bounded to 1,000 rows. If a viewer
falls behind, bounded buffering pauses terminal output until it catches up;
large listings do not disconnect the view. Save important output through your
program/shell when a durable log is needed.
