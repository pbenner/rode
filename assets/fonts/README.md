# Bundled fonts

RODE embeds the unmodified `Inter-Regular.ttf` from the official
[Inter 4.1 release](https://github.com/rsms/inter/releases/tag/v4.1).
The font is by Rasmus Andersson and the Inter Project Authors, distributed under
the SIL Open Font License 1.1. Its complete copyright and license text are
retained in `Inter-LICENSE.txt`.

Code, terminal and other monospace text use the unmodified
`JetBrainsMono-Regular.ttf` from the official
[JetBrains Mono 2.304 release](https://github.com/JetBrains/JetBrainsMono/releases/tag/v2.304).
Its complete SIL Open Font License 1.1 and copyright notice are retained in
`JetBrainsMono-OFL.txt`.

Display headings can use the unmodified `Oxanium-Medium.ttf` from the
[pinned upstream revision](https://github.com/googlefonts/oxanium/tree/a8f39e0c71186190027a093e9001459410192d1e),
with its complete SIL Open Font License notice in `Oxanium-OFL.txt`.

Additional Unicode symbols, superscripts and subscripts use the unmodified
`DejaVuSans.ttf` and `DejaVuSansMono.ttf` from the official
[DejaVu 2.37 release](https://github.com/dejavu-fonts/dejavu-fonts/releases/tag/version_2_37).
The complete upstream notice, including the Bitstream Vera and Arev terms and
the DejaVu public-domain declaration, is retained in `DejaVu-LICENSE.txt`.
These faces follow the existing fonts in each fallback chain; the monospace
chain prefers Sans Mono, and the proportional chain prefers Sans.

Styled mathematical letters, Greek symbols and extended operators use the
unmodified full TTF from the official [Noto Sans Math 3.000 release](https://github.com/notofonts/math/releases/tag/NotoSansMath-v3.000).
The archive member is `NotoSansMath/full/ttf/NotoSansMath-Regular.ttf`;
its complete SIL Open Font License notice is retained in `NotoSansMath-OFL.txt`.
It follows the text faces in both fallback chains.

Coverage tests check the assigned superscripts/subscripts, arrows, mathematical
operators, extended math symbols and mathematical alphabets in native text,
code and display headings. This is not a full Unicode font collection: CJK/Indic
scripts and some recent emoji still need additional fonts.

`manifest.json` pins upstream archives or revisions and bundled files by SHA-256.
When updating a font, review the upstream release and license, then update the
binary, complete notice and manifest together. No font modifications are made.

The faces are compiled into the editor and installed once per UI context,
before its first native frame. There is no runtime download or system-font dependency.
Proportional interface text uses Inter; monospace text uses JetBrains Mono.
Existing font-size preferences and Unicode/emoji fallbacks remain available.

egui rasterizes outline glyphs into its DPI-aware atlas using grayscale coverage
and linear texture filtering; text is aligned to physical pixels. It does not
use the operating system's RGB subpixel renderer or TrueType hinting engine.
Typeface choice therefore matters at small sizes. Ligatures are not enabled by
installing a font: source and terminal text keep egui's character-based layout.

`rode --theme-licenses` prints the complete font notices. The Debian notice
collector includes this output in `THIRD-PARTY-NOTICES.gz`; standalone binary
distributions must retain the applicable font notices too.
