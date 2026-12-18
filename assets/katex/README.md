# Offline HTML math

Unmodified KaTeX 0.19.1 browser assets from the official release. `manifest.json`
records the archive, revision and SHA-256 of every retained file. The MIT license
covers the scripts, stylesheet and KaTeX fonts; retain `LICENSE` in distributions.

RODE embeds the engine, auto-render and copy-TeX extensions, stylesheet and WOFF2
fonts. At runtime it embeds those fonts as data URLs and removes the unused WOFF
and TrueType fallbacks. No npm installation, CDN or project-host font read is
needed. Document renderers and source files stay independent of this fallback.

When upgrading, obtain a pinned upstream release, review the license and scripts,
refresh the manifest and assets together, and run the real-browser HTML tests.
