# Quarto for RODE

RODE’s included provider for editing `.qmd` documents as native notebook cells
and publishing them with [Quarto](https://quarto.org/).

## Install

RODE's source installer and Debian package include the `rode-quarto` provider.
Open **Extensions** and enable **Quarto**; it is disabled by default. No separate
source checkout or manifest installation is needed.

From the RODE repository root, update only the provider with:

```sh
cargo install --locked --path crates/rode-quarto --force
```

For SSH projects, install `rode-quarto` and Quarto on the **project host** too.
The included provider is resolved beside the running editor/helper, then on PATH.
An explicit installed manifest can select another provider location.
Registration alone does not upload executables.

If you previously installed a standalone Quarto manifest, remove it in Extensions
to use the included provider. Existing preferences keep the same extension ID.

Quarto is optional for opening/editing cells. Install the
[Quarto CLI](https://quarto.org/docs/get-started/) on the project host for publishing
and live previews. Native execution needs an appropriate Jupyter kernel, such as
`ipykernel` in the selected Python environment. PDF rendering also needs the
engine configured in the document (for example, TeX or Typst).

## Edit and execute

Open a `.qmd` file, such as [`examples/notebook.qmd`](examples/notebook.qmd). Its YAML front matter appears as an editable raw cell,
prose as Markdown cells, and executable fenced chunks as code cells. Use
**Run cell**, **Run all**, or **Shift+Enter**, and the existing **Kernel settings**
for interpreter, sandbox mode, persistence and Slurm allocation selection.

Unchanged source blocks round-trip byte for byte, including YAML, comments,
chunk options and CRLF line endings. Edited chunks retain their fence attributes;
fences widen if necessary to contain literal backticks. Saves use RODE's ordinary
revision/conflict checks. Disabling or removing the codec blocks saves of open
`.qmd` notebooks instead of replacing their source with JSON. Re-enable it to save,
or use **Save As** with an `.ipynb` destination.

Code results stay in RAM: `.qmd` files contain source, not notebook outputs. Use
`.ipynb` when you need saved interactive outputs, or render the document to retain
published results. This extension never writes a sidecar notebook.

Interactive execution uses one Jupyter kernel per document. Python, R and Julia
chunks matching that kernel are executable; chunks for other languages remain
editable raw cells so they cannot accidentally run in the wrong interpreter.
Quarto's own engine handles those chunks during rendering. Native interactive
Run executes the chosen source directly; Quarto options such as `eval`, `echo`,
and execution caching are interpreted by **Quarto rendering**, not native Run.
The cell preview uses RODE's Markdown renderer; use live preview for Quarto-specific
layouts, citations and cross-references. The internal nbformat JSON editor is hidden for text notebooks;
edit the YAML and Markdown in their cells.

## Publish and preview

Save the document, then open the command palette:

- **Quarto: Render document** follows its configured format.
- **Render document as HTML / PDF / Word / Reveal.js slides** selects an output.
- **Render project** builds the project under its `_quarto.yml` settings.
- **Live preview document / project** starts Quarto's file-watching server.
- **Check installation** reports the project host's Quarto version.

Rendering and previews use a separate, nonpersistent project-policy terminal.
Logs remain visible, long computations are not limited by the short extension
request deadline, and **Ctrl+C** or closing the terminal stops the preview.
Save all relevant source files before rendering a project. Document actions verify
the saved file's revision and reject unsaved or externally changed source. Notebook
outputs are not copied into publishing requests. These actions never save source
automatically.

The preview binds to loopback and prints its URL in the terminal. Open that URL in
your browser; saving the file updates the preview. Quarto may choose another port
if the requested one is occupied, so use the URL actually printed. For SSH,
forward that remote port through RODE's existing **Active Tunnels**, then open the
local URL. This first version uses the external browser, not an embedded webview.

In the extension's JSON settings, optional overrides are:

```json
{
  "quarto": "/absolute/path/to/quarto",
  "preview_port": 4200
}
```

`quarto` defaults to the PATH name `quarto`; `preview_port` accepts 1024–65535.
Normal project sandbox permissions apply to the provider, renderer and kernels.
Grant paths needed by external runtimes and tools through the existing project
settings. Rendering can execute document code and project scripts, as with the
Quarto CLI. Nothing executes merely because a `.qmd` file is opened.

## Development

Run these commands from the RODE repository root:

```sh
cargo test --locked -p rode-quarto
cargo clippy --locked -p rode-quarto --all-targets -- -D warnings
RODE_TEST_QUARTO=/path/to/quarto cargo test --locked -p rode-quarto --test provider
cargo build --locked -p rode-quarto
RODE_TEST_QUARTO=/path/to/quarto python3 crates/rode-quarto/tests/test-preview.py
```

The provider uses the workspace's `rode-extension-api` crate. Quarto-specific
parsing and commands run in the provider executable; RODE supplies the native
notebook UI, kernels, project policy and supervised command terminals.

To run the actual editor regression with this provider, build it and RODE, then
use the RODE checkout's configured UI-test environment:

```sh
RODE_NOTEBOOK_FORMAT_CASE=quarto \
  python3 scripts/ui_display.py -- python3 scripts/test-notebook-formats-ui.py
```

For its isolated SSH fixture, also set `RODE_NOTEBOOK_FORMAT_REMOTE=1` and run the
same test inside `scripts/test-ssh.sh`. Tests use semantic acknowledgements rather
than fixed input sleeps.
