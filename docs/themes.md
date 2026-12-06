# Themes

Choose **View → Color theme**, the footer's **Theme: …** menu, or **Theme: …** in
the command palette. Changes apply immediately and are saved on the desktop.
New installations start with **Atelier Dark**; existing saved and CLI choices win.
Menus list built-in and custom themes alphabetically by name, ignoring case.

## Built-in themes

| Theme | CLI ID | Appearance |
| --- | --- | --- |
| Monokai Pro (CE) | `monokai-pro` | Warm charcoal surfaces, yellow interface accents, pink keywords, green functions, yellow strings and violet constants |
| One Monokai | `one-monokai` | One Dark's blue-grey surfaces with blue controls, coral keywords, sage functions and warm strings |
| Monokai Vibrant | `monokai-vibrant` | Deep charcoal surfaces, lime controls and functions, vivid red keywords, yellow strings and italic styling |
| Monokai Dimmed | `monokai-dimmed` | Neutral charcoal surfaces, orange controls, muted violet keywords, olive strings and blue numbers |
| Samurai | `samurai` | Obsidian-gray surfaces, silver-steel controls, gold interface details and silver-gray samurai illustrations |
| Sumi-e Light | `sumie-light` | Warm washi-paper surfaces, deep ink text, vermilion accents and an original pine-and-crane ink illustration |
| Sumi-e Dark | `sumie-dark` | Neutral sumi-black surfaces, paper-white text, restrained gold accents and pale ink illustrations |
| SynthWave ’84 | `synthwave84` | Upstream purple surfaces, pink variables, cyan functions, yellow keywords and orange strings |
| SynthWave ’84 — Neon Dreams | `synthwave84-neon` | SynthWave’s optional bright token cores, native glyph halos, pink-to-cyan tab/activity accents and subtle editor gradient |
| Atelier Dark | `atelier-dark` | Neutral graphite surfaces, mint accents, crisp white text and distinct semantic syntax; the initial default |
| Atelier Light | `atelier-light` | Soft-white surfaces, deep sage-green accents, deep ink text and a complete light terminal palette |
| Phosphor | `phosphor` | Original charcoal and soft green |
| Carbon | `carbon` | Near-black surfaces, neutral panels, amber accents and teal keywords |
| Carbon Edge | `carbon-edge` | Carbon’s interface, syntax and terminal colours with amber cut-corner frames and static glow |
| Code Dark | `code-dark` | Neutral charcoal, light gray text and blue accents; inspired by VS Code's classic dark theme |
| Matrix | `matrix` | Deep green-black, bright green controls, mint functions and pale green types |
| Amber | `amber` | Retro amber terminal, warm black surfaces, gold syntax, sage strings |
| Ice | `ice` | Midnight navy, cyan controls, blue types and mint functions |
| Neon | `neon` | Dark plum, magenta controls and keywords, cyan types, violet functions |
| Afterglow | `afterglow` | Charcoal-violet panels, magenta cut-corner frames and static glow, cyan selections, cream headings and rose labels |
| Knight Rider | `knight-rider` | Near-black cockpit panels, red cut-corner frames and static glow, silver text, amber types and warm-white functions |
| Hologram | `hologram` | Midnight navy, luminous cyan double-line frames with clipped corners and segmented rails, ice-blue text and soft gold numbers |
| Telemetry | `telemetry` | Near-black instrument panels, turquoise corner brackets and hatched edge accents, mint text and green-cyan syntax |
| Studio | `studio` | Graphite surfaces, soft white text, blue-violet accents, rounded controls and tabs, coordinated typography and spacing |
| Studio Neutral | `studio-neutral` | Studio’s rounded styling with neutral charcoal surfaces, silver accents, sage strings and sand keywords |
| Studio Hacker | `studio-hacker` | Studio’s rounded styling with green-black surfaces, fresh green accents, mint text and green terminal prompts |

Interface themes include matching syntax and terminal palettes. Select **Follow
UI theme** under **View → Syntax highlighting** for the complete matching look,
or choose an independent [syntax theme](syntax-themes.md). Changing appearance
does not restart shells or alter documents.

With **Follow UI theme**, code colours are checked at 4.5:1 contrast against the
matching editor background, selected text background and any editor gradient.
The checks cover comments and syntax in Rust, Python, JavaScript, C, HTML, CSS,
JSON, YAML, TOML, shell, SQL, Markdown and diffs. Line numbers and secondary
interface text also meet 4.5:1. Independently mixing syntax and interface themes
retains the selected colours; those arbitrary combinations are not contrast-corrected.

All presets include their fonts and assets: Inter for interface labels and
JetBrains Mono for source/terminal text, with no font installation or downloads.
[Interface scale and text size](editing.md#interface-and-text-size) remain separate
controls.

## Monokai Pro community edition

Choose **Monokai Pro (CE)** and **Follow UI theme** for matching interface,
code and terminal colours, or select its syntax palette independently. From
the command line:

```sh
rode . --theme monokai-pro --syntax-theme ui
```

This native adaptation uses the default dark palette from the official
[Monokai Pro community edition for Zed](https://github.com/monokai-pro/zed),
revision `7b4ebf709abe9870a3fc9bafc1e80796e5f0e97c`. Its semantic token roles
are mapped to RODE's existing syntax scopes, including italic comments,
types, functions, escapes, tags and attributes. It does not install the VS Code
extension or include its paid filters or icon pack.

The editor keeps the upstream `#2D2A2E` background and six accent colours.
RODE uses that background for terminals too, with brighter ANSI grey. Secondary
labels, comments, punctuation, line numbers and control outlines are lifted
for readability; selection and active fills are opaque native colours, and
the error indicator is a lighter pink. These adaptations preserve RODE's
existing text, control and selection contrast requirements.

Copyright © 2025 Monokai. The complete [MIT licence](../packaging/licenses/monokai-pro-ce-LICENSE-MIT)
is included in `rode --theme-licenses` and packaged third-party notices.

## More Monokai variants

**One Monokai**, **Monokai Vibrant** and **Monokai Dimmed** each include a native
interface, terminal palette and independent syntax choice. Select one under
**View → Color theme**, then **Follow UI theme** under **Syntax highlighting**,
or mix its syntax with another interface. For example:

```sh
rode . --theme one-monokai --syntax-theme ui
rode . --theme monokai-vibrant --syntax-theme ui
rode . --theme monokai-dimmed --syntax-theme ui
```

These variants adapt their upstream TextMate scope rules. Their editor background
and characteristic colour families are retained; faint foregrounds and control
boundaries are lifted and selection fills adjusted to meet RODE's contrast
requirements. Vibrant's terminal colours are derived from its syntax palette
because its source does not specify ANSI colours. One Monokai and Dimmed adapt
their supplied terminal palettes. The built-in **Monokai** syntax choice continues
to use Monokai Extended independently of these presets.

See [source revisions, licences and adaptation details](licensing.md#additional-monokai-variants).

## Window transparency

Use **View → Window transparency**, or the same submenu in the footer's theme
menu. **Menus and popups** controls dropdowns, context menus, tooltips and floating
dialogs. **Background opacity** controls native window surfaces independently.
Both start at **100%** (opaque); try **85%** for a subtle effect. The choices are
saved across theme changes and apply to the main window and detached editor/tool
windows. **Restore opaque backgrounds** resets both controls.

Text, icons, input fields and document images retain their colors. Nested panels
can appear denser than the editor background. Translucent menus work over RODE's
content even with opaque native windows. Seeing through native windows to the
desktop needs support from your window compositor; RODE does not add background
blur.

## Gallery

### Atelier

Atelier Dark and Light pair restrained mint/sage accents with graphite or soft-white
surfaces. They share the same control layout and provide coordinated terminal colors.

| Atelier Dark | Atelier Light |
| --- | --- |
| ![Atelier Dark editor](../assets/atelier-dark.png) | ![Atelier Light editor](../assets/atelier-light.png) |

### Samurai

Samurai uses obsidian-gray surfaces, silver-steel accents and silver-gray artwork:
a warrior in the editor, kabuto in Explorer and a castle on Welcome.

![Samurai editor with silver-gray artwork](../assets/samurai-editor.png)

### Sumi-e

Sumi-e Light uses warm paper and vermilion; Dark uses neutral ink/charcoal with
paper-white text and restrained gold. Pine/crane, bamboo/bird and plum-blossom
illustrations share the palette with native brush icons.

![Sumi-e Light editor](../assets/sumie-expanded-light.png)

Artwork uses spare space and can disappear where content needs it. Source artwork
keeps its viewport-based size while scrolling; selection does not remove it.
Custom variants can disable artwork and brush icons independently.

### SynthWave ’84

SynthWave adapts Robb Owen's original purple/pink/cyan palette. **Neon Dreams**
adds static native glyph halos and gradient accents. Faint source colours and
the pink neon text are lifted to remain readable over selections and the editor
gradient. It approximates the original VS Code effects rather than reproducing
its renderer pixel for pixel.
See [source/adaptation notes](../themes/syntax/README.md) and [licensing](licensing.md).
Both palettes can also be selected independently for syntax.

## Terminal colors

Open **View → Terminal colors…** or **Terminal: Colors and contrast**. Adjust the
foreground/background and 16 ANSI swatches; overrides are saved per interface
theme. **Reset to theme defaults** removes that theme's custom choices.

**Minimum text contrast** defaults to **4.5:1** in non-Monokai presets. Monokai Pro
(CE), One Monokai, Monokai Vibrant and Monokai Dimmed retain **1:1** (off).
Saved user overrides take precedence; use **Reset to theme defaults** to apply
the current defaults. Correction affects rendered text, including RGB/256-color
text, while preserving backgrounds and graphics. Some midtone
backgrounds cannot meet a requested ratio; the renderer uses the most readable
black/white foreground available.

These choices apply immediately to local, SSH, debugger and retained terminal
views. Shell configuration and session output stay unchanged; each attached
window uses its own theme. For bold ANSI prompt swatches, see
[Bash prompts](terminals.md#bash-prompts-and-colors).

## Custom themes

Put JSON definitions in `${XDG_CONFIG_HOME:-~/.config}/rode/themes/` and restart
RODE to load them. They inherit a built-in base and can override colors, native
frame treatment, component metrics, artwork and icons. See the
[theme format and examples](../themes/README.md) for the schema.

For an illustrated variant, `"artwork": "none"` removes illustrations and
`"icons": "outline"` restores standard icons. These settings are independent.
Definitions cannot load executable theme code or arbitrary illustration URLs.
An unavailable/invalid selected theme produces a warning and falls back to
Atelier Dark.

Use the IDs above from the command line, for example:

```sh
rode . --theme samurai --syntax-theme ui
rode . --theme atelier-light
```

[Configuration](configuration.md) explains preference paths and multiple-window
behavior. The separate [syntax-theme reference](syntax-themes.md) covers custom
source scope colors.
