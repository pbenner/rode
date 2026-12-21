# Image previews

Open an image from the explorer or with **Ctrl+P**. It appears in a normal tab alongside your code. This works for local and SSH projects, with the same sandbox access rules as text files. Remote hosts need no image libraries; decoding happens on the desktop in a background worker.

Supported formats: **PNG, JPEG/JFIF, WebP, GIF, BMP, ICO, TIFF, PNM/PBM/PGM/PPM/PAM, and TGA**. Extensions are case-insensitive. Animated GIFs play automatically with their frame delays and repeat settings. TIFF shows the first page; other animated formats show their first frame. SVG remains editable XML text.

- **Fit** scales the image to the available space without enlarging small images.
- **100%** shows one image pixel per logical screen point. **+ / −** change the zoom; **Ctrl+Plus / Minus** also zoom while the image canvas has focus.
- Scroll or drag to pan a zoomed image. Transparent areas show a checkerboard. Photo orientation is applied when present.
- **Reload**, or **Image: Reload preview** in the command palette, reads the file again after an external change. A failed reload keeps the last successful preview. There is no filesystem watcher.
- Animated GIFs have **Pause / Play** and **Restart** controls. Playback preserves zoom and scrolling. A GIF without a repeat extension plays once; restarting plays it again.

Previews are read-only: Save, Save As, formatting, and Python tools do not write image files. Switching between code and image tabs preserves unsaved text.

Encoded image source files have **no fixed byte-size ceiling** and are loaded into memory. Decoding retains a limit of **64 MiB of decoded pixels** and **16,384 pixels per side**. At RGBA8 this permits up to 16 megapixels; higher bit depths may reach the limit earlier. Invalid or oversized images produce a visible error.

The displayed texture is reduced to at most **4096 pixels per side**, or the GPU's smaller limit. Metadata always shows the original oriented dimensions and marks a **reduced preview** when applicable. At 100% these reduced previews occupy the original logical size, so fine detail is limited by the preview resolution. Open image/PDF previews share a **128 MiB budget** per RODE process for retained raster pixels; document source snapshots are accounted separately; close another image tab if the budget is full. Transfer and decoding buffers are temporary and add memory while loading.

GIF playback keeps the compressed source in RAM and streams one frame ahead through a single texture. Its compositing canvas and preview frames use the same shared pixel budget; long animations do not accumulate decoded frames. Playback errors preserve the last displayed frame and show an explanation; **Restart** retries. Hidden tabs request no animation timers or ongoing decoding. Closing or replacing a preview releases its decoder, texture and retained source. Notebook GIF outputs share this playback engine; other inline images and backgrounds use a static poster.
