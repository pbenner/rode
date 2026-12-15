# Project sandboxing

Sandboxing is optional. It limits project file/tool access on the local or SSH
host; the desktop interface and authentication remain outside it. Use the actual
mode shown in the status bar rather than assuming a requested sandbox is active.

## Choosing the execution mode

Enable **Sandbox project when available** in the project picker, SSH form or
**Project settings**, then choose **bwrap** or **Landlock**. Applying probes the
complete policy on that host. RODE never changes backends automatically.

| Status | Meaning |
| --- | --- |
| Sandbox · bwrap / Landlock | The selected policy is active |
| Read only · bwrap / Landlock | Active, with the project's base grant read-only |
| Normal · unavailable | The requested policy could not start; ordinary host permissions apply |
| Normal | Sandboxing was not requested |

Hover/open the access-mode control for the reason and full policy. Once a plan is
active, a denied operation stays failed; it never retries unsandboxed. Preparation
installs no tools and escalates no privileges.

Policies are remembered per host/project. An explicit CLI target restores its saved
policy; `--sandbox` forces the saved backend on. Implicit CWD startup uses Normal
mode without replacing saved policies, including when started from home.

Bubblewrap uses system `bwrap` when available, otherwise the bundled native helper.
A broken system executable is not retried with another copy. Bundling does not
bypass kernel/user-namespace restrictions. Keep editor and native helpers current.

## Configure access

In **Sandbox access rules**, choose **Hidden**, **Read only** or **Read + write**
for built-in paths. **+ Add folder or file** adds a host-specific path; **Project
is read only** controls the base project grant. **Apply sandbox settings** probes
and applies the draft while preserving buffers.

Paths are absolute or `~/` on the project host. Use a specific project directory;
`/`, the whole home directory and ancestors exposing home are refused. Missing
extra filesystem paths are errors. Up to 32 filesystem/device extras are supported.
Symlinks cannot make a working sandbox's hidden data accessible.

Bubblewrap applies more specific grants after parents: a writable project can
contain read-only `data/`, or a read-only project can contain writable `results/`.
Landlock supports adding access, but cannot subtract a hidden/read-only child from
an allowed/writable parent; use bubblewrap for that policy.

Policy changes affect new execution. Existing persistent sessions detach and keep
their original policy; restore it to reattach or explicitly end them. Agents follow
their [persistence rules](agents.md#background-agents), not a silent policy migration.

## Default bubblewrap policy

| Resource | Default access |
| --- | --- |
| Project | Read + write, unless made read-only |
| System tools/configuration | Read-only system paths including `/usr`, `/etc`, `/opt`, `/sys` hardware metadata, resolver data and optional `/run/munge` |
| Standard shell/tool configuration | Read-only `~/.local`, `~/.rustup`, Bash/profile files and Git configuration |
| Shared writable tool state | `~/.cargo`, `~/.cache/uv`, `~/.codex` when present |
| Process/devices | Private `/proc` and minimal `/dev`; extra devices require explicit grants |
| Temporary storage | Private `/tmp` plus project scratch described below |
| Network | Shared by default; disable **Allow network access** for isolation |

The exact default path list is maintained in
[sandbox_policy.json](../crates/rode-host-core/src/sandbox_policy.json). Override
paths in settings rather than editing that file. Other home contents, desktop
display sockets and the entire `/run` are not shared by default.

Agents, file helpers, code tools, Run/Build and tasks use the project policy.
User-operated Git has its own sandbox switch and defaults outside it. **New
terminal** offers Sandboxed/Outside sandbox without changing existing shells.
Monitoring reads host counters outside the project policy. Encrypted mounts are
managed on the host before preparing the decrypted project.

Custom login files, toolchains and caches may need additional grants. For example,
add a site tool installation read-only and its required cache read-write. Git
worktrees may need **Open + share main .git** for their shared metadata. Network
credentials/agents require explicit access too.

## Private temporary storage

RODE uses `~/.cache/rode/tmp` on the execution host, with private owner-only
permissions. Active sandboxes use project-specific subdirectories; both backends
grant scratch read-write even for read-only projects. Tools should use the managed
`TMPDIR`, `TMP` or `TEMP` variables.

[Encrypted mounts](encrypted-projects.md#requirements-and-storage) use a stable
host-specific child of this root. The current decrypted project and its scratch
are granted separately; other vaults and coordination files are not shared.

Normal-mode tools also get private temporary defaults. RODE starts owned processes
with `umask 077` and prevents project environment variables redirecting the managed
temporary paths. Existing files retain their permissions. Unsafe directory chains
are rejected without falling back to shared `/tmp`.

Bubblewrap also provides a private `/tmp`; Landlock does not broadly grant host
`/tmp`, so hard-coded paths can fail. Scratch may outlive sessions or crashes.
Remove it only after its work stops. These defaults do not prevent an unrestricted
program choosing another path or changing its own permissions.

RODE automatically reclaims its abandoned GUI snapshots, helper copies, SSH
connection directories, Marp/browser scratch, undo scratch and incomplete runtime
uploads. Live owners hold leases; renderer descendants retain their own leases.
Cleanup also recognizes older layouts directly in `~/.cache/rode`, but preserves
entries whose ownership or lifetime cannot be verified. It never follows scratch
symlinks or descends into nested mounts.

Deployed `codex/` and `claude/` cache entries unused for 30 days are pruned on
startup and after new deployments. The two most recently used entries per
architecture and all entries held by host jobs remain available. Shared/unknown
filesystems and unrecognized payloads are preserved. Installed runtimes under
`~/.local/share/rode` are separate from these disposable caches.

Session diagnostics use `service.log` plus one rotated backup, each at most
1 MiB. Small coordination locks intentionally remain. Encrypted mount directories,
recovery drafts and arbitrary tool-created scratch are excluded from cache cleanup.

## Landlock without user namespaces

Landlock requires an enabled Linux Landlock ABI 4+ on x86_64/aarch64. The mode tooltip
reports the detected ABI. It needs no root access, bubblewrap or user namespaces.

| ABI | Relevant difference |
| --- | --- |
| 4 | Filesystem rules and network-off filtering; no device-ioctl mediation or signal/abstract-socket scoping |
| 5 | Adds device-ioctl mediation |
| 6+ | Also scopes signals and abstract Unix sockets |

Landlock does not create mount/PID/user/network namespaces. Hidden paths deny
content access rather than concealing existence, and read-only grants do not
protect every metadata operation. Processes remain visible in host listings.
With networking enabled, reachable host services remain outside the filesystem
boundary. With it disabled, socket/IPC restrictions can affect tools that need them.

Grant paths are captured during preparation. Replacing them with symlinks causes
a later launch to fail; reapply settings for a legitimately changed layout.
Writable grants cannot cover the sandbox launcher's own dependencies. Unsupported
policies fail preparation rather than being presented as partially active.

## Extra paths and scope

Agent approval cannot widen the enclosing policy. Most agents need their own
runtime/configuration grants; model servers also need network access, including
over loopback.
Codex's [Model connection only](agent-reference.md#model-connection-with-offline-tools)
is an explicit exception for its trusted controller, with native commands still
using the original offline plan. File-only access is a separate stricter mode.

### Device access

Use **+ Add device** for a literal path under `/dev`. This grants device read/write
and driver commands; ordinary filesystem grants do not enable device binds in
bubblewrap. No vendor runtime or container toolkit is installed automatically.

| Example | Typical use |
| --- | --- |
| `/dev/dri/renderD128` or narrow `/dev/dri` grant | DRM graphics/compute devices |
| `/dev/kfd` plus required DRM nodes | AMD ROCm |
| `/dev/nvidiactl`, selected `/dev/nvidiaN` nodes | NVIDIA NVML / `nvidia-smi` |
| `/dev/nvidia-uvm` and other required NVIDIA nodes | CUDA |
| `/dev/ttyUSB0` | A particular serial device |

A device-directory grant exposes all its contents. Prefer specific nodes/narrow
directories; whole `/dev`, wildcards, traversal and descriptor aliases are refused.
Driver libraries and metadata must also be readable. `/sys` is shared read-only
by default for hardware discovery, including CUDA initialization. You can set it
to **Hidden** in the built-in paths. Granting only `/sys/devices` or `/sys/dev`
can be insufficient for NVIDIA CUDA. Device access still requires explicit
grants; a working `nvidia-smi` does not prove PyTorch can initialize CUDA.

If CUDA works in an **Outside sandbox** terminal but fails in a sandboxed
notebook, compare the kernel's mode and driver metadata grants. Restore `/sys`
to **Read only** if hidden, add any other required driver paths, apply the sandbox
settings and restart the kernel before testing `torch.cuda.is_available()` again.

Paths are checked on each actual execution host, including Slurm compute nodes.
Absent device paths are skipped; other access errors remain errors. Scheduler GPU
visibility, host permissions and driver setup still apply. Device grants neither
allocate hardware nor prove a workload can initialize it, and changing settings
does not change already running processes.

### Reusable presets

**Save current rules** records a named draft. In another project/SSH form, choose
it and **Load into form**, review paths, then apply/open/connect. Loading replaces
the draft rather than merging it. Save the SSH profile too if it should retain
those choices.

Presets are desktop templates, not live links: editing/deleting one does not alter
running projects. No preset loads automatically. Up to 64 names are supported;
literal paths are interpreted on the destination host.

## Limits and checks

These are development policies with explicitly shared resources. Writable caches,
credentials, inherited environments and network access retain their usual risks.
Neither backend provides CPU/memory quotas or a guarantee for arbitrary hostile
code. See the [security boundaries](security.md#boundaries-and-limits).

Use the [validation reference](validation.md#sandbox-ssh-and-mount-coverage) for
required enforcement, SSH and mount tests.
