(x, y) => {
    let doc = document;
    let element = doc.elementFromPoint(x, y);
    // Project-local frames share the resource policy. Cross-origin frames keep
    // their outer cursor without introducing access to their documents.
    while (element?.tagName === "IFRAME") {
        let nested;
        try { nested = element.contentDocument; } catch (_) { break; }
        if (!nested) break;
        const bounds = element.getBoundingClientRect();
        x -= bounds.left + element.clientLeft;
        y -= bounds.top + element.clientTop;
        doc = nested;
        element = doc.elementFromPoint(x, y);
    }
    if (!element) return "default";
    const style = doc.defaultView.getComputedStyle(element);
    // Send only the standard fallback, never a potentially large data-URL cursor.
    const cursor = style.cursor.slice(style.cursor.lastIndexOf(",") + 1).trim();
    if (cursor !== "auto") return cursor;
    if (element.closest("a[href],area[href]")) return "pointer";
    if (element.closest("button,select,option") || element.disabled) return "default";
    if (style.userSelect === "none") return "default";
    if (element.isContentEditable || element.tagName === "TEXTAREA") return "text";
    if (element.tagName === "INPUT") {
        return /^(text|search|email|url|tel|password|number)$/.test(element.type) ? "text" : "default";
    }
    // caretRangeFromPoint finds nearby text even over an image or blank space.
    // Require a visible text fragment under the pointer; never alter selection.
    const caret = doc.caretRangeFromPoint(x, y);
    const node = caret?.startContainer;
    if (node?.nodeType !== Node.TEXT_NODE || !element.contains(node)) return "default";
    const range = doc.createRange();
    // Measure only the neighbouring characters, even in a very large code block.
    range.setStart(node, Math.max(0, caret.startOffset - 1));
    range.setEnd(node, Math.min(node.length, caret.startOffset + 1));
    return Array.from(range.getClientRects()).some(rect =>
        x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
    ) ? (style.writingMode.startsWith("vertical") ? "vertical-text" : "text") : "default";
}
