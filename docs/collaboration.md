# Collaborative editing

RODE's optional **Teamtype** extension connects text buffers to a Teamtype daemon
on the project host. Other participants can use Teamtype integrations for VS
Code/Codium, Neovim, Emacs and other supported editors. This does not connect to
Zed's built-in collaboration sessions.

## Set up

1. Install [Teamtype](https://github.com/teamtype/teamtype) on each participating
   host. RODE does not download it. For example, `cargo install --locked teamtype`.
2. Update/install RODE normally. The `rode-teamtype` provider is included with
   source installs and Debian packages. On SSH, install both the provider and
   Teamtype on the **SSH project host** too; there is no automatic upload or
   desktop fallback.
3. Enable **Teamtype** in **Extensions**, then open **Project tools →
   Collaboration**, or run **Teamtype: Collaboration** from the command palette.

Use **Check installation** to check the selected project host. If Teamtype is
outside its PATH, set its executable in **Extensions → Teamtype → Settings**:

```json
{"teamtype": "/absolute/host/path/to/teamtype"}
```

This changes the engine executable, not the included provider executable.

## Share and join

**Share project…** opens `teamtype share --directory PROJECT` in a dedicated
project terminal. Teamtype may ask to initialise its `.teamtype` directory. Share
the displayed one-use join code with the other participant through your usual
communication channel.

To join, open a dedicated project folder, enter the received code and choose
**Join project…**. The resulting terminal runs `teamtype join CODE --directory
PROJECT`. Join codes remain temporary UI input, not extension preferences.

After the daemon is running, choose **Connect editor**. Existing clean source
tabs and subsequently opened clean text files join the session. Save or close
unsaved files before connecting; save new files before they can join. Other
participants need their own Teamtype daemon and editor integration.

The provider runs under the prepared local/SSH project's actual sandbox policy
and environment. Sharing/joining terminals use the ordinary captured project
policy. A daemon started elsewhere retains its original launch policy. Sandbox
restrictions or missing executables produce errors; RODE does not grant extra
paths or change execution mode automatically.

## Editing and lifetime

**While connected, Teamtype synchronises shared files to disk automatically.**
The panel shows the connection and participating files; remote cursors appear
in source editors. Terminals, agents, notebook kernels and execution environments
are not shared with peers.

RODE admits remote changes only for the current host, document and editor
revision. It does not echo them back as new local edits. Native selections move
with the replacements. A remote edit establishes a new undo boundary: local undo
history before that boundary is cleared, so undo cannot revert a peer's changes.
Local edits after it use the normal undo controls.

Save requests an on-host checkpoint rather than overwriting Teamtype's file.
Only a matching source snapshot updates RODE's saved baseline. An unfinished
checkpoint leaves the buffer dirty. A disconnect or provider failure retains
open buffers and their unsaved text. Reconnect starts a fresh revision exchange.

**Disconnect editor** stops this editor connection, leaving independently owned
sharing terminals running. Close the sharing terminal to end its daemon, subject
to the terminal's ordinary **Keep after disconnect** setting. Changing projects,
disabling/replacing the provider or closing RODE stops its editor connection.

The initial implementation supports up to **32 open source files**, each at most
**1 MiB**, with at most **64 peer cursor records** and **16 selections per peer**.
Rendering is capped at 32 remote carets per source view.
Notebook models, binary editors, CSV grids and read-only previews are excluded.
Source files opened outside the captured project are never sent to the provider.
Teamtype's directory synchronisation can still transfer files that are not open
in RODE; these editor exclusions do not filter the directory being shared.

## Development

The independently replaceable provider is in `crates/rode-teamtype`. It speaks
bounded JSON lines to RODE and translates them to Teamtype's documented
Content-Length JSON-RPC protocol. It does not link Teamtype code. Teamtype itself
has its own AGPL licence and is distributed separately.

```sh
cargo test --locked -p rode-extension-api -p rode-teamtype
python3 scripts/ui_display.py -- python3 scripts/test-teamtype-ui.py
RODE_TEST_TEAMTYPE=/path/to/teamtype python3 scripts/test-teamtype.py
```

The native UI test uses a deterministic protocol fixture. The opt-in real-daemon
test starts a private daemon without publishing a join code and exercises two
editor clients, concurrent edits, Unicode paths, checkpoints and cursor updates.
The provider has been tested with Teamtype 0.9.3.
