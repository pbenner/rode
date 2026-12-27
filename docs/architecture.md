# Source architecture

RODE is a native desktop editor with shared Rust services for local and SSH
projects. The desktop owns documents and interaction; host services own execution
and any jobs that must survive a disconnected view. Independently built extensions
use versioned executable protocols.

This guide explains the main boundaries and the reasons for them. Use
[Development](development.md) to get started and the [validation reference](validation.md)
when testing a particular subsystem. The [behavior baseline](behavior.md) links
user-visible contracts to their regression evidence. Detailed API and lifecycle
contracts live in the owning modules' Rust documentation.

## Components

| Component | Responsibility |
| --- | --- |
| `rode` | egui/eframe desktop, documents, navigation and native views |
| `rode-host-protocol` | Host wire types, framing and helper compatibility |
| `rode-host-core` | Files, Git, environment, sandbox, tools and host process services |
| `rode-agent-core` | Codex/ACP controllers, history, queues and access-policy state |
| `rode-runtime-core` | Notebook/debugger controllers, managed model contracts and process lifetime primitives |
| `rode-session` | Native host gateway and persistent terminal, agent and runtime service |
| `rode-bwrap` | Pinned bubblewrap/libcap build and native sandbox fallback |
| `rode-extension-api` | GUI-independent manifest, tool and panel contracts |
| `rode-stocks` | Included market-data provider executable |
| `rode-quarto` | Included Quarto source-notebook and publishing provider executable |

The native helper links no desktop UI libraries. General host operations need no
Python; interpreter inspection and the Jupyter bridge remain language-specific
adapters. The desktop and helper share the service implementations.

```text
Desktop -> captured local service or SSH host gateway -> project operation
                                                       within its prepared policy

Disposable desktop views <-> host session service -> retained jobs

Desktop extension host <-> independent extension executable
```

## Source map

Start with the owner of the behavior being changed:

| Area | Entry points |
| --- | --- |
| Application composition and exit | `src/app.rs`, `src/app/lifecycle.rs` |
| Workspace and guarded transitions | `src/app/workspace.rs`, `src/app/transitions.rs` |
| Documents, saves and editor windows | `src/app/documents.rs`, `src/app/editor_operations.rs`, `src/app/editor_windows.rs` |
| Source rendering and input | `src/app/editor_view.rs`, `src/app/input.rs`, `src/app/navigation/`, `src/keyboard.rs` |
| Areas, sidebars and docking | `src/app/presentation.rs`, `src/app/sidebar.rs`, `src/app/tool_windows.rs` |
| Host tools and telemetry | `src/app/host_tools.rs`, `src/app/monitoring.rs` |
| Worker dispatch and reply admission | `src/app/workers.rs`, `src/app/execution.rs` |
| Chat and terminal controllers | `src/app/agents/controller.rs`, `src/app/sessions/controller.rs` |
| Project-service polling, discovery and cleanup | `src/app/project_services.rs`, `src/app/project_services/runtimes.rs` |
| Host runtime registration, attachment/replay and execution | `crates/rode-session/src/runtimes/` |
| Project tools and Git | `src/app/workbench/`, `src/app/git_gutter/` |
| Documents and notebook views | `src/app/pdf_view.rs`, `src/app/notebook_view.rs`, `src/notebook.rs` |
| HTML browser previews | `src/html/`, `src/app/html_view.rs` |
| Notebook kernel coordination | `src/app/notebook_view/session.rs`, `src/app/notebook_view/shutdowns.rs` |
| File manager and shared folders | `src/app/transfers/`, `src/transfers/`, `src/shared_folders.rs` |
| Allocations and compute targets | `src/app/slurm_view.rs`, `crates/rode-host-core/src/slurm/` |
| Model profiles and inference views | `src/app/model_servers/`, `src/runtime.rs`, `crates/rode-runtime-core/src/inference.rs` |
| Encrypted projects and bookmarks | `src/app/vaults/`, `src/app/project_bookmarks/`, `crates/rode-host-core/src/vault.rs` |
| Session server admission and PTY ownership | `crates/rode-session/src/server.rs`, `crates/rode-session/src/terminal.rs` |
| SSH and helper deployment | `src/ssh/`, `src/host/native/` |
| Extensions | `src/app/extension_panels/`, `src/extensions.rs`, `crates/rode-extension-api/` |
| Appearance and shared layout | `src/theme/`, `src/app/layout.rs` |
| Preferences and draft recovery | `src/persistence.rs`, `src/app/crash_recovery/` |

Adjacent `tests.rs` modules cover local invariants. Integration tests under
`tests/` exercise service boundaries; `scripts/test-*-ui.py` checks native input
and visible behavior. Build the [private-item API documentation](development.md#code-and-documentation)
for the complete module map.

## Following an operation through the code

Most operations follow the same path:

1. A native widget or keyboard action submits an intent to its domain controller.
2. The controller checks readiness and captures the host, policy, source snapshot
   and relevant identities.
3. A worker or host service performs the operation outside the UI thread.
4. The reply returns to its owner, which checks that its context is still current.
5. The owner applies the acknowledged result and requests a repaint.

For example, opening a file starts in `app/workers.rs` and completes through
`workers/completions.rs`. Formatting and saving also retain the submitted buffer
version, so newer typing remains unsaved after an earlier write completes.

### Ownership rules

- **Host authority is captured.** A remote failure cannot retarget work to the
  desktop. Requested sandbox settings and an actually active plan are distinct.
- **Replies need admission.** Workspace generations reject old contexts; request
  tokens reject superseded work; document/cell IDs survive reordering; source
  versions protect edits. Cancellation alone cannot reject an already queued reply.
- **Input precedes ownership changes.** Save, tab changes and close guards wait
  for the native editor to acknowledge earlier input. All editor windows share
  document and project owners.
- **Views do not own retained jobs.** Hiding or detaching a panel changes
  presentation. Session persistence and explicit termination control host work.
- **Cleanup needs acknowledgement.** Accepting Stop, Save or Lock is not proof
  of completion. Owners retain pending work and report failure through exit and
  project-change guards.

Native editor selections use zero-based character offsets; file slicing and
protocol lengths use UTF-8 bytes. Diagnostics and displayed page numbers are
one-based. Document these conversions where they occur. Display and recovery
paths do not themselves authorize filesystem access.

## Design decisions and tradeoffs

### Native UI and work on demand

egui/eframe keeps interaction native without an embedded browser application.
Cached layouts, virtualized rows and workers keep ordinary rendering independent
of slow I/O. The first activation of a tool may need to wait for its result;
performance claims require measurements of the affected workload.

The presentation controller owns area, sidebar and docking choices independently
of project execution. Explorer and Connections share one sidebar container and
width. Secondary windows share document/service owners rather than creating
independent workspaces. This preserves drafts and jobs when their views move.
Host tools retain their selected host independently of project presentation.

### Host-owned jobs

Terminals, agents, notebook/debugger runtimes and managed models live in the host session service.
The desktop's project-service coordinator orders polling and context resets;
its runtime-discovery owner retains approved shutdown acknowledgements across
project changes. Terminal views and scheduler/model controllers keep their own
domain state. Shared Slurm target metadata lives in `rode-runtime-core`; launch
operations and scheduler ownership checks stay in `rode-host-core`.
The host runtime registry owns job lifetime; attachment/replay and controller
execution use that same owner. Encrypted-project form drafts are separate from
lease ownership, and lock phases retain their continuation until unmount is acknowledged.
Session dispatch consumes an authenticated connection; PTY creation and idle
shutdown retain their shared synchronization. Notebook kernel sessions own
attachment, execution settings and restart state across parsed-content replacement.
Only presentation caches are rebuilt. Source-to-cells parsing uses a single-use
document ticket committed after native input, so late replies cannot replace newer work.
The window shutdown registry retains kernels
through failures and closed tabs; sessions observe its shared progress rather than
maintaining a separate failure state. Retries keep replacement kernels blocked until
termination is confirmed and never revive a failed restart.
A GUI attachment can disappear without stranding a retained job's controller.
This removes a tmux/screen prerequisite but requires helper deployment and an
explicit protocol and lifetime contract.

Every kernel stop retains an acknowledgement barrier before that notebook can
start a replacement, including when its content is reparsed or reloaded. Model runtimes retain
the originating preset scope so profile editing after reconnect cannot overwrite
an identically named preset in another scope. This metadata grants no access.

PTY views may share a shell; agent and runtime controllers use exclusive
controlling leases. Agent Auto mode finishes accepted work after detachment,
while questions or held work remain available for reattachment. Each domain owns
its persistence rules; see [terminals](terminals.md), [agents](agents.md) and
[notebooks](notebooks.md). Discovery never starts computation.

Display-loss monitoring releases desktop attachments even if the UI thread is
blocked. Private draft checkpoints restore unbound source/notebook buffers and
composer text after a crash. They exclude encrypted and binary buffers and do
not preserve a running desktop process.

### SSH clients and remote service peers

Embedded russh is the default client; explicit OpenSSH selection preserves
advanced configuration compatibility. Both reuse an authenticated connection
with host verification and separate multiplexed operation channels. General
remote operations use the same Rust services as local ones.

A connection-owned gateway handles transient work; the independent session
service owns persistent jobs. Losing an acknowledgement leaves an uncertain
outcome, so mutations are not automatically replayed. See [remote setup and
compatibility](remote.md).

### Sandbox preparation and enforcement

Project file and tool operations use a host-prepared policy. Authentication,
display resources and explicit host administration remain outside it. Bubblewrap
and Landlock have different enforcement capabilities; unavailable isolation is
reported during preparation. A denied operation under an active policy stays
failed. Device grants and other exceptions remain explicit configuration.

Sharing policy construction limits drift between local and remote execution.
It does not make the desktop itself sandboxed. The [sandbox guide](sandbox.md)
defines the access model and backend limitations.

### Protected saves and shared preferences

Source saves verify the expected content revision and publish a neighboring
replacement atomically. Save acknowledgements advance only the submitted
baseline. Independent programs still have best-effort conflict detection.

Preferences instead use a stable lock around read/merge/replace. Field-level
changes merge against the latest file so stale windows do not overwrite unrelated
settings. Writes run asynchronously because locking and filesystem sync can
stall. Failed writes remain visible and require explicit retry. See
[configuration](configuration.md).

### Document models and editing history

Each document owns one primary representation. Markdown/Marp previews remain
adjuncts of the same source buffer; native TextEdit retains cursor and undo state.
Paged readers share rendering infrastructure, while raster and text workers have
separate cancellation and memory accounting.

Notebook editing preserves unknown metadata and output bundles. Live output uses
a configurable notebook-wide RAM allowance, bounded transport fragments and
incremental replay. A rejected output preserves earlier output and computation.
RAM-only storage avoids hidden spool files; durability comes from notebook saves.
The allowance does not bound total process RSS. See [notebook limits](notebooks.md#limits).

### Theme composition

Themes supply palette, component and artwork data to shared renderers. Interface,
syntax and terminal choices remain independently composable; views do not branch
on preset names. Shared layout helpers own geometry, while theme components own
control metrics. This permits consistent styling without duplicating widgets.
See the [theme format](../themes/README.md).

### Native features and installed extensions

Built-in features are Rust modules; disabling them suppresses activation and work.
Independently built extensions use validated manifests and versioned executable
messages. This avoids a dynamic Rust ABI and separates domain code from the
editor, at the cost of startup and protocol supervision. Execution scope and
permissions still belong to the host. See [extension contracts](extensions.md).

The optional native Codex and Claude runtimes are managed separately and pinned. Explicit
installation verifies its artifacts; ordinary startup does not download a missing
runtime. SSH deployment copies verified executables into a private immutable
cache. See [packaging](packaging.md).

### Slurm allocations and compute steps

The Slurm panel owns allocation progress attachments for the selected host.
Terminals, notebooks, debugging and model servers create separate compute steps in a selected
running allocation. Ending one consumer does not cancel other steps.
Allocation **Keep after disconnect** defaults to off. Live terminal and runtime
consumers retain their allocation through process cleanup, independently of this
setting and across projects on the same host. Consumer persistence determines
whether its work survives detachment; allocation persistence retains unused
reservations. Completed runtime output does not retain the allocation.

Allocation creation has no sandbox selector. Terminals and notebook kernels choose
Sandboxed or Outside sandbox; debugger and model launches capture the project policy.
Native launch revalidates
the job and applies that policy on the compute node. The project, tools and helper
must be available there; per-node helper staging is not implemented. See [Slurm](slurm.md).

Managed Colibri, vLLM and Ollama workers expose only loopback HTTP. A bounded framed relay over
`srun` keeps the agent on the project host and inference on compute. Endpoint
capabilities stay in the native service; desktop preferences retain profile data
and opaque runtime IDs. Native agents retain a model lease, so closing its log
view cannot stop a live agent's inference. Explicit Stop still ends the server.
Both local agent modes share those leases. Claude uses the Messages API; Codex
uses a bounded native Responses-to-Chat-Completions adapter in the authenticated
gateway. It translates model messages and tool-call data only; tool execution
remains with the agent under its captured project policy. Runtime URLs and keys
are resolved on the host without overwriting manual endpoint preferences.

### Transfer and mount admission

File-manager pane position is independent of local/SSH location. Clipboard,
drag and queued jobs retain captured source authority across navigation. Moves
use atomic renames when possible, otherwise publish copies before removing
unchanged sources. A batch can have partial effects after failure or cancellation.

Shared folders retain project authority separately from transfer browsing.
Project/host changes wait for acknowledged unsharing after dirty-buffer decisions;
busy unmounts preserve the current context. Bookmarks restore recipes only after
matching project preparation. See [shared folders](shared-folders.md).

### Verified filesystem encryption

gocryptfs owns the encryption format; RODE owns verified mounts and view leases.
Normal unmount must succeed before a project is reported locked. Busy or unknown
references remain visible because lazy detachment would not prove decrypted
access had ended.

Coordination stays in private host storage even with a custom mount folder.
Encrypted bookmarks identify the backing store and save nonsecret recipes. A
separate password dialog authorizes one captured host/generation; only a verified
mount can become project authority. This adds lifecycle checks but keeps secrets
out of preferences. See [encrypted projects](encrypted-projects.md).

## Protocol and deployment boundaries

Host framing, persistent-session protocol and helper API revisions are separate
contracts, defined in `rode-host-protocol` and `rode-session`. Release labels do
not establish compatibility. Discovery and the live handshake verify identity,
versions and required capabilities before accepting operations.

Authenticated host RPC streams document JSON without a whole-file byte ceiling.
Control messages, physical frames, subprocess output and decoded rasters retain
their own bounds. Large runtime updates use ordered fragments, so frame sizes do
not impose a notebook-wide output limit. Keep exact codecs and compatibility
rules in their owning modules.

Helper deployment verifies ownership, size and digest before atomic publication.
It never implicitly builds or downloads a helper. Existing service jobs retain
their original policy/environment; updating an executable does not update a
running controller. See [helper setup](ssh-reference.md#host-service-backends).

### Compact process arguments

Keep RODE-owned command lines useful for process inspection. Generated scripts,
profiles, credentials and document contents travel through framed stdin, private
sockets, descriptors or owner-only handoff files. Ordinary user command arguments
retain their meaning. Base64 or environment variables do not replace a payload
transport.

Reuse the launch helpers in `crates/rode-host-core/src/command/arguments.rs` and
`src/host/native/helper.rs`. Preserve binary/interactive stdin, descriptor lifetime,
authentication, cancellation and the complete captured policy. Inspect actual
local and remote process arguments when changing a launcher.

## Documentation maintenance

Keep this guide focused on boundaries and consequential design choices. Explain
detailed units, admission checks, cancellation and cleanup in the owning module's
Rust documentation. Update the rationale when the design changes.

User guides describe current controls and defaults. The [validation reference](validation.md)
contains specialist commands and fixture requirements. Add regression tests to
the owning domain without copying their assertion-by-assertion history into a guide.
