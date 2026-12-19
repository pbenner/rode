# RODE

A lightweight native Rust code editor for local and SSH projects, with persistent work sessions and configurable project-wide sandboxing. Tools start on demand, background work is bounded, and there is no automatic project-wide indexing.

- **[Work that survives editor exit](https://pbenner.github.io/rode/terminals/).** Enable persistence separately for terminals, coding agents, notebook kernels and debuggers, locally or over SSH. Reattach after editor exit or SSH loss with running work, kernel variables and debugger pause state retained. Terminals also support multiple attached windows without tmux/screen.
- **[Remote projects through your SSH setup](https://pbenner.github.io/rode/remote/).** The default Rust SSH client needs no local `ssh` executable and supports aliases, keys, jump hosts and optional Linux Kerberos authentication through the system GSSAPI library. OpenSSH remains an explicit compatibility option. Reuse a compatible preinstalled remote helper, or deploy a matching native binary automatically. Shared native Rust services handle local and remote files and tools without a general Python prerequisite. File access and project shells reuse the authenticated connection; Git, tools and debuggers run where the files live.
- **[Compute-node return tunnels](https://pbenner.github.io/rode/tunnels/).** Start a native SSH reverse tunnel on this computer, even without a project, or on a connected SSH host. Its session service keeps the relay connection alive and reconnects after network loss; use the connection details or a saved return profile to reach the host's existing sshd through that relay.
- **[Project sandbox with explicit user controls](https://pbenner.github.io/rode/sandbox/).** Choose bubblewrap or rootless Landlock locally or over SSH. Editor I/O, agents and code tools use the project policy. User-operated Git defaults outside it; Git and interactive terminals have separate, visible sandbox controls. The backends have different isolation limits; unavailable enforcement is clearly labelled normal mode.
- **[Coding agents on the project host](https://pbenner.github.io/rode/agents/).** Use Codex, Claude Code, model servers through Colibri, vLLM or Ollama, or ACP agents. Read Markdown replies with native LaTeX maths, browse saved conversations and control model, reasoning and tool permissions. Approvals cannot widen the active project sandbox.
- **[Slurm CPU/GPU allocations](https://pbenner.github.io/rode/slurm/).** Request resources for interactive shells, notebook kernels and debuggers. Run on compute nodes through the existing SSH connection, with persistent reservations for longer work.
- **Scientific and technical workspace.** Run [Jupyter notebooks](https://pbenner.github.io/rode/notebooks/), edit and publish [Quarto documents](https://pbenner.github.io/rode/extensions/#quarto), preview [Markdown](https://pbenner.github.io/rode/markdown/), build [LaTeX](https://pbenner.github.io/rode/latex/), and prepare [Marp slides](https://pbenner.github.io/rode/marp/). Preview [HTML](https://pbenner.github.io/rode/html/) with CSS and interactive content, read [PDFs](https://pbenner.github.io/rode/pdf/), [PowerPoint](https://pbenner.github.io/rode/powerpoint/), [Word](https://pbenner.github.io/rode/word/) documents and [spreadsheets](https://pbenner.github.io/rode/spreadsheets/), view [images](https://pbenner.github.io/rode/images/), and inspect [binaries with hex editing and analysis](https://pbenner.github.io/rode/binary/) in the editor.
- **[Encrypted local and remote projects](https://pbenner.github.io/rode/encrypted-projects/).** Open gocryptfs storage as a normal project; locking requires active project jobs to stop.

Also included:

- [Standard, Emacs and Vim editing / pane shortcuts](https://pbenner.github.io/rode/shortcuts/), plus [independent interface and syntax themes](https://pbenner.github.io/rode/themes/), including Atelier's light/dark pair, Sumi-e and Samurai artwork, SynthWave ’84 and its neon-framed Neon Dreams variant, Monokai Classic, Monokai Pro (CE), One Monokai, Monokai Vibrant, and Monokai Dimmed. Optional local background images and four bundled public-domain/CC0 picture presets combine with separate image and pane opacity controls.
- [Multi-language highlighting and tools](https://pbenner.github.io/rode/languages/), [Git branches/worktrees, project environments and tasks](https://pbenner.github.io/rode/project-tools/), [Python/native debugging](https://pbenner.github.io/rode/debugger/), and [extensions](https://pbenner.github.io/rode/extensions/).
- On-demand [CPU/GPU host monitoring](https://pbenner.github.io/rode/project-tools/#host-monitor).

[![RODE feature tour: project navigation, SSH, Markdown and notebook maths, agent setup and undo, themes and optional background pictures](assets/rode-tour.gif)](assets/rode-tour.mp4)

90-second tour · [MP4 video](assets/rode-tour.mp4) · [Still image](assets/rode-tour.png). Shows the welcome screen, activity-bar navigation, **Project tools**, saved projects in **Connections**, native Markdown/notebook equations, encrypted-folder browsing, **Install Codex**, **Undo last edits** and guarded **Close project**. The theme gallery includes **Atelier Light/Dark**, **Sumi-e Light**, **Samurai**, **SynthWave ’84**, **Monokai Classic** and **Monokai Pro (CE)**, followed by all four optional background pictures and their opacity controls.

Native captures use synthetic profiles, a real notebook kernel and loopback SSH in normal mode; sandbox controls are shown without enforcement. Agent setup is shown without installing or signing in. A labelled offline agent fixture makes a real file edit and undoes it without model inference. Encrypted-project scenes show storage selection and setup without creating or unlocking a vault. The Slurm scene requests no allocation.

```sh
cargo xtask install
rode /path/to/project
# Or open a file directly:
rode /path/to/project/main.py
# Or connect to a remote computer:
rode --ssh user@host --remote-path '~/project'
```

Open **Project tools** in the left activity bar for Chat, Terminal, Git, Problems, Tasks, Shared folders and Settings. Close it to restore the full editor canvas; **Detach** and **Detach tab** move tools to separate windows while retaining their sessions. Explorer and Connections sit above it; file transfers and monitoring follow below. Click the RODE logo to show Welcome without closing your project.

Chat offers **Install** and **Sign in** actions for Codex and Claude Code. Login runs
in a separate terminal on the project host under its current sandbox; follow the
provider's browser prompts before sending a message. For self-hosted inference,
choose **Codex · model server** or **Claude Code · model server**; the server selector
and **Manage model servers…** action are visible directly in Chat. See [agent setup](https://pbenner.github.io/rode/agent-setup/).

Use **Project: Settings and sandbox access** in the command palette for categorised [project settings](https://pbenner.github.io/rode/configuration/#project-settings): code tools, environments, sandbox access, LaTeX and presentations. Each category saves its own changes.

Use **File → New editor window** for another native editor window with its own tabs.
Right-click a file tab to move it to a new or existing editor window. Closing an
editor window returns its tabs and unsaved edits to the main window. These windows
share one application process and project; chat, terminals and project tools keep
their existing location.

Bookmark the current local or SSH project with the small **bookmark icon** at the
right of **Saved projects** in the **Connections** sidebar. Click a saved project
to reopen it; right-click an entry to rename or remove it.
This bundled **Project bookmarks** extension can be disabled in **View → Extensions**.

For a coordinated light/dark interface, choose **Atelier Light** or **Atelier Dark**
from **View → Color theme**. Both include matching code and terminal palettes;
see [themes](https://pbenner.github.io/rode/themes/).

Manage saved SSH connections in the **Connections** sidebar. Right-click a profile
row to rename, edit or remove it; drag rows to save your preferred order.

Launching `rode` without a path opens the current working directory in **Normal** mode and shows Welcome with Explorer hidden. Saved sandbox settings are retained; use `--sandbox` to request isolation explicitly. A file argument normally uses its containing folder as the workspace. If global sandbox defaults reject that inferred folder, RODE opens just the file in **File mode**. Explicit `--sandbox` requests and saved folder policies still apply. See [startup behavior](https://pbenner.github.io/rode/getting-started/#run).

Linux is the validated platform. Source installation requires Rust 1.93+ and the
[build prerequisites](https://pbenner.github.io/rode/getting-started/). The installer builds the editor
and a static host/session helper, which RODE discovers automatically for SSH,
including on remote hosts with older glibc.

Remote projects require a Linux SSH server and a POSIX shell on the host. The
desktop uses embedded `russh` by default. Ordinary editing, terminals and sandbox
enforcement need no Python or tmux/screen. See [remote prerequisites](https://pbenner.github.io/rode/ssh-reference/#host-service-backends)
and [helper setup](https://pbenner.github.io/rode/terminals/#remote-helper-and-packaging).

Python/Jupyter features have their own dependencies; Python checks use `uvx ruff`
by default. PDF rendering and text extraction are bundled through pure-Rust
Hayro. Native [Word](https://pbenner.github.io/rode/word/) and [PowerPoint](https://pbenner.github.io/rode/powerpoint/) previews
also work without Office, LibreOffice or npm. PowerPoint previews use embedded
fonts first, then installed desktop fonts and the bundled fallback.

Debian/Ubuntu packages are built for release version tags or manually through **Actions → Package Debian → Run workflow**. Build locally with `scripts/build-deb.sh`. Set up Codex separately with **Install Codex** in Agent chat. See [packaging and installation](https://pbenner.github.io/rode/packaging/).

[Documentation](https://pbenner.github.io/rode/) · [Setup](https://pbenner.github.io/rode/getting-started/) · [Agent setup](https://pbenner.github.io/rode/agent-setup/) · [Development and hooks](https://pbenner.github.io/rode/development/) · [Source architecture](https://pbenner.github.io/rode/architecture/)

Development validation: `python3 scripts/validate.py` builds and runs lint, Rust
and CI integration/UI suites on private headless displays. Use `--preflight` to
check prerequisites; dependencies are never installed automatically. See the
[validation reference](https://pbenner.github.io/rode/validation/) for coverage reports and repeat/stress runs.

MIT licensed; bundled dependencies retain their [own licenses](https://pbenner.github.io/rode/licensing/). In-memory text/hex editing without a fixed file-size ceiling, and [image previews](https://pbenner.github.io/rode/images/) with bounded decoded pixels; no LSP.
