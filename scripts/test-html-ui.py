#!/usr/bin/env python3
"""Browser HTML: CSS/assets, JavaScript, input, navigation and editable fallback."""

import contextlib
import hashlib
import http.server
import os
import threading
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["RODE_UI_ARTIFACTS"] = str(ROOT / "target/html-ui")
from test_capabilities import html_browser, skip
from ui_fixture import native_session, project_args
from ui_harness import (
    click,
    fixture_directory,
    fixture_environment,
    key,
    mouse_button,
    text,
    window_geometry,
)

HTML = r"""<!doctype html><meta charset="utf-8"><title>RODE HTML fixture</title>
<link rel="stylesheet" href="assets/style.css">
<div aria-hidden="true" style="position:fixed;right:20px;top:20px;width:40px;height:40px;background:rgb(224,48,176)"></div>
<button id="action">Change color</button><input id="entry" aria-label="Entry">
<textarea aria-label="Multiline entry" style="position:absolute;left:240px;top:75px;width:200px;height:60px"></textarea>
<span style="position:fixed;left:650px;top:20px;user-select:text">Selectable text</span>
<a href="details.html" style="position:fixed;left:650px;top:60px;cursor:pointer">Link cursor</a>
<span style="position:fixed;left:650px;top:100px;cursor:ew-resize">Resize cursor</span>
<span style="position:fixed;left:650px;top:140px;user-select:none">Not selectable</span>
<span style="position:fixed;left:650px;top:180px;cursor:url(assets/cursor.svg),text">Cursor image fallback</span>
<div style="position:fixed;left:300px;top:20px;font:20px monospace;line-height:30px">Select this text.</div>
<div style="position:fixed;left:300px;top:165px">Formula \(\frac{1}{2}+\sqrt{x}\) end.
<div>\[\int_0^1 x^2\,dx=\frac{1}{3}\]</div>
<pre>Code \(leave this alone\)</pre><span hidden>INVISIBLE_COPY</span>
<script>void 'INVISIBLE_SCRIPT';</script></div>
<p id="status">Starting JavaScript</p><p id="data">Loading local data</p>
<p><a href="details.html">Local details</a></p>
<p><a href="https://example.com/">External link</a></p>
<svg width="120" height="50"><rect width="120" height="50" fill="orange"/></svg>
<script src="assets/app.js"></script><img src="escape.txt" alt=""><img src="hidden-alias.txt" alt="">
<div style="height:1800px;width:1800px"></div><p>End of HTML document</p>"""
CSS = """body {margin:20px; background:rgb(24,44,74); color:white; font:20px sans-serif}
button,input {display:block; width:180px; height:40px; margin-bottom:15px; box-sizing:border-box}
a {color:white} body.changed {background:rgb(24,134,54)}
body.scrolled {background:rgb(134,34,144)} body.sideways {background:rgb(24,134,144)}"""
JS = """let actions=0; document.querySelector('#action').onclick=()=>{
    document.body.classList.add('changed'); document.querySelector('#action').textContent='Action '+(++actions);
};
document.querySelector('#status').textContent='JavaScript is working';
addEventListener('scroll',()=>{
    document.body.classList.toggle('scrolled',scrollY>=20);
    document.body.classList.toggle('sideways',scrollX>=20);
});
Promise.all([fetch('assets/data.json').then(r=>r.json()),fetch('hidden-alias.txt')]).then(([d,r])=>document.querySelector('#data').textContent=d.message+' / '+(r.status===403?'Hidden alias blocked':'Hidden alias allowed'));"""


def background(pixels, green=False):
    return (
        sum(
            count
            for (r, g, b), count in pixels.colors().items()
            if r < 50 and (g > 100 and b < 90 if green else 25 < g < 70 and b > 55)
        )
        > pixels.width * pixels.height // 2
    )


def page_point(ui, x, y):
    state = ui.layout()
    rect = next(b["rect"] for b in state["buttons"] if b["name"] == "html-preview")
    origin = window_geometry(ui.window)[:2]
    return tuple(
        round(offset + point * state["pixels_per_point"])
        for offset, point in zip(origin, (rect[0] + x, rect[1] + y))
    )


def cursor_feedback(ui):
    for x, y, cursor in [
        (660, 25, "Text"),
        (660, 65, "PointingHand"),
        (660, 105, "ResizeHorizontal"),
        (660, 145, "Default"),
        (660, 185, "Text"),
        (60, 90, "Text"),
        (60, 35, "Default"),
    ]:
        ui.move_pointer(*page_point(ui, x, y))
        ui.layout(
            lambda state: state.get("cursor") == cursor, "HTML cursor did not become " + cursor
        )


def document_marker(pixels, details=False):
    # Main and details pages can both be green after interactive/history
    # navigation. Require their distinct rendered markers, not just a URL or
    # shared background, before the next action. Tolerate JPEG edge rounding.
    return (
        sum(
            count
            for (r, g, b), count in pixels.colors().items()
            if (r > 210 and 175 < g < 210 and b < 80 if details else r > 190 and g < 90 and b > 140)
        )
        > 500
    )


def click_page(ui, x, y, button=1):
    x, y = page_point(ui, x, y)
    ui.move_pointer(x, y)
    mouse_button(x, y, button, True)
    mouse_button(x, y, button, False)
    if button == 1:
        ui.control("html-preview", focused=True)
    else:
        ui.control("html-copy")


def scroll_page(ui, green=False):
    point = ui.control("html-preview", hovered=True)
    click(*point, button=5)
    ui.wait_pixels(
        "wheel-down.png",
        "html-preview",
        lambda pixels: (
            sum(
                count
                for (r, g, b), count in pixels.colors().items()
                if r > 100 and g < 70 and b > 100
            )
            > pixels.width * pixels.height // 2
        ),
        "A wheel notch did not scroll the HTML page by a usable distance",
    )
    click(*point, button=4)
    ui.wait_pixels(
        "wheel-up.png",
        "html-preview",
        lambda pixels: background(pixels, green),
        "The HTML page did not scroll back to the top",
    )
    click(*point, button=7)
    ui.wait_pixels(
        "wheel-right.png",
        "html-preview",
        lambda pixels: (
            sum(
                count
                for (r, g, b), count in pixels.colors().items()
                if r < 70 and g > 100 and b > 100
            )
            > pixels.width * pixels.height // 2
        ),
        "Horizontal wheel input did not scroll the HTML page",
    )
    click(*point, button=6)
    ui.wait_pixels(
        "wheel-left.png",
        "html-preview",
        lambda pixels: background(pixels, green),
        "The HTML page did not scroll back to the left",
    )
    ui.layout(lambda state: not state.get("scrolling", False), "HTML wheel input did not settle")


def find_and_copy(ui, value):
    key("f", ("Control_L",))
    ui.control("html-find", focused=True)
    ui.edit("html-find", value)
    key("Return")
    ui.control("html-preview", focused=True)
    key("c", ("Control_L",))
    ui.wait(lambda: ui.clipboard() == value, "Find/copy did not select " + value)


def drag_text(ui):
    rect = next(b["rect"] for b in ui.layout()["buttons"] if b["name"] == "html-preview")
    start = round(rect[0] + 300), round(rect[1] + 35)
    # End inside the last glyph. Overshooting a fixed-position block asks the
    # browser for the body caret, whose document order is unrelated to that row.
    end = round(rect[0] + 503), start[1]
    ui.move_pointer(*start)
    mouse_button(*start, 1, True)
    ui.move_pointer(*end)
    mouse_button(*end, 1, False)
    ui.control("html-preview", focused=True)
    key("c", ("Control_L",))
    ui.wait(lambda: ui.clipboard() == "Select this text.", "Dragging did not select HTML text")


def copy_math(ui):
    click_page(ui, 900, 400)
    key("a", ("Control_L",))
    ui.click("html-preview", mouse_button=3)
    ui.click("html-copy")

    def copied():
        value = ui.clipboard() or ""
        return not any(
            marker in value for marker in ("INVISIBLE_COPY", "INVISIBLE_SCRIPT")
        ) and all(
            part in value
            for part in (
                r"Formula $\frac{1}{2}+\sqrt{x}$ end.",
                r"$$\int_0^1 x^2\,dx=\frac{1}{3}$$",
                r"Code \(leave this alone\)",
            )
        )

    ui.wait(
        copied,
        "Offline math did not render/copy as LaTeX, or changed a code block",
    )


@contextlib.contextmanager
def external_stylesheet():
    requests = []

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            requests.append(self.path)
            self.send_response(200)
            self.send_header("Content-Type", "text/css")
            self.end_headers()
            self.wfile.write(b"body {background:rgb(174,24,124) !important}")

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            yield server.server_port, requests
        finally:
            server.shutdown()
            worker.join(timeout=5)


def run():
    browser = html_browser()
    remote = os.environ.get("RODE_HTML_UI_CASE") == "ssh"
    label = "ssh" if remote else "local"
    with (
        external_stylesheet() as (port, requests),
        fixture_directory(prefix="rode-html-ui-") as base,
    ):
        project = base / "project"
        (project / "assets").mkdir(parents=True)
        path = project / "index.HTML"
        html = HTML.replace(
            '<link rel="stylesheet" href="assets/style.css">',
            f'<link rel="stylesheet" href="assets/style.css"><link rel="stylesheet" href="http://127.0.0.1:{port}/remote.css">',
        )
        path.write_text(html)
        (project / "notes.txt").write_text("Another document\n")
        outside = base / "secret.txt"
        outside.write_text("This must stay outside the HTML preview")
        (project / "escape.txt").symlink_to(outside)
        (project / ".secret.txt").write_text("Hidden asset must not be served")
        (project / "hidden-alias.txt").symlink_to(project / ".secret.txt")
        (project / "assets/style.css").write_text(CSS)
        (project / "assets/cursor.svg").write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><path d="M0 0L16 8L0 16Z"/></svg>'
        )
        (project / "assets/app.js").write_text(JS)
        (project / "assets/data.json").write_text('{"message":"Local data loaded"}')
        (project / "details.html").write_text(
            """<!doctype html><style>.katex {font-size:30px}</style>
<body style="background:rgb(24,134,54)">Local details page
<div aria-hidden="true" style="position:fixed;right:20px;top:20px;width:40px;height:40px;background:rgb(240,192,48)"></div>
<span class="katex" id="owned-math">Already rendered math</span>
<script>new MutationObserver(()=>{
    if(getComputedStyle(document.querySelector('#owned-math')).fontSize!=='30px')
        document.body.style.background='rgb(174,24,24)';
}).observe(document.head,{childList:true});</script></body>"""
        )
        env = fixture_environment(base)
        # Missing runtimes must leave a usable editor, independent of optional coverage.
        env["RODE_HTML_BROWSER"] = str(base / "missing-browser")
        with native_session(
            project_args(project, remote=remote), env, project, label + "-missing"
        ) as ui:
            ui.open_file(path.name)
            ui.control("html-error")
            ui.click("html-edit")
            ui.source(html)
        if not browser:
            skip("html-browser", "Install Chromium or set RODE_HTML_BROWSER", test="test-html-ui")
            return
        env["RODE_HTML_BROWSER"] = browser
        with native_session(
            project_args(project, remote=remote, sandbox=True), env, project, label
        ) as ui:
            ui.open_file(path.name)
            ui.control("html-ready")
            ui.control("html-resource-error")
            ui.wait_pixels("initial.png", "html-preview", background, "Linked CSS was not rendered")
            cursor_feedback(ui)
            scroll_page(ui)
            drag_text(ui)
            copy_math(ui)
            click_page(ui, 60, 22, button=3)
            ui.click("html-copy")
            ui.absent("html-copy")
            click_page(ui, 60, 35)
            ui.wait_pixels(
                "interactive.png",
                "html-preview",
                lambda p: background(p, True),
                "JavaScript did not handle the button click",
            )
            find_and_copy(ui, "Action 1")
            click_page(ui, 60, 90)
            text("Interactive entry")
            for _ in range(3):
                ui.open_file("notes.txt")
                ui.source("Another document\n")
                ui.click("editor-tab:" + hashlib.sha256(str(path).encode()).hexdigest())
                ui.control("html-ready")
                scroll_page(ui, green=True)
                find_and_copy(ui, "Action 1")
            click_page(ui, 60, 90)
            key("a", ("Control_L",))
            key("c", ("Control_L",))
            ui.wait(
                lambda: ui.clipboard() == "Interactive entry",
                "HTML input could not select/copy text",
            )
            key("Tab")
            ui.control("html-preview", focused=True)
            text("Line one")
            key("Return")
            text("Line two")
            key("a", ("Control_L",))
            key("c", ("Control_L",))
            ui.wait(
                lambda: ui.clipboard() == "Line one\nLine two", "HTML Tab or multiline input failed"
            )
            find_and_copy(ui, "Hidden alias blocked")
            find_and_copy(ui, "Local data loaded")
            click_page(ui, 500, 350)
            key("a", ("Control_L",))
            key("c", ("Control_L",))
            ui.wait(
                lambda: "JavaScript is working" in (ui.clipboard() or ""),
                "Document text was not selectable",
            )
            click_page(ui, 70, 235)
            ui.control("html-location:" + hashlib.sha256(b"/details.html").hexdigest())
            ui.wait_pixels(
                "document-math.png",
                "html-preview",
                lambda p: document_marker(p, True),
                "Navigating to the details page did not paint its contents",
            )
            ui.wait_pixels(
                "document-math.png",
                "html-preview",
                lambda p: document_marker(p, True) and background(p, True),
                "The HTML fallback overrode the document's own math styles",
            )
            ui.click("html-back")
            ui.control("html-location:" + hashlib.sha256(b"/index.HTML").hexdigest())
            ui.wait_pixels(
                "back.png",
                "html-preview",
                document_marker,
                "Back did not render the original document",
            )
            ui.click("html-forward")
            ui.control("html-location:" + hashlib.sha256(b"/details.html").hexdigest())
            ui.wait_pixels(
                "forward.png",
                "html-preview",
                lambda p: document_marker(p, True) and background(p, True),
                "Forward did not render the details document",
            )
            ui.click("html-home")
            ui.control("html-location:" + hashlib.sha256(b"/index.HTML").hexdigest())
            ui.wait_pixels(
                "home.png",
                "html-preview",
                lambda p: document_marker(p) and background(p),
                "Home did not reload the original document",
            )
            click_page(ui, 70, 280)
            ui.control("html-external")
            ui.wait_pixels(
                "external.png",
                "html-preview",
                background,
                "An external link discarded the document",
            )
            ui.click("html-preview", mouse_button=3)
            ui.click("html-copy")
            key("F11")
            ui.control("pdf-fullscreen")
            ui.absent("menu-file")
            key("Escape")
            ui.absent("pdf-fullscreen")
            ui.resize(640, 900)
            ui.control("html-fullscreen-toggle")
            ui.resize(1380, 900)
            ui.click("html-edit")
            ui.source(html)
            key("End", ("Control_L",))
            text("\nunsaved HTML edit")
            expected = html + "\nunsaved HTML edit"
            ui.source(expected)
            ui.click("html-show")
            ui.control("html-ready")
            ui.click("html-edit")
            ui.source(expected)
            ui.command("Save file")
            ui.wait(lambda: "unsaved HTML edit" in path.read_text(), "HTML source did not save")
            ui.source(path.read_text())
            ui.click("html-show")
            ui.click("html-scripts")
            ui.wait_pixels(
                "no-script.png",
                "html-preview",
                background,
                "Disabling JavaScript broke the stylesheet",
            )
            ui.click("html-reload")
            ui.control("html-ready")
            cursor_feedback(ui)
            drag_text(ui)
            copy_math(ui)
            assert not requests, "External resources were fetched without opting in"
            ui.click("html-network")
            ui.wait_pixels(
                "web-resources.png",
                "html-preview",
                lambda pixels: (
                    sum(
                        count
                        for (r, g, b), count in pixels.colors().items()
                        if r > 130 and g < 70 and b > 90
                    )
                    > pixels.width * pixels.height // 2
                ),
                "Opted-in external CSS did not load",
            )
            assert requests

        print(
            label
            + ": HTML assets, CSS, JavaScript, scrolling, selection, math, editing, copy, find and fullscreen passed."
        )


if __name__ == "__main__":
    run()
