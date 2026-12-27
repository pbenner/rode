# Artwork and licensing

RODE's own code is covered by the repository's [MIT license](https://github.com/pbenner/rode/blob/main/LICENSE). Bundled fonts, parser grammars, syntax themes and other dependencies retain their own terms.

Project skills, scripts and templates under `.agents/skills/` and `.specify/`
come from [GitHub Spec Kit revision `571736d`](https://github.com/github/spec-kit/tree/571736d35db0f0611f2faf90bc0703f2eb632670),
under the MIT license retained in `.specify/LICENSE`.

The Blood preset is an original native adaptation of the colors and monospace
styling at [blood-lang.org](https://blood-lang.org/). It uses the existing bundled
JetBrains Mono face; no website code, logo, textures or fonts are redistributed.

The native Word viewer uses the MIT-licensed [rdocx engine](https://github.com/tensorbee/rdocx), pinned in `Cargo.lock`. Its bundled substitute fonts retain their own licenses and notices. Debian dependency notices include the upstream engine license, font licenses, font notices and subset descriptions; no Microsoft Office fonts are redistributed.

Spreadsheet previews use [Calamine](https://github.com/tafia/calamine) and [ssfmt](https://docs.rs/ssfmt/); CSV/TSV parsing uses the Rust [csv reader](https://docs.rs/csv/). Their dependency licenses are included in the generated package notices.

HTML previews embed the unmodified engine, auto-render and copy-TeX extensions,
stylesheet and WOFF2 fonts from [KaTeX 0.19.1](https://github.com/KaTeX/KaTeX/releases/tag/v0.19.1)
under its MIT license. `assets/katex/manifest.json` pins the archive, revision and
individual files. The complete upstream notice is embedded in
`rode --theme-licenses` and included in Debian third-party notices. At runtime,
font URLs become embedded data URLs; no CDN or runtime download is needed.

The native PowerPoint viewer uses the Apache-2.0 licensed [BetterOffice](https://github.com/openooxml/betteroffice) Rust crates, pinned through `Cargo.lock`. Distribution dependency notices include their upstream license texts. It reuses the unmodified bundled Inter face and its existing SIL Open Font License notice; no Microsoft Office fonts or proprietary presentation engine are redistributed. Embedded EOT/MTX decoding uses the MPL-2.0 [eotrs crate](https://github.com/reductoai/eotrs), a pure Rust port of libeot. Dependency notices include its upstream license and attribution. Fonts embedded in user presentations retain their own terms and remain in the private preview worker.

The Sumi-e pine/crane, bamboo/bird and plum-blossom illustrations and the Samurai
warrior, kabuto helmet, castle and tsuba sword guard are original artwork generated
for RODE with the built-in image-generation tool. Their source
PNGs and generation prompts are retained under `assets/themes/`; none incorporate
an imported artist's image. The editor derives transparent ink masks from its
embedded illustrations and tints them for the light and dark palettes.

The Sumi-e icon treatment is native drawing code written for RODE: pressure-varied
strokes on the existing icon grid, with paper and ink-brush motifs. No external
icon images, fonts or paths were imported for this treatment. It uses the same
RODE license as the native outline renderer.

## Icon source review

The review on 2026-10-29 inspected the icon drawing code, repository artwork, Cargo dependencies and Debian notice generation:

| Item | Implementation and finding |
| --- | --- |
| Navigation, menus and toolbars | `src/app/icons.rs` draws lines, circles and rectangles in Rust on a 24-unit grid. No imported Codicon SVGs, Codicon font or Codicon dependency was found. |
| Application icon | `assets/rode.svg` is the bracketed `[r]` artwork used for RODE's own identity. It does not contain the Visual Studio Code product logo. |
| Text and emoji fallback fonts | egui embeds third-party fonts, including an emoji/icon fallback font. These are separate from RODE's menu drawings and require their upstream notices. |

The drawing code is licensed with RODE. This source review does not establish the historical origin of every shape or decide whether visual similarity makes a particular design derivative. Drawing an icon in Rust, changing its color or resizing it does not by itself remove another work's license obligations. Familiar symbols and similar appearance are not, on their own, proof of either copying or legal clearance.

## Visual Studio Code artwork

Microsoft distinguishes code licensing, artwork licensing and trademarks:

- The [Visual Studio Code source license](https://github.com/microsoft/vscode/blob/main/LICENSE.txt) is MIT. It is not a blanket license for every related asset or brand.
- The [Codicons legal notice](https://github.com/microsoft/vscode-codicons#legal-notices) licenses artwork/content under **Creative Commons Attribution 4.0** and code under MIT. If Codicon artwork is copied or adapted, retain the required credits and notices, link the source and license, and describe modifications. See the [CC BY 4.0 terms](https://creativecommons.org/licenses/by/4.0/).
- The [Visual Studio Code branding guidelines](https://code.visualstudio.com/brand) separately restrict use of its product logo and names. RODE must use its own application identity and must not suggest Microsoft endorsement. Attribution alone does not supply trademark permission.

RODE's native drawing module does not import that artwork, and this review found no Codicon attribution omission. That finding is limited to the inspected source and dependency graph; it is not a legal clearance opinion or a guarantee against claims about similarity. Other brands also have separate policies, such as the [Python Software Foundation's trademark policy](https://www.python.org/psf/trademarks/).

## Font and distribution notices

The interface embeds the unmodified Inter Regular face from the official
[Inter 4.1 release](https://github.com/rsms/inter/releases/tag/v4.1), by Rasmus
Andersson and the Inter Project Authors. The release and extracted files are
SHA-256 pinned in `assets/fonts/manifest.json`; `assets/fonts/Inter-LICENSE.txt`
retains its complete SIL Open Font License 1.1 and copyright notice.
`rode --theme-licenses` prints this notice, and the Debian collector includes it
in `THIRD-PARTY-NOTICES.gz`. Inter replaces only proportional interface text.

Monospace text uses the unmodified JetBrains Mono Regular face from the official
[2.304 release](https://github.com/JetBrains/JetBrainsMono/releases/tag/v2.304),
by the JetBrains Mono Project Authors. Its archive and extracted files are also
SHA-256 pinned in `assets/fonts/manifest.json`; `assets/fonts/JetBrainsMono-OFL.txt`
retains its complete SIL Open Font License 1.1 and copyright notice. These font
notices are embedded in `rode --theme-licenses` and collected for Debian packages.
The original egui monospace and fallback fonts below remain available with their
own terms.

Native text uses unmodified DejaVu Sans and Sans Mono as additional Unicode
fallbacks from the official [2.37 release](https://github.com/dejavu-fonts/dejavu-fonts/releases/tag/version_2_37).
The archive and fonts are pinned in `assets/fonts/manifest.json`.
`assets/fonts/DejaVu-LICENSE.txt` retains the complete upstream terms and notices;
`rode --theme-licenses` embeds them for the Debian notice collector.

Extended mathematical Unicode uses the unmodified full TTF from the official
[Noto Sans Math 3.000 release](https://github.com/notofonts/math/releases/tag/NotoSansMath-v3.000).
The archive and font are pinned in `assets/fonts/manifest.json`;
`NotoSansMath-OFL.txt` retains the complete SIL Open Font License 1.1 notice.
It is included in `rode --theme-licenses` and Debian dependency notices.

Display headings optionally use the unmodified Oxanium Medium face by the
Oxanium Project Authors, from [the pinned upstream revision](https://github.com/googlefonts/oxanium/tree/a8f39e0c71186190027a093e9001459410192d1e).
Its font and complete SIL Open Font License 1.1 notice are pinned in
`assets/fonts/manifest.json`. `rode --theme-licenses` embeds the notice for the
Debian collector. The Neon Dreams frame geometry is drawn natively from the
user's visual references; their logos and character artwork are not bundled.

`vendor/vt100` contains the MIT-licensed `vt100` 0.16.2 parser with RODE's
character-set support patch. Its original license is retained beside the source;
`vendor/vt100/PATCH.md` records the upstream revision and modifications. The shared
workspace path dependency supplies this parser to the editor and host services.
The notice collector includes its license from that local dependency source.

The current [`epaint_default_fonts` dependency](https://github.com/emilk/egui/tree/0.33.3/crates/epaint_default_fonts/fonts) supplies complete notices for:

| Font | Upstream notice |
| --- | --- |
| Hack | `fonts/Hack-Regular.txt`, including MIT and Bitstream Vera notices |
| Noto Emoji | `fonts/OFL.txt`, SIL Open Font License 1.1 |
| Ubuntu Light | `fonts/UFL.txt`, Ubuntu Font Licence 1.0 |
| emoji-icon-font | `fonts/emoji-icon-font-mit-license.txt`, MIT, John Slegers |

The Debian builder collects these files from the exact Cargo dependency source and includes them, unchanged, in `/usr/share/doc/rode/THIRD-PARTY-NOTICES.gz`. It fails if an expected font notice is missing. The package also contains this review as `ARTWORK-LICENSING.md`. RODE's MIT license does not replace those font terms. Standalone binary distributions must also ship the applicable dependency and font notices.

Agent-chat, Markdown and notebook maths use `latex-rust`, whose Rust code is MIT OR Apache-2.0. It embeds STIX Two Math under SIL Open Font License 1.1 and a modified dvips colour table under LPPL 1.3c or later. The notice collector includes its `NOTICE`, complete `fonts/stix-two-math/OFL.txt` and attributed `data/dvipsnames.tsv` alongside the crate licenses. These assets retain their own terms.

The collector covers the workspace's normal/build dependency graph for the build host, including license directories and REUSE copyright headers. Some published crates omit their upstream license files. For these, `packaging/licenses/` keeps unchanged upstream texts, with package versions, immutable source URLs and SHA-256 hashes in its manifest. Snapshots use the crate-recorded upstream revision where available. The SWC entries explicitly record an exception: those source revisions returned HTTP 404, so their complete Apache-2.0 license is pinned to the upstream commit that last changed that file, retaining SWC's attribution and the original crate revisions in the manifest. Packaging verifies the hashes and requires a license text for every collected dependency; an SPDX declaration alone is insufficient. Collection runs offline. When updating dependencies, review any changed or missing notices before updating the snapshots. See [Debian packaging](packaging.md) for the validation command.

PDF rendering and text extraction use [Hayro](https://github.com/LaurenzV/hayro)
and its Rust dependencies under their upstream terms. `hayro-font` embeds
standard PDF substitute fonts with the complete PDFium Authors/Foxit notice in
`assets/LICENSE_FOXIT`; the Debian collector explicitly requires and includes
that notice alongside the crate's MIT/Apache-2.0 texts. Embedded Adobe CMaps
and the CGATS color profile retain their separate asset notices too. No PDFium
native engine is linked or installed. Standalone distributions must retain those notices too.

Bundled web/configuration formatters use dprint's TypeScript, JSON and Markdown libraries plus `markup_fmt`, Malva and Pretty YAML under their upstream MIT terms. Their parser/printing dependencies retain their own licenses, including Apache-2.0 for SWC. The normal dependency notice collector includes these engines and the supplemental upstream texts; no formatter extension or npm package is redistributed.

`rode --syntax-licenses` and `rode --theme-licenses` print the separate acknowledgements for embedded grammars, syntax themes and Inter; they are not a complete dependency/fallback-font license listing.

## Optional Codex runtime

The explicit **Install Codex** action downloads the unmodified native Codex executable and its code-mode/execution helpers from the pinned [OpenAI Codex release](https://github.com/openai/codex/releases/tag/rust-v0.166.0), independently of the VS Code extension. The core editor package contains no Codex executable. The runtime is installed into the user's data directory. Codex's upstream code license is Apache 2.0; RODE's MIT license does not replace it or the terms of its dependencies.

`packaging/codex.json` records the release, architecture-specific main/helper archive and executable sizes and SHA-256 hashes, and the source/hash of each shipped notice snapshot. `packaging/codex-licenses/` preserves upstream LICENSE, NOTICE and third-party texts, including the Ratatui MIT notice referenced by Codex. Complete texts travel with the installed or prepared runtime. Runtime preparation checks these pins; upgrades require reviewing and updating the manifest and notices together. RODE does not modify the executable or reuse VS Code artwork/branding.

The editor embeds the pin and these notice snapshots so user installation works without a source checkout; the installer writes complete verified notices beside the downloaded executable. Native HTTP/TLS and archive handling use Rust dependencies covered by the distribution's dependency notices, with no external downloader or extraction command required.

## Background pictures

The optional background presets retain their own rights status:

- [Pine Trees, right-hand screen](https://commons.wikimedia.org/wiki/File:Hasegawa_Tohaku_-_Pine_Trees_(Sh%C5%8Drin-zu_by%C5%8Dbu)_-_right_hand_screen.jpg),
  Hasegawa Tōhaku, Tokyo National Museum: public-domain painting and faithful
  two-dimensional reproduction, as recorded by Wikimedia Commons (PD-Art).
- [Storm below Mount Fuji](https://www.metmuseum.org/art/collection/search/36492),
  Katsushika Hokusai, The Met, Rogers Fund, 1914, JP11: public-domain artwork,
  released through the museum's [CC0 Open Access programme](https://www.metmuseum.org/hubs/open-access).
- [Time lapse red car light](https://commons.wikimedia.org/wiki/File:Time_lapse_red_car_light_(Unsplash).jpg)
  (preset **Red Road**), Nicholas Ruggeri, 2016, and
  [Urban light trails](https://commons.wikimedia.org/wiki/File:Urban_light_trails_(Unsplash).jpg),
  Verne Ho, 2015: historical CC0 releases recorded by Wikimedia Commons,
  published before Unsplash changed its licence in June 2017. Their inclusion
  relies on those CC0 releases, not the current Unsplash licence.
- **Nightfall Megacity**, **Ashland Relay** and **Blackwater District** are
  original artwork generated for RODE with the built-in OpenAI image generation
  tool, distributed under the repository's MIT licence. The unmodified PNGs and
  exact generation prompts are retained in `assets/backgrounds/`. They are
  identified as AI-generated artwork in the selector and are not credited as
  photographs or third-party CC0 releases.

The [asset notice](../packaging/licenses/backgrounds-NOTICE) records sources,
download URLs or generation prompts, dimensions, sizes and SHA-256 hashes. The
[CC0 legal text](../packaging/licenses/backgrounds-CC0-1.0) is retained separately.
Both are embedded in `rode --theme-licenses` and included by the Debian notice
collector. No creator or museum endorsement is implied. Files retain their
source colours; RODE only scales and crops them for display. The Fuji preset
omits the museum scan's pale paper border in the wallpaper and preview.
Nightfall Megacity is the initial background; presets need no runtime downloads.

## Future artwork changes

Keep the native icon style, record sources for imported or adapted artwork, retain the exact upstream license and required credits, and check trademark conditions separately. Do not trace vendor icons or copy SVG paths into Rust and label them MIT merely because the representation changed. Prefer independently designed generic symbols over product logos. Review both source artwork and published screenshots when replacing an asset with uncertain provenance.

This page records a technical source and notice review. Formal clearance of disputed designs requires qualified legal review.

## SynthWave ’84 theme

The SynthWave ’84 interface, terminal and syntax data adapt
[Robb Owen’s original MIT-licensed theme](https://github.com/robb0wen/synthwave-vscode),
pinned at `ecfa2fe1279f7233663fa3f98a96e6756000567b`. The independent Neon Dreams syntax
adapts the original text glow; its interface uses the dashboard-inspired native
frames described above. No upstream extension code is executed. The unchanged copyright/permission notice is embedded
in `rode --theme-licenses` and included in packaged third-party notices. See
[the source and adaptation record](../themes/syntax/README.md).

## Monokai Pro community edition

The Monokai Pro (CE) interface, terminal and syntax palettes adapt the official
[MIT-licensed community edition for Zed](https://github.com/monokai-pro/zed),
pinned at `7b4ebf709abe9870a3fc9bafc1e80796e5f0e97c`. Its unchanged
copyright/permission notice is embedded in `rode --theme-licenses` and retained
in packaged third-party notices. See the [theme guide](themes.md#monokai-pro-community-edition)
for the native scope mapping and contrast adjustments. The proprietary VS Code
extension, its filters and its icons are not redistributed.

## Additional Monokai variants

The following interface and syntax palettes adapt pinned MIT-licensed sources:

| Theme | Source revision | Complete notice |
| --- | --- | --- |
| Monokai Classic | [Microsoft, `3a1b4ed48dd0c8518f4cbee18e546b51979a71f4`](https://github.com/microsoft/vscode/blob/3a1b4ed48dd0c8518f4cbee18e546b51979a71f4/extensions/theme-monokai/themes/monokai-color-theme.json) | [MIT](../packaging/licenses/monokai-classic-LICENSE-MIT) |
| One Monokai | [Joshua Azemoh, `42444827bc178f289285bb9acc79066ecff18f83`](https://github.com/azemoh/vscode-one-monokai/blob/42444827bc178f289285bb9acc79066ecff18f83/themes/OneMonokai-color-theme.json) | [MIT](../packaging/licenses/one-monokai-LICENSE-MIT) |
| Monokai Vibrant | [Dylan Marsh, `7ce4e6131aa3b0a0ffd354f7c8b1223711115529`](https://github.com/dylantmarsh/monokai-vibrant/blob/7ce4e6131aa3b0a0ffd354f7c8b1223711115529/themes/Monokai%20Vibrant-color-theme.json) | [MIT](../packaging/licenses/monokai-vibrant-LICENSE-MIT) |
| Monokai Dimmed | [Microsoft, `3a1b4ed48dd0c8518f4cbee18e546b51979a71f4`](https://github.com/microsoft/vscode/blob/3a1b4ed48dd0c8518f4cbee18e546b51979a71f4/extensions/theme-monokai-dimmed/themes/dimmed-monokai-color-theme.json) | [MIT](../packaging/licenses/monokai-dimmed-LICENSE-MIT) |

RODE converts scope arrays into comma-separated selectors, removes JSON comments
and trailing commas, composites alpha foregrounds against each editor background,
and lifts foregrounds for readable normal and selected text. Native interface
roles and ANSI slots use the corresponding source colours where supplied;
Vibrant's ANSI colours are derived from its syntax colours. Selection and control
fills are adapted for the shared native widgets. Source foregrounds are retained
unless contrast requires an adjustment.

The imports use RODE's existing parser scopes and italic/underline rendering.
Bold metadata is retained; unsupported strikethrough-only rules, token backgrounds
and VS Code semantic-token overrides are not imported. No upstream extension
code, icons or fonts are bundled. All four unchanged licence notices are
included in `rode --theme-licenses` and packaged third-party notices.

Monokai Classic uses VS Code's implementation of Wimer Hazenberg's original
Monokai scheme. Its package explicitly declares MIT at the same revision. The
editor background remains `#272822`; selection uses opaque `#30312B`. These
syntax foregrounds are adjusted to meet 4.5:1 on both surfaces:

| Source | RODE |
| --- | --- |
| `#88846F` | `#9B9886` |
| `#75715E` | `#9B988A` |
| `#F92672` | `#FB6098` |
| `#F44747` | `#F66B6B` |
| `#6796E6` | `#6998E6` |
| `#B267E6` | `#BD7CE9` |
| `#AE81FFA0` | `#A28EC4` (composited, then lightened) |

Its terminal uses the source ANSI palette, with normal white matched to the
default text and bright black/red lifted for contrast. Native controls use lime
accents, brighter secondary labels and a lighter error pink. Scope order and
supported style metadata are retained.

This licence covers the imported theme implementation. It does not cover the
separate artwork at monokai.com: pages such as
[Release](https://monokai.com/artworks/release/) and
[A Notion is Formed](https://monokai.com/artworks/a-notion-is-formed/) explicitly
reserve all rights. Those images and animations are not included in RODE.

## Optional Claude runtime

The explicit **Install Claude Code** action downloads the pinned upstream native
ACP adapter and adjacent Claude Code executable. RODE packages carry only the
release metadata and notice snapshots under `packaging/claude-licenses/`.
The adapter is Apache-2.0; Claude Code has separate Anthropic terms. See
[agent setup](agent-setup.md#claude-code) for provenance, installation
paths and authentication. The verified runtime carries both LICENSE and NOTICE.
