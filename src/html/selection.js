(() => {
    const element = document.activeElement;
    // Form selections do not participate in the document Range. Never copy a
    // password field, including a stale page selection behind that field.
    if (element?.type === "password") return "";
    if (typeof element?.selectionStart === "number") {
        return element.value.slice(element.selectionStart, element.selectionEnd);
    }
    // Honour document copy handlers. The bundled copy-TeX handler also works
    // when document JavaScript is disabled, without registering a page listener.
    const data = new DataTransfer();
    document.dispatchEvent(new ClipboardEvent("copy", {
        clipboardData: data, bubbles: true, cancelable: true,
    }));
    if (!data.types.includes("text/plain")) {
        const selected = getSelection();
        if (selected && !selected.isCollapsed) {
            // The upstream handler expands partial formulas to their TeX source.
            // Work on a private range so copying leaves the highlight unchanged.
            const range = selected.getRangeAt(0).cloneRange();
            const clone = range.cloneContents.bind(range);
            range.cloneContents = () => {
                const fragment = clone();
                fragment.querySelectorAll("script,style,noscript,template,[hidden]")
                    .forEach(node => node.remove());
                return fragment;
            };
            let handler;
            const window = {getSelection: () => ({isCollapsed: false, getRangeAt: () => range})};
            const document = {addEventListener: (_, callback) => {handler = callback;}};
            const module = {exports: {}};
            const exports = module.exports;
            /* COPY_TEX */
            handler({clipboardData: data, preventDefault() {}});
        }
    }
    return data.types.includes("text/plain")
        ? data.getData("text/plain") : (getSelection()?.toString() || "");
})()
