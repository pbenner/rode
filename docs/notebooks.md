# Jupyter notebooks

Open `.ipynb` from Explorer or **Ctrl+P**, or choose **File → New Jupyter notebook**.
Saved notebooks can be viewed/edited without Jupyter. Running cells needs an
installed kernel on the project host.

## Cells and outputs

Select a cell, edit its source and use **+ Code cell** / **+ Markdown cell** to
insert below it. The cell toolbar changes type, moves or deletes cells. Text
retains native undo; structural cell changes have no separate undo history.
**Ctrl+F** searches cell sources. Use **Previous** / **Next**, **Shift+Enter** /
**Enter** to move between matches, including within a cell. Search keeps focus
and wraps around the notebook; **Escape** closes it and returns to the matched
cell. Enter in a cell continues to edit its source.

Markdown previews use a compact layout. **Edit** opens the source/toolbar;
**Preview** or **Shift+Enter** renders it again. Headings, lists, tables, links,
images and native LaTeX equations are supported. Static HTML equivalents can mix
with Markdown, including aligned headings and simple solid horizontal rules:

```html
<h1 align="center">Machine Learning for Bioinformatics</h1>
<h3 align="center">Freie Universität Berlin</h3>
<hr style="border:2px solid gray">
```

Headings accept left/center/right alignment; rules accept solid widths from 0 to
8px and literal colors. General CSS layouts, scripts, frames and JavaScript widgets
do not run in Markdown. Linked images follow project access; external URLs are not
loaded automatically.
See [Markdown math](markdown.md#latex-equations) for equation controls.

Outputs show text, rendered Markdown, errors and PNG/JPEG/GIF images. Animated GIFs
play automatically with **Pause / Play** and **Restart** controls above the image.
Unknown metadata, attachments and unsupported MIME bundles remain preserved in the file. **Show more outputs**
reveals additional records; shortened text previews do not truncate saved data.

**Ctrl+S** and **Save As** use normal conflict-protected saves. Cell edits and
accepted outputs mark the notebook dirty; changes arriving during a save remain
unsaved. **Notebook… → Edit JSON source** stops its kernel and opens the underlying
buffer. Switching back reparses it and keeps the selected allocation, execution
mode and persistence. Editing the JSON kernelspec changes the selected kernel.
Reloads also preserve execution choices. A changed file detaches persistent computation;
nonpersistent kernels stop before that notebook can start a replacement. Invalid native
notebooks remain editable as JSON without losing these settings or being replaced with
an empty notebook.

## Running cells

For Python, use an existing environment or explicitly prepare one on the project
host; do not recreate an existing environment:

```sh
uv venv .venv
uv pip install --python .venv/bin/python jupyter_client ipykernel matplotlib
```

RODE installs no kernel dependencies automatically. Choose the interpreter in
**Kernel settings** or **Settings → Environment**. The default **Python · selected
environment** uses that Python; an explicitly chosen kernelspec can name another
executable. **Refresh kernels** only repeats discovery.

| Control | Behavior |
| --- | --- |
| Run cell | Executes the selected code cell, preserving kernel variables |
| Shift+Enter | Runs code or renders Markdown, then focuses the next cell's source; the last cell stays selected |
| Run all | Executes code in order; an execution error stops the remaining queue |
| Interrupt | Interrupts current work and clears queued cells; the kernel remains reusable |
| Restart kernel | Stops current and queued work, then starts a fresh kernel with the same settings; variables are cleared, cell contents and outputs are kept |
| Notebook… → Shut down kernel | Ends that kernel; the next Run starts a fresh one |

Restart is also available as **Notebook: Restart kernel** in the command palette.
It leaves the selected Slurm allocation running and executes no cells automatically.

While cells run, the toolbar shows **Running cell N of M** using the notebook's
cell numbers. Click it to reveal and focus that cell. The cell itself has a
highlighted border and **Running [*]** label. Execution does not scroll the
notebook automatically, so you can keep reading or editing elsewhere.

Rejected submissions keep the current cell selected. Editing queued source
invalidates that queued snapshot; changed/deleted source does not receive stale
outputs. Startup errors preserve previous saved outputs.

**Kernel settings → Execution mode** selects **Sandboxed** or **Outside sandbox**
for this notebook, initially following the project's actual mode. Sandboxed requires
an active project sandbox; Outside sandbox uses normal host permissions. This
choice applies on the project host or selected Slurm node and does not change the
project policy for agents or other tools. Changing a running kernel's mode requires
confirmation, stops it and clears its variables. Cell source and outputs are kept;
the next Run starts a fresh kernel. Restart preserves the selected mode.

Execution uses the project root on its host. The interpreter,
kernel and libraries must be installed and accessible there. Kernel channels use
private IPC; no Jupyter HTTP server or forwarded ports are required. Remote failure
never falls back to local execution. Interactive `input()`, external Jupyter
servers and inline JavaScript are unsupported.

## Keep and reattach a kernel

**Persist kernel** defaults off and stops the kernel when its controlling view
closes. Enable it before disconnecting if variables,
queued work and outputs should remain in the host service. Save an untitled
notebook first so discovery can identify it by path.

Use **Detach kernel** to leave persistent work. Reopen the same host/project with
the same execution mode (and sandbox policy when sandboxed), then choose
**Reattach kernel**. **Running kernels…** / **Terminals →
Kernels, debuggers & model servers** chooses among matches. Reattachment executes
no cells and permits one controlling window. Save any assigned cell IDs before
closing so output replay can match them later.

Explicit Shut down, kernelspec/target/mode changes and JSON-source switching end this
kernel. **End runtime** also removes retained state. These actions leave other
kernels and its allocation independent. Clearing output does not clear variables.
Persistence cannot survive service termination, host reboot or scheduler expiry.
Detached output stays in RAM until explicitly saved into the notebook.

If shutdown fails, choose **Retry shutdown** in the cells or JSON-source toolbar. RODE retains
the original kernel's cleanup even if its tab closes and blocks new kernels
until termination is verified. Retrying Quit, project close or vault locking also
retries this cleanup. Other running kernels can continue their work.
If SSH was lost, reconnect to the same host and project first; cleanup then uses
the new authenticated connection with its original policy and runtime identity.

## Slurm execution targets

Create a reservation in **Project tools → Slurm**, then choose its running job
under **Kernel settings → Execution target**. **Project host** is the default.
Changing targets stops the old kernel after confirmation and clears its variables;
the next Run starts a fresh one.

The project, helper, interpreter and libraries must be available on the compute
node. GPU visibility comes from Slurm. A running kernel keeps its allocation active,
regardless of the allocation's **Keep after disconnect** setting. **Persist kernel**
keeps that kernel and its allocation alive after disconnect. Stopping a kernel
leaves its reservation while an allocation view or another consumer remains;
**Keep after disconnect** also retains an unused reservation. Release it explicitly in Slurm
when finished.
See the [allocation workflow](slurm.md) and [GPU smoke-test notebook](../examples/slurm_gpu_smoke.ipynb).

## Image size and saving plots

Use **+ / −** or enter **1–1600%** above each plot. **100%** uses original dimensions;
**Fit width** fills the cell width, while **Fit** restores the compact preview.
Wide images pan with horizontal scrolling, **Shift+wheel**, or their scrollbar;
ordinary vertical scrolling moves through the notebook. Size choices affect
display, not notebook data. Reloading offscreen images preserves their space,
so scrolling back to a plot keeps your reading position.

Right-click a PNG/JPEG/GIF for **Save image as…** or **Copy image**; **Shift+F10** opens
the same menu when focused. Save is also beside the size controls. Choose a folder
and new filename; existing files are not overwritten. SSH saves target the
project host under its permissions. Original image bytes/resolution are preserved.
Saving a GIF preserves every frame and its timing. Copy places a full-resolution
decoded image on the desktop clipboard; for GIFs, this is the first frame.

## Interactive widgets

RODE renders core `ipywidgets` controls directly in notebook cells: image widgets,
VBox/HBox layouts, Play controls, numeric sliders and fields, choices, checkboxes,
text fields, labels and buttons. Play controls support autoplay and repeat;
`jslink`/`jsdlink` connections keep linked controls in sync. Python observers and
button callbacks continue working after the cell finishes, locally or over SSH.

Selection sliders and numeric dropdown choices use sliders with the original
choice labels and values. Categorical dropdowns keep their menus. Markdown
outputs, including those inside Output widgets, use the normal notebook Markdown
renderer rather than Python object descriptions.

Install `ipywidgets` in the notebook's Python environment if needed. No widget
package is required on the desktop when the kernel runs remotely. Saved widget
state can be previewed; run its cell or reattach its live kernel to use the controls.
Image widgets share the normal image zoom, save and clipboard actions.
Custom JavaScript widget packages and HTML widgets are not rendered by this native
viewer; unsupported widgets show an explanation while preserving their data.

## Limits

Notebook files have no fixed byte-size ceiling. Native cells support nbformat 4,
up to **1024 cells**, **256 KiB source per cell** and **128 KiB per execution**.
Unsupported data is preserved, but viewing large files still needs available RAM.

### RAM-only output storage

**Kernel settings → Output RAM budget** defaults to **256 MiB**, shared across
cells and MIME types. Presets range from **64 MiB to 4 TiB**; **Custom…** accepts
values such as `777 MiB` or `1.5 GiB`, within the platform's address space. Apply or
Enter commits; Escape discards the edit. Choosing a large budget does not
preallocate RAM. The next Run/Run All captures it; lowering it does not evict
accepted output.

If new output cannot fit, it is omitted with a warning while computation and
kernel variables continue. Clear output or increase the next run's budget.
There is no separate per-cell text/image or record-count cap. Desktop output,
decoding and transport also consume memory, so the allowance is not a total-RSS
limit. Live storage uses RAM only; durability comes from ordinary saves.

### Delivery and rendering

**Receiving output…** remains until delivery finishes. Wait for Idle before saving
if you need all admitted results. Large results arrive in bounded packets;
rendering may show a smaller image/text preview while retaining original data.

Writing a standalone HTML file and displaying it are separate operations. For
example, Plotly `write_html(...)` can succeed while `show()` publishes a large
HTML/JavaScript bundle that RODE cannot render interactively. A display-budget
warning does not prove that the file write failed. Open the saved HTML in a browser
for interactive plots, or omit `show()` when exporting only.
