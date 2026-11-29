# Jupyter notebooks

Open `.ipynb` files from the explorer or **Ctrl+P**, or choose **File → New Jupyter notebook**. The native **Jupyter notebooks** extension is enabled by default and can be managed in **View → Extensions**. Viewing and editing saved notebooks require no Jupyter installation.

While a file is opening, a loading circle appears beside its name in the explorer and in the bottom status bar, including while a remote notebook is being transferred and parsed.

## Cells and outputs

Code cells use the independent syntax theme and the kernel's language. Markdown previews use a compact, unboxed layout with restrained headings so text cells can structure the notebook. The **Edit** button opens the source and the existing cell toolbar, including the type selector, move and delete controls. Change Markdown/HTML styling in the source, then choose **Preview** or **Shift+Enter** to render it again. Code and Markdown cells can also be inserted from the notebook toolbar.

Markdown cells support native headings, paragraphs, lists, tables, emphasis, links, images and embedded PNG/JPEG attachments. They can mix Markdown with static HTML equivalents: `h1`–`h6`, `p`/`div`, `br`/`hr`, `strong`/`b`, `em`/`i`, lists, links, images, code and basic tables. HTML character references are decoded, while fenced Markdown code stays literal. Line breaks and paragraphs within table cells are folded into spaces to keep each table row intact. Rendering leaves the original cell source and metadata intact.

Markdown cells also typeset inline `$…$` and display `$$…$$` LaTeX equations, using the same native [Markdown math renderer](markdown.md#latex-equations). No TeX installation or running kernel is needed. Code examples remain literal; unsupported expressions remain visible as source. Click an equation, or focus it and press **Enter**, to copy its LaTeX source; the right-click menu also offers **Copy LaTeX**.

Text headings (`h1`–`h6`) honor `align="left|center|right"` and inline `text-align`; a valid inline style takes precedence. Centered headings wrap within the cell and keep their level, emphasis and clickable links. Headings containing images retain the shared Markdown image layout. Horizontal rules accept solid `border`/`border-top` styles with widths from 0 to 8px and literal colors (hex values or common names such as `gray`). For example:

```html
<h1 align="center">Machine Learning for Bioinformatics</h1>
<h3 align="center">Freie Universität Berlin</h3>
<h5 align="center">Exercise Notebook - Model Selection</h5>
<hr style="border:2px solid gray">
```

Inline image files use the current local/SSH host and sandbox grants; HTML images go through the same bounded loader as Markdown images. External image URLs are not loaded automatically. HTML is presented through native Markdown semantics with the title styles above; other CSS layout, scripts, embedded web frames and interactive widgets are not rendered. The JSON/source views preserve unsupported markup.

Select a cell by clicking its header or editor. Use **+ Code cell**, **+ Markdown cell**, the cell type selector, **Up / Down** and **Delete** to arrange cells. Cell text keeps its editor undo/cursor state through tab switches and moves. Structural changes do not currently have a separate undo history. **Ctrl+F** searches cell sources and selects the next match.

Editable cells grow and shrink to fit their source, including wrapped lines. Scroll the notebook to read long cells; cell editors have no separate scroll area.

Saved and live outputs show stdout/stderr, tracebacks, text representations, PNGs and JPEGs. Common plots work through inline Matplotlib output. Unsupported MIME bundles, HTML output bundles, widget state, attachments, metadata and unfamiliar fields are preserved in the file even when they cannot be rendered. Live display updates and clear-output messages are supported; notebooks are never executed merely by opening them.

**Ctrl+S / Save As** use the normal atomic, revision-checked local/SSH saves. Cell edits and execution outputs mark the notebook dirty; tab close/project changes retain the unsaved-edit guard. An external change prevents overwriting it. A save records its submitted snapshot and leaves changes arriving during that save dirty. The notebook never goes through whole-file text formatting or code-run commands.

Background refreshes after Git operations or agent replies preserve the notebook view and live kernel when the saved contents are unchanged.

Use **Notebook… → Edit JSON source** for direct metadata or unsupported-cell editing. Switching to JSON stops this notebook's kernel; switching back reparses the current unsaved buffer. Invalid/unsupported notebooks remain available as ordinary JSON text, with an explanation. Their contents are never replaced by an empty notebook. The cell renderer supports **nbformat 4** and preserves untouched string/list source representations and unknown JSON fields.

Use **+ Code cell** or **+ Markdown cell** in the toolbar to insert below the selected cell. The same buttons after source cells insert at that position, including at the end of the notebook. Choose **Edit** on a Markdown preview to access these insertion controls. New cells receive keyboard focus immediately.

## Running cells

Execution needs an installed interpreter with `jupyter_client` and an installed compatible kernel on the **project host**. For Python, install `jupyter_client` and `ipykernel` in the chosen environment yourself; for example, in the project terminal:

```sh
uv venv .venv
uv pip install --python .venv/bin/python jupyter_client ipykernel
# Optional plotting and project libraries:
uv pip install --python .venv/bin/python matplotlib
```

Do not recreate an existing environment. You can also use pip or an already prepared interpreter. Select it through **Settings → Environment → Python interpreter and virtual environments**; automatic selection uses the project's `.venv` when available. The editor installs no notebook dependencies. The default Python kernelspec uses that interpreter; a custom kernelspec may explicitly select a different executable.

The compact notebook toolbar keeps run controls, **Insert…**, **Notebook…**, **Kernel settings** and kernel status together. **Insert…** adds code or Markdown cells below the selection; inline insertion remains available between cells. Kernel settings are hidden until opened and scroll within a bounded area, leaving room for cells. A distinct toolbar surface and separator mark the start of the scrolling notebook. Hover kernel status for interpreter/target details.

- **Run cell:** execute the selected code cell in a stateful kernel. Variables persist across runs.
- **Shift+Enter:** run the focused code cell, or render the focused Markdown cell, then focus and scroll to the next cell's source editor. Raw cells advance without execution. The last cell stays selected; no extra cell is created. A rejected submission (for example, while code is already running) keeps the current cell selected.
- **Run all:** execute code cells in document order. An execution error stops the remaining queue. Edits to queued cells invalidate their queued snapshots; outputs from an already running edited/deleted cell are discarded.
- **Interrupt:** interrupt the current execution and discard queued cells. The kernel can be reused afterward.
- **Notebook… → Shut down kernel:** release this notebook's kernel and its processes. The next Run starts a fresh kernel. Old saved outputs remain until a cell actually begins producing a new result; startup/dependency failures preserve them.
- **Python environment:** the dropdown shares the **Settings → Environment** project-host selection and discovered environments, including `.venv`. Selecting here also updates that setting. These controls are grouped under **Kernel settings**. **Refresh kernels** repeats discovery without installing anything or starting a kernel.
- **Kernel:** defaults to **Python · selected environment** for Python notebooks, even when saved Python metadata names an older environment. This launches `ipykernel` with the selected interpreter, rather than a foreign interpreter from a user-installed `python3` spec. The dropdown also lists installed local kernels visible to that interpreter; explicitly selecting another kernelspec honours its executable and language. Changing kernels shuts down the old kernel; the next Run starts the selected one. Other languages can use installed local kernels that support Jupyter's IPC transport. Missing dependencies and discovery errors are shown beside the controls; environments without Jupyter remain selectable.

The working directory is the open project root, or the local notebook's parent directory if no project is open. New untitled local notebooks use the editor's current directory. Remote notebooks reuse the authenticated SSH connection; the interpreter and kernel must already exist there and be visible within the active sandbox. Missing packages/paths fail visibly; there is no automatic installation, upload or fallback to local execution.

The bridge and kernel run under the actual project sandbox, including read-only grants and networking choices. Kernel channels use private Unix IPC sockets on that host, so no Jupyter HTTP server, browser runtime, port forwarding or shared networking is needed. Connection files, IPython runtime data and Matplotlib caches use an owned temporary directory. Only this notebook's kernel is shut down; existing terminals and other RODE windows are independent.

Open **Kernel settings** for the environment, kernelspec, execution target and lifetime controls. New kernels start with **Persist kernel: off**. Their host controller stops after the controlling view closes. Enable **Persist kernel: on** before or during execution to retain the same kernel, variables, queued cells and bounded outputs after tab closure, RODE exit, project/interpreter changes or SSH loss. Changing persistence waits for a host acknowledgement and does not restart the kernel. Save an untitled notebook before enabling persistence, so its kernel can be found by document path later.

Use **Detach kernel** to leave persistent work running. After reopening the same host/project with the same sandbox policy, choose **Reattach kernel**. When multiple matching kernels exist, select one from **Running kernels… / Sessions → Notebook kernels & debuggers**. Reattachment starts no new kernel and executes no cells. A runtime permits one controlling window at a time. Its source snapshots match stable cell IDs and source text before output replay; edited/deleted cells do not receive stale results. Execution assigns missing or duplicate cell IDs and marks that metadata change dirty; save before closing to retain those identities. Outputs collected while detached are retained in host memory and are saved into the notebook only through the usual explicit save. Save As updates host discovery to the new notebook path.

**Shut down**, changing the kernelspec, switching execution targets or switching to JSON source explicitly ends this notebook's kernel. **End runtime** in Sessions also discards retained state. These actions leave its Slurm allocation and other kernels independent. The host owns Run All and continues accepted queues while detached; incomplete submissions, lifetime changes and explicit shutdowns must be acknowledged before a clean exit. Returning from JSON source to Cells or removing a tab preserves pending shutdown tracking; a failed shutdown keeps the window open and reports the error. Clearing outputs updates retained host output without clearing Python variables. Interrupted queues stop, and an interrupted kernel can be reused.

Persistence lasts for the host service/process lifetime; it does not survive host reboot, service termination, Slurm expiry or site logout cleanup. Retained results from an ended persistent kernel remain discoverable until **End runtime** removes them. No kernel memory or credentials are written to RODE preferences. Interactive `input()` prompts, attaching external Jupyter servers/kernels, widgets, JavaScript, HTML/SVG execution, notebook-cell stepping, completion and variable explorers are outside this implementation. The [debugger](debugger.md) supports persistent script/program debugging on the same compute targets.

**Kernel settings** groups execution setup (target, Python environment and kernel) above session persistence and output memory. Selectors align in wide panes and stack in narrow ones. Long names and interpreter paths are shortened visually; hover to read the full value. The settings area scrolls independently so notebook cells remain available below it.

## Slurm execution targets

The [GPU smoke-test notebook](../examples/slurm_gpu_smoke.ipynb) checks execution placement, GPU access, a short matrix workload, training, inline plots and persistent kernel state. Open it with a GPU-enabled PyTorch environment and select your allocation as described below.

For GPU execution, connect to the cluster's login host and use **Project tools → Slurm → New allocation**. Allocations are shared by terminals, notebooks and the debugger. **Keep after disconnect** starts off and governs the allocation separately from **Persist kernel**. Hiding the Slurm panel or stopping a kernel does not release its allocation. Use the confirmed **Release allocation** action when finished. Enable both lifetime settings to retain an allocated kernel after RODE exits or loses SSH.

In **Kernel settings**, click **Refresh** beside **Execution target**, then choose a running allocation under **Execution target**. **Project host** remains the default. The picker lists your running ordinary job IDs, including jobs created outside RODE. Arrays and heterogeneous jobs are not supported as notebook targets in this version. A target is local to the open notebook view and is not saved in the `.ipynb` file. Changing it asks for confirmation before stopping an existing kernel and clearing its variables; **Run** starts a fresh one and saved outputs remain intact. The running kernel reports its compute hostname and job ID.

RODE rechecks the selected job's UID-filtered ID, name and RUNNING state before each kernel start. It launches a noninteractive `srun --jobid=… --overlap` step through the existing SSH channel, with the notebook bridge and kernel together on one allocated node. They communicate through private IPC sockets there; no Jupyter server or forwarded ports are required. The selected Python environment, installed kernelspec, `jupyter_client`, project libraries and project/data paths must be available on the compute node. Interpreter selection is resolved there. GPU visibility comes from Slurm, not queue output. An active sandbox is applied on both hosts; a failed compute-node policy never falls back to the login host or unsandboxed execution.

Kernels share the selected allocation's resources with its other steps, including GPU memory; this does not reserve a separate GPU per notebook. Allocations created from the Slurm panel are independent of shells and do not occupy a compute step while idle. Allocation expiry/cancellation ends its kernels visibly. Kernel interruption and shutdown affect only that notebook's step, not the allocation, other notebooks or the workspace SSH connection. Enable **Persist kernel** as well as retaining the allocation to survive desktop disconnect/exit.

## Image size and saving plots

Each PNG/JPEG output has its own size controls above the image. Use **+ / −**, drag the zoom percentage or click it to enter a value from **1–1600%**, then press **Enter**. **100%** uses the original image dimensions; wide images scroll horizontally inside the cell. Vertical scrolling stays with the notebook. **Fit width** fills the cell width without the compact preview's height cap, while **Fit** restores the compact view.

Size choices stay with each output while the notebook is open, including after scrolling away and back. Appending text or other outputs keeps existing plot textures and controls in place. Rerunning a cell or replacing an image resets that output's size. Zoom does not modify the notebook or its image data. Very large images retain the existing GPU preview reduction.

Right-click a displayed PNG or JPEG output for **Save image as…** and **Copy image**. You can also focus the image and press **Shift+F10** to open its menu. **Save image as…** is also available beside the size controls.

Save opens the shared file picker, with folder navigation above the file list and a separate **File name** field above Save and Cancel. It writes the original image bytes at their full resolution, rather than the reduced on-screen preview. For SSH notebooks, the destination is on the project host and obeys the workspace's file permissions. Choose a new filename; existing files are never overwritten. A missing extension is filled in automatically, and the format is preserved without conversion.

**Copy image** places the decoded image at its original resolution on the desktop clipboard, preserving colours and transparency, including when the kernel runs over SSH. Decoding and clipboard transfer run in the background under the existing image-memory limits. Copying does not save a file or modify the notebook.

The image is captured when you select Save or Copy, so a subsequent cell rerun or display update cannot substitute a different plot. Export does not change notebook content, dirty state or file identity. Quit waits for submitted exports; a failed save keeps the editor open and reports the error. Unsupported or oversized image payloads retain their existing preview limits and remain preserved in notebook JSON.

## Limits

Notebook files have no fixed byte-size ceiling and retain large metadata/output bundles in memory. Native editing supports **1024 cells** and **256 KiB source per cell**; execution accepts up to **128 KiB code per cell** within the bounded stdio transport.

### RAM-only output storage

**Kernel settings → Output RAM budget** offers presets from **64 MiB to 4 TiB**, plus **Custom…** for a size such as `777 MiB`, `1.5 GiB` or `4 TiB`. Type directly in the size field, then click **Apply** or press Enter; Escape discards edits. Invalid input is marked in red with an explanatory tooltip and leaves the previous allowance unchanged. Sizes are rounded to the nearest MiB, with a minimum of **64 MiB** and an upper bound determined by the platform's address space. The default stays **256 MiB**. Configuring an allowance does not reserve that memory; output occupies RAM only as it arrives. The allowance is shared across cells and MIME types. There is no separate text/image byte cap or output-record count cap. The choice is saved for the project and captured by the next Run or Run All, without restarting the kernel. Running queues keep their captured budget. Decreasing the budget does not evict existing output.

The budget accounts for encoded MIME payloads plus JSON collection and output-index overhead. It bounds retained output, rather than total process RSS: Jupyter decoding, transport buffers and decoded image previews require additional working memory. New output or a cross-cell display update is admitted atomically. If it cannot fit, RODE reports that the candidate was omitted, preserves earlier output and keeps computation and Run All running. Clear outputs or increase the budget before the next run to make room.

Attached outputs also consume memory in the RODE desktop, so a remote host's RAM is not the only capacity to consider. The live output store uses RAM only. It creates no output cache files, spool files or hidden HTML exports. Ordinary notebook Save, image export and files explicitly written by user code still work normally. Durability comes from ordinary notebook saves, not a separate output backup.

### Delivery and rendering

- Immutable MIME payloads use shared references. Updating metadata or taking a replay snapshot does not deep-copy large plots/HTML.
- The host keeps cached output-size accounting; it does not serialize every retained cell on each print.
- A new attachment receives a complete snapshot. Later updates carry only newly appended text, new output records or changed displays. Source hashes and monotonic revisions keep replay bound to the correct cell source. If output was skipped while editing source, restoring that source requests a complete replay without rerunning the cell.
- Large updates travel in small UTF-8 packets, independent of the complete payload size. Existing control-message and process-line guards stay bounded. **Receiving output…** remains visible until completed results are delivered; **Idle** follows delivery so saving after completion includes all admitted output.
- Structured notebook serialization borrows shared output values, preserving standard nbformat JSON and unknown metadata without cloning the complete output tree.
- Only visible cells are laid out. A cell initially renders 64 output records; **Show more outputs** reveals additional records. This is a rendering page size, not a retention limit. Text previews show at most 64 KiB per record; full text remains in the notebook.
- Image decoding runs on workers under the shared pixel/memory budget. Encoded image previews allow up to 32 MiB, and at most 16 output textures are cached in one view. Larger/unsupported images remain preserved in notebook data. Markdown previews retain their separate limit of 16 inline images.

These are notebook-display budgets, not file-write limits. For example, Plotly's `figure.write_html(path, include_plotlyjs=True)` writes a standalone HTML file on the kernel's host; a later `figure.show()` can publish a separate large HTML/JavaScript bundle to the notebook. A display-budget warning does not indicate that the file failed to save. RODE currently previews PNG/JPEG and text output; it does not run interactive Plotly JavaScript inline. Open the saved HTML in a browser to use its interactive controls, and omit `show()` when only exporting the file.

Host source queues retain their independent **8 MiB** budget. At most 32 notebook/debugger runtimes are retained per host service; end old runtimes to free their slots. Execution errors and an explicit Interrupt still stop queued work normally.

The notebook renderer and file operations are native Rust. The optional project-host bridge uses the installed Jupyter client to manage its owned kernel; it is launched only after an explicit Run. See [the notebook format](https://nbformat.readthedocs.io/en/latest/format_description.html) and [Jupyter messages](https://jupyter-client.readthedocs.io/en/stable/messaging.html) for the interoperable file and execution protocols.
