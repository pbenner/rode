# RODE

A native Rust code editor for local files and remote computers over SSH.

RODE combines a native editor with persistent terminals, configurable light and dark themes, and project tools that run on the computer hosting your files.

![RODE editor with Atelier Dark](../assets/rode-tour.png)

Launch without a path to prepare the current working directory in Normal mode and show Welcome. Use **Explorer** for project files, **Connections** for saved locations, and **Project tools** for Chat and other project views. Application tools and detached windows retain their work when the view changes. See [workspace layout](editing.md#workspace-layout).

- Edit locally or through OpenSSH aliases, direct hosts, and jump hosts.
- Open project folders, navigate tabs, [preview Markdown](markdown.md), search within files, and use [persistent terminals](terminals.md), with multiple shells and shared reattachment.
- Edit and run [Jupyter notebooks](notebooks.md) with native cells and project-host kernels.
- Preview and export [Marp presentations](marp.md) from Markdown without an embedded browser.
- View [images](images.md) in read-only tabs, with zoom, fit, and transparency.
- Read [PDFs](pdf.md), [PowerPoint presentations](powerpoint.md) and [Word documents](word.md) with native rendering, continuous pages and fullscreen controls.
- [Debug Python and native code](debugger.md) locally or over SSH, with breakpoints, stepping and variable inspection.
- Work with Git branches/worktrees, Python environments, and Ruff formatting and diagnostics.
- Inspect CPU, memory, processes, and available GPU telemetry on demand.
- Copy files between local and SSH hosts with the [file-transfer browsers](file-manager.md), drag and drop, and a background queue.
- [Share folders live](shared-folders.md) between this computer and an SSH project, and retain their settings in project bookmarks.
- Bookmark local or remote projects in the Connections sidebar’s [Saved projects](extensions.md#project-bookmarks) list.
- Optionally isolate project access with configurable [bubblewrap or Landlock policies](sandbox.md).
- Use [agent chat](agents.md) with Codex, Claude Code, model servers through Ollama, and compatible ACP agents inside the project sandbox.

[Get started](getting-started.md) · [Connect over SSH](remote.md) · [Keyboard shortcuts](editing.md)

Linux is the validated desktop platform. Remote file access uses the native helper over the embedded Rust SSH client by default; OpenSSH is an optional compatibility backend. Text/hex and image/PDF source files have no fixed byte-size ceiling and are loaded into available memory; raster decoding remains bounded by pixel allocations. Unsaved drafts have [crash recovery](configuration.md#crash-recovery); general language servers are outside the current feature set.

For interactive GPU work, use [Slurm in Project tools](slurm.md) to request resources and follow pending/active status. Select a running allocation in a terminal, notebook, debugger or model server; each workload has its own persistence setting.

Use [Extensions](extensions.md) to manage bundled features and install project-host tool adapters. [Hex and binary analysis](binary.md) provides byte editing, object metadata and native x86 disassembly.
