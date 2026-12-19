# Syntax highlighting themes

Choose **View → Syntax highlighting**, or open **Ctrl+Shift+P** and search for **Syntax theme:**. The bottom-right **Theme: …** menu also has a **Syntax highlighting** submenu; its tooltip shows the current syntax choice.

**Follow UI theme** stays first; built-in and custom syntax themes follow in alphabetical order by name, ignoring case.

Syntax themes control source-code colors and styles independently of the [interface/terminal palette](themes.md). For example, combine Carbon's near-black interface with Dracula's code colors. Switching the interface theme keeps the chosen syntax theme. Editor backgrounds, selections, the cursor, UI controls, and terminal colors continue to use the interface palette.

| Syntax theme | ID | Appearance |
| --- | --- | --- |
| Follow UI theme | `ui` | Matching syntax colors from the selected interface theme; the default |
| Monokai Classic | `monokai-classic` | Classic pink keywords, lime functions, cyan types, yellow strings and violet constants, with brighter comments and selected text |
| Monokai Pro (CE) | `monokai-pro` | Pink keywords, green functions, cyan types, yellow strings, violet constants and italic grey comments |
| One Monokai | `one-monokai` | Coral keywords, sage functions, cyan types, warm strings and purple constants |
| Monokai Vibrant | `monokai-vibrant` | Vivid red keywords, lime functions, yellow strings, pink constants and italic styling |
| Monokai Dimmed | `monokai-dimmed` | Subdued violet keywords, orange functions, olive strings and blue numbers |
| SynthWave ’84 | `synthwave84` | Complete original scope rules, pink variables, cyan functions, yellow keywords and orange strings |
| SynthWave ’84 — Neon Dreams | `synthwave84-neon` | The same rules with bright token cores and native editor halos |
| Dracula | `dracula` | Pink keywords, purple constants, green functions, yellow strings |
| Catppuccin Mocha | `catppuccin-mocha` | Soft multicolor pastel tokens |
| Nord | `nord` | Restrained cool blue, cyan, and green |
| Monokai | `monokai` | Bright pink, lime, orange, and cyan |
| One Half Dark | `one-half-dark` | Balanced blue, purple, red, and green |

![Independent syntax palettes with the same Carbon interface](../assets/syntax-themes.png)

These presets use parser scope rules rather than only broad token categories. Monokai Pro (CE) maps the upstream semantic colours to native scopes; the other imported palettes keep detailed scope rules, adapted to the native renderer where needed. This permits language-specific distinctions such as parameters, decorators, escapes, tags, attributes, and interpolation where the grammar and selected theme define them. Italics and underlines are rendered separately. The independently selected SynthWave Neon Dreams syntax adds halos in source and notebook editors; following the Neon Dreams interface uses sharp text by default. Styling uses the existing monospace font; token backgrounds do not replace the interface background.

Selections apply immediately to open text tabs and are saved without exiting. The independent `syntax_theme` key is stored alongside `color_theme` in `${XDG_DATA_HOME:-~/.local/share}/rode/app.ron`. Multiple windows merge the two preferences independently. There is no theme watcher, download, indexing, or background service.

```sh
rode . --theme carbon --syntax-theme dracula
rode . --theme neon --syntax-theme catppuccin-mocha
```

`--syntax-theme` overrides the saved syntax choice for startup. Choose **Follow UI theme** to return to each interface palette's matching colors, including the existing custom UI theme's `syntax` overrides.

## Custom syntax themes

Place UTF-8 JSON files in `${XDG_CONFIG_HOME:-~/.config}/rode/syntax-themes/` and restart RODE. This directory is separate from the existing `themes/` directory for interface/terminal palettes.

For example, `detailed.json`:

```json
{
  "name": "Detailed Dracula",
  "base": "dracula",
  "foreground": "#e0e0e0",
  "rules": [
    {
      "scope": "source.rust comment.line.double-slash.rust",
      "foreground": "#9988aa",
      "font_style": "italic"
    },
    {
      "scope": "source.rust entity.name.function",
      "foreground": "#88ffcc",
      "font_style": "underline"
    },
    {
      "scope": "source.python entity.name.function",
      "foreground": "#ff88cc",
      "font_style": "normal"
    },
    {
      "scope": "constant.character.escape, punctuation.section.interpolation",
      "foreground": "#ffcc66"
    }
  ]
}
```

Select **Syntax theme: Detailed Dracula** in the palette, or use `--syntax-theme custom:detailed`. Custom IDs derive from filenames, independently of their display names and any interface theme with the same filename.

- `name`: required, 1–64 printable characters.
- `base`: an independent built-in ID from the table, except `ui`; defaults to `dracula`. Custom themes do not inherit other custom files.
- `foreground`: optional default source-text color, as opaque `#RRGGBB`.
- `rules`: up to 256 scope rules. Each needs a `scope` and at least one of `foreground` or `font_style`.
- `scope`: a syntect/TextMate-style selector, up to 512 bytes. Commas express alternatives, spaces match parent scopes, and ` - ` excludes scopes. Use sufficiently specific selectors to override more-specific inherited rules; later equally-specific rules win. Scope names depend on the language grammar.
- `font_style`: `normal`, `italic`, `underline`, or `italic underline`. Omitting it retains inherited styles; specifying it replaces the style flags for matching tokens.

Files are limited to 128 KiB each, 32 custom syntax themes, and a startup scan of at most 1,025 directory entries. Malformed/oversized definitions are reported and skipped while built-ins remain available. An unavailable stored selection falls back to **Follow UI theme**, with a visible warning.

Presets come from the embedded [two-face/bat theme collection](https://docs.rs/two-face/latest/two_face/theme/) and the [pinned upstream theme sources](licensing.md). `rode --theme-licenses` prints their bundled acknowledgements. Syntax colors use parser scopes; they do not add semantic analysis or language servers.
