# Extensions

Open **Extensions** in the left rail, press **Ctrl+Shift+X**, or use
**Extensions: Manage installed extensions** in the palette. The manager works
without an open project.

## Enable and configure

Filter by name/ID and use the checkbox to enable a feature. After filtering,
**Tab** focuses a checkbox and **Space** toggles it. **Settings** edits an
extension's JSON configuration. Changes save immediately; a running second
window retains its own choices until changed or restarted.

Disabled extensions hide their dedicated buttons, tabs, commands and settings.
Re-enabling restores their saved preferences. Open documents and unsaved edits
remain available, while extension-owned work is stopped or cancelled according
to its lifecycle. Core file/save controls, terminals, project settings and the
manager remain available.

## Included features

Most optional native features are enabled by default: Git, agent chat, document
previews, notebooks, language tools, Python environments, debugger, monitor and
project bookmarks. [Mise](mise.md) is bundled but disabled by default and also
requires project opt-in. Stocks and Quarto use included provider executables;
Quarto is disabled by default.
Teamtype is also disabled by default; its provider is included, while the
collaboration engine is installed separately on each project host.

| Feature | Guide |
| --- | --- |
| Local/SSH copy, move and file operations | [File manager](file-manager.md) |
| Live folders between hosts | [Shared folders](shared-folders.md) |
| CPU/GPU statistics | [System monitor](monitor.md) |
| Coding agents | [Chat](agents.md) and [setup](agent-setup.md) |
| Cross-editor text collaboration | [Teamtype](collaboration.md) |
| Python, formatters and project tools | [Project tools](project-tools.md) |
| Images, PDF, HTML, PowerPoint, Word and spreadsheets | [Images](images.md), [PDF](pdf.md), [HTML](html.md), [PowerPoint](powerpoint.md), [Word](word.md), [Spreadsheets](spreadsheets.md) |

File transfers also supplies Shared folders. Disabling it must unshare active
folders before completing; busy mounts keep the current workspace open.

## Install an extension

Obtain the extension's executable and JSON manifest from its author. Use
**Install manifest** with the manifest's desktop path, then explicitly enable it.
Installation copies the manifest, not the executable, and does not upload tools
to an SSH host. Inspect its execution scope and arguments before enabling.

- **Desktop panels** run on this computer with ordinary desktop file/network
  permissions, even during SSH work. They do not inherit project sandbox authority.
- **Project tools** run on the active local/SSH project host within its access
  policy. Install their dependencies there and grant necessary sandbox paths.

The manager stores manifests under `$XDG_CONFIG_HOME/rode/extensions/`
(default `~/.config/rode/extensions/`). You can manage that directory manually and
choose **Reload manifests**. Removing a manifest and reloading uninstalls it.
Installed extensions start disabled. An installed manifest with an included
provider's ID replaces that executable contribution while retaining its saved
preferences. Native editor features cannot be replaced this way. Settings and
saved data are separate from executable installation.

For format/check adapters, the first enabled match in manifest filename order
wins; disable competing adapters to choose another. Arguments are literal, not
shell templates. Developing one? See the [extension API](extension-api.md) for
manifests, requests, native panels and supported protocol versions.

## Project bookmarks

The Project bookmarks extension adds **Saved projects** to Connections. Click the
small bookmark icon beside that heading to save/remove the current project.
Click an entry to reopen it; right-click to rename or remove it.

Bookmarks retain location, sandbox settings and SSH connection configuration.
Reopening uses normal authentication and unsaved-buffer guards, reuses a matching
connection, and respects current saved project policy. Loading the list starts
no connection or computation.

New SSH bookmarks include [shared-folder recipes](shared-folders.md#remember-sharing-in-a-bookmark)
by default. Use **Include shared-folder settings** to change this or **Update
saved shared folders** after editing recipes. Mounting waits until the saved
project/connection is ready.

Unlocked [encrypted projects](encrypted-projects.md) can be bookmarked too. They
save backing-folder and mount/tool settings without passwords. Reopening connects
to the original host if needed and asks for a password in the separate unlock
dialog. A temporary plaintext mount path is not the bookmark's identity.

Bookmarks live in desktop extension preferences, with up to 128 entries within
the settings budget. Disabling the extension hides controls without deleting them.

## Stocks

Open **Stocks** in the activity bar or **Stocks: Open panel** in the palette.
It works without a project and can detach through its activity-icon context menu.

1. Search by company/ticker and select a result, or use **Open ticker** for an
   exact exchange symbol such as `SIE.DE` or `7203.T`.
2. **Add to watchlist** saves a symbol; select it later or **Remove from watchlist**.
3. Choose a time range, **Line** / **Candles**, and optional **Volume**.
4. Wheel to zoom, drag to pan, double-click to reset. Keyboard **+ / −**,
   **Left/Right** and **Home** provide zoom, pan and reset with the chart focused.

Data comes from Yahoo Finance's public endpoints on the desktop, without an API
key. Availability, delays and outages depend on that unofficial service. The
panel shows source, currency, exchange and observation time (UTC). Range change
compares first/last close, not dividend-adjusted return.

**Refresh** requests newer data; there is no automatic quote polling. Zoom/pan
uses cached data. Watchlist and display preferences are saved; market responses
remain in memory. Up to 32 symbols can be saved.

The independent `rode-stocks` executable ships with normal source/package
installations. Compatible updates can replace it without rebuilding the editor;
disable/re-enable Stocks afterward. An explicitly installed provider can select
another executable through its manifest. Stocks never runs on the SSH project
host or edits project files.

## Quarto

The included `rode-quarto` provider adds `.qmd` notebook cells and Quarto
render/preview commands. Its source lives in `crates/rode-quarto` in the RODE
repository and ships with normal source/package installations. Enable **Quarto**
in **Extensions**. For SSH work, install the provider and Quarto on the project
host too. Rendering and previews require the Quarto CLI; editing `.qmd` cells
works without it. Enabling a format provider allows it to decode matching
files when opened; opening a document does not start a kernel or renderer.

Code cells use the existing notebook controls, including interpreter, sandbox and
Slurm selection. YAML is editable as a raw cell. Saving preserves source and
Quarto options; outputs stay in RAM because `.qmd` is a source format. Native Run
uses Jupyter; full Quarto rendering handles its publishing engines and options.

Save first, then use **Quarto: Render document**, an explicit output-format action,
or **Live preview document** in the palette. Builds and previews have their own
project terminal. Open the preview URL printed there; for SSH, forward its port
through **Active Tunnels**. See [the provider README](https://github.com/pbenner/rode/tree/main/crates/rode-quarto) for installation, settings,
engine requirements and current limitations.
