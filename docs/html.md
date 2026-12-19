# HTML previews

Open an `.html`, `.htm` or `.xhtml` file from Explorer or **Ctrl+P**. The editor
shows a browser-rendered preview with CSS, fonts, SVG, images and JavaScript,
including self-contained interactive plots. Chromium or Google Chrome must be
installed on the computer running RODE; SSH hosts need no browser. Set
`RODE_HTML_BROWSER` to a browser executable if it is not on `PATH`.

- Use **Edit** to change the source and **Preview** to see it, including unsaved
  changes. Saving uses the usual editor controls.
- Scroll, follow project-relative links, interact with controls, select text and
  copy it with **Ctrl+C** or the context menu.
- Use **Back**, **Forward** and **Home** to navigate. **Reload** rebuilds the preview
  from the current source and reads its assets again.
- Adjust the zoom percentage, use **Ctrl+wheel**, or double-click the percentage
  to return to 100%. **Fullscreen** / **F11** expands the viewer; **Escape** exits.
- Use **Find in page** / **Ctrl+F**, then **Previous** or **Next**.

TeX formulas in `$…$`, `$$…$$`, `\(…\)` and `\[…\]` render offline using bundled
KaTeX, including when document JavaScript is disabled. Code blocks are left as
written. Native MathML and formulas already rendered by the document remain
available. Selecting and copying KaTeX formulas returns their LaTeX source,
alongside any selected text. Previewing never changes the HTML source.

Relative stylesheets, scripts, images and data are read through the current
project's file-access policy, on the local or SSH host. Their paths must stay
inside the project directory (or the HTML file's parent when outside a project).
Hidden assets and links escaping that directory are unavailable; an explicitly
opened hidden HTML file can still display its own source.

**JavaScript** is enabled initially and can be turned off in the toolbar.
**Web resources** is off initially: enable it for documents that load external
stylesheets, scripts, fonts or data over HTTPS, or from local web services.
Normal browser restrictions on insecure and cross-origin requests still apply.
This control is unavailable when the project
sandbox disables networking. External resources use the desktop browser’s network
connection. External page links offer **Open link in browser**.
Downloads, file uploads, pop-up windows and background workers are unavailable.
This is a document preview rather than a replacement for a general web browser.

The preview uses a private, temporary browser profile and an isolated browser
context; it does not share your regular browser's cookies or login. Closing the
tab stops its browser and releases its profile. HTML source remains editable if
the browser is missing or fails to start. **HTML previews** can be disabled in
**View → Extensions**.
