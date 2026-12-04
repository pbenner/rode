# Compressed PowerPoint font fixture

`JetBrainsMono-Regular.eot` is the repository's JetBrains Mono 2.304 Regular
face, converted to EOT v2 with MicroType Express compression. It is test data,
not an installed or bundled fallback font. The original copyright and complete
SIL Open Font License are retained in
[`assets/fonts/JetBrainsMono-OFL.txt`](../../../assets/fonts/JetBrainsMono-OFL.txt).

- Source: `assets/fonts/JetBrainsMono-Regular.ttf`
- Source SHA-256: `a0bf60ef0f83c5ed4d7a75d45838548b1f6873372dfac88f71804491898d138f`
- EOT SHA-256: `195ca01c3c718c26c6bf23e72e62706c20b13295c726ec6c6d34b1404d040ac1`
- Encoder: Google's Apache-2.0 [sfntly](https://github.com/googlefonts/sfntly),
  revision `a56f5782f209771aa226063757d57e6b5c948478`.

Generation uses `FontFactory.getInstance().loadFonts(ttfBytes)[0]` and
`new EOTWriter(true).convert(font).copyTo(outputStream)`. No subsetting is
performed. For the fixture build, `NameTable`'s optional ICU charset lookup was
replaced with Java's `Charset.forName`; this font uses standard UTF-16 names.
No encoder or Java runtime is required to build or run RODE or its tests.

Tests construct PPTX archives containing this font and compare the resulting
slide pixels against the original TrueType face. This exercises the compressed
container and glyph reconstruction independently of the decoder implementation.
