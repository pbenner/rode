// This closure owns its KaTeX exports. Do not replace a document's renderer or
// configuration; let MathJax finish first, then typeset any remaining TeX.
const render = () => {
    if (!document.body) return;
    let used = false;
    renderMathInElement(document.body, {
        preProcess(source) { used = true; return source; },
        delimiters: [
            {left: "$$", right: "$$", display: true},
            {left: "\\[", right: "\\]", display: true},
            {left: "\\(", right: "\\)", display: false},
            {left: "$", right: "$", display: false},
        ],
        ignoredTags: ["script", "noscript", "style", "textarea", "pre", "code",
            "option", "math", "mjx-container", "svg"],
        ignoredClasses: ["katex", "MathJax", "MathJax_Preview", "no-math", "nomath"],
        throwOnError: false,
        trust: false,
        maxExpand: 1000,
        maxSize: 100,
    });
    // A document that already typeset its math keeps its own stylesheet. Add
    // our fonts only when the fallback actually encounters unrendered TeX.
    if (used) {
        const style = document.createElement("style");
        style.textContent = css;
        document.head.append(style);
    }
};
if (window.MathJax?.startup?.promise?.then) {
    window.MathJax.startup.promise.then(render, render);
} else if (typeof window.MathJax?.Hub?.Queue === "function") {
    window.MathJax.Hub.Queue(render);
} else {
    render();
}
