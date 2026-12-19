# SynthWave ’84 source

The embedded `synthwave84.json` adapts all 88 TextMate token rules from
[Robb Owen’s SynthWave ’84](https://github.com/robb0wen/synthwave-vscode),
revision `ecfa2fe1279f7233663fa3f98a96e6756000567b`.

Source: `themes/synthwave-color-theme.json`. The source’s trailing JSON comma
is removed, scope arrays become comma-separated selectors, three-digit colors
expand to six digits, and alpha foreground colors are composited against the
original `#262335` editor background. The leading dot in the upstream Elixir
`punctuation.binary.elixir` selector is corrected. The original bold metadata
is retained; the current native text renderer applies italic/underline styles.
The unstyled syntax foreground is the upstream `#b6b1b1` used by its token rules.

Readability adjustments retain the scope selectors and raise four foregrounds
to at least 4.5:1 over the editor, selection and Neon Dreams gradient:

| Upstream | RODE | Role |
| --- | --- | --- |
| `#848bbd` | `#8F96C3` | Comments and Python docstrings |
| `#999598` | `#9B979A` | Block quotes |
| `#dd5500` | `#E57D3B` | Inherited classes, CSS pseudo-selectors and links |
| `#fe4450` | `#FE656E` | Types, language variables and other red tokens |

Neon Dreams uses the adjusted red as its white-core substitution key. Its pink
core changes from `#f92aad` to `#FA5ABF` for the same contrast floor; halo hues and
geometry remain unchanged.

The interface/terminal colors in `../synthwave84.json` come from the same source.
Unset upstream ANSI black/white slots use the matching surfaces/foreground.
Bright ANSI red alone is lifted by one step per green/blue channel to meet the
existing bright-terminal contrast floor. The independent Neon Dreams syntax
and native `src/theme/glow.rs` adapt the color substitutions and text shadows in
`src/js/theme_template.js`. Halos use the existing font atlas; they do not install
or execute the upstream extension. The `../synthwave84-neon.json` interface now
uses the user's dashboard references: dark panels, stepped pink frames, cyan
active controls and yellow display headings. Its default code remains sharp;
independent syntax selection controls the optional text glow.

Copyright (c) 2019 Robb Owen. MIT license; unchanged full text:
[`packaging/licenses/synthwave84-LICENSE-MIT`](../../packaging/licenses/synthwave84-LICENSE-MIT).
The executable’s `--theme-licenses` output includes that notice, and Debian
packaging includes it through the existing embedded-theme notice collector.
