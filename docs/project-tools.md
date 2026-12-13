# Project tools

Open **Project tools** in the left rail for the current project's Chat, Terminal,
Git, Problems, Tasks, Settings, Debugger, Slurm, Model servers and Shared folders
views. The available tabs depend on enabled extensions. Tools run on the project
host.

Manage local or Slurm-backed inference in [Model servers](model-servers.md).
Resource reservations remain in [Slurm](slurm.md).

## Git source control

Open **Git**, or press **Ctrl+Shift+G**. Git uses the installed Git and configuration
on the project host, including over SSH. **Git sandbox: off / on** selects ordinary
host permissions or the project policy. These user-operated actions default to
outside the sandbox; agent Git commands keep the agent's policy.

If the repository is in a project subfolder, use **Repository → Choose folder…**.
Open that folder in the browser, then click **Use this folder**. The choice is
saved for this project and host. **Use project folder** restores the default.
The editor and other project tools keep their current project folder.

### Changes and commits

Save edited buffers before staging. **Diff** shows working-tree changes; **Staged
diff** shows the index. Stage/unstage files or ordinary tracked text hunks, enter
a commit message and commit. Use whole-file staging for new, deleted, renamed or
binary files. In narrow panes, secondary actions move into **More**.

For conflicts, edit/save the file, choose **Mark resolved**, then continue the
merge/rebase. **Discard** affects tracked working-tree changes and asks for
confirmation. Git's normal writer locks and protections remain in force.

Commit drafts survive refreshes and failed commits. A submitted commit temporarily
locks its message/amend choice; success clears them. There is no automatic fetch.

### History, branches and worktrees

**History** shows recent commits; filter the loaded list or open **Details** for
message/files/patch. **More** provides hash copying, cherry-pick and confirmed revert.
The panel also supports branches, merge/rebase, remotes, tags, submodules, stashes,
repository initialization/cloning and linked worktrees.

Refresh if another Git client changes the stash list. Stash removal can refuse a
stale selection; a successful apply with refused removal leaves the stash intact.
Use **Git terminal** for unsupported operations, including stash removal in
reftable/namespaced repositories.

For a sandboxed linked worktree, **Open + share main .git** explicitly grants the
shared metadata directory. Ordinary **Open project** keeps its existing policy.
Nonstandard metadata locations need manual grants. This does not grant unrelated
files from the main project.

### Authentication and identity

Network operations use existing host credentials. For an HTTPS prompt, enter the
username/password or token in **Git HTTPS authentication**, then **Retry operation**.
Those entries live only for that operation, bypass credential stores on the retry
and are not saved. Cancel discards them. Use **Git terminal** for interactive SSH
passphrases or other unsupported login flows.

**Git → Settings** edits future commit name/email for **This repository** or
**Global on this host**. **Use inherited identity** removes the selected scope's
entries. Attribution settings do not change authentication or existing commits.
A missing-identity error offers this form directly.

When Git uses the project sandbox, network access, identity paths and writable
configuration files need appropriate grants. An operation never retries outside
its captured policy. Changing Git mode waits for pending operations/prompts.

## Formatting, issues, and Python environments

Use **Settings → Environment** or **Environment: Runtimes and project variables**
for runtime overrides and literal `NAME=value` project variables. **Apply environment**
saves per-host/project settings. Blank executable entries use PATH/project defaults;
**Refresh runtime versions** probes applied settings without installing tools.

These overrides apply to new terminals and tasks. Existing/reattached shells keep
their environment; task exports do not alter the parent shell. Runtime overrides
and variables do not configure agent processes, formatter workers or debugger
adapters. Python interpreter selection has its own integrations.

### Python and Ruff

Expand **Python interpreter and virtual environments**, or use **Python: Select
environment**. Auto checks `.venv`, `venv`, `env` and `.env` directly in the project,
then system Python. Choose an existing environment, enter a host path or explicitly
create one with `python -m venv`. Existing destinations are never overwritten;
turn off **Include pip** if the host lacks `ensurepip`.

New terminals activate the chosen environment. For an idle existing shell, use
**Activate in current shell**; reattachment never injects activation into running
work. Tasks includes language run/build/test actions and Python REPL/pytest tools.
Save files first and use an idle terminal.

Ruff defaults to `uvx ruff` on the project host. Install uv there; its first run may
download Ruff, so warm the cache before disabling networking. RODE also checks
`~/.local/bin/uvx` for noninteractive SSH sessions. The default tool registry uses
`~/.cache/uv/tools` (or `$UV_CACHE_DIR/tools`) and respects explicit `UV_TOOL_DIR`.

In Code tools settings, `auto` prefers Ruff beside the interpreter, its Python
module, then PATH. An explicit Ruff executable path is also supported. **Ruff:
apply safe fixes** never enables unsafe fixes. See [language tools](languages.md)
for formatter selection, live-check limits and diagnostics. Bundled web/config
formatters work without Node/npm when Prettier is unavailable.

### Project configuration

**Settings → Code tools → Save changes** saves that category's preferences.
Problems shows available diagnostics; a general LSP/type-analysis client is not
implemented. Missing formatting tools do not prevent saving source.

The optional [mise extension](mise.md) adds toolchain/environment and task discovery
after explicit enablement and project trust. It is disabled by default.

## Host monitor

[System monitor](monitor.md) is an application-wide host view in the left rail,
independent of project readiness. Start collection explicitly; hiding the panel
does not stop it. Its preferences live under App settings.

## Other project tools

- [Agent chat](agents.md) and [persistent terminals](terminals.md)
- [Slurm allocations](slurm.md), shared by terminals, notebooks and debugging
- [Shared folders](shared-folders.md), with automatic guarded unsharing
- [Debugger](debugger.md), [notebooks](notebooks.md), [LaTeX](latex.md) and [Marp](marp.md)
