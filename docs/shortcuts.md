# Keyboard shortcuts

Use this reference for the built-in Standard, Emacs and Vim keymaps. The
[editing guide](editing.md) covers everyday file and workspace operations.
Bindings shown are defaults; custom bindings and native terminal/form controls
can take precedence.

## Common shortcuts

| Shortcut | Action |
| --- | --- |
| Ctrl+Shift+P | Command palette |
| Ctrl+P | Browse/open a file |
| Ctrl+Shift+O | Open project folder on the current host |
| Ctrl+N | New file |
| Ctrl+S | Save |
| Ctrl+Shift+S | Save As |
| Ctrl+W | Close tab |
| Ctrl+PageUp / PageDown | Previous / next tab |
| Ctrl+Shift+Tab / Ctrl+Tab | Previous / next tab |
| Ctrl+B | Toggle explorer |
| Ctrl+F | Find / replace |
| Alt+Z | Toggle word wrap |
| Ctrl+Shift+R | Toggle Markdown preview, or Marp slides for detected decks |
| Ctrl+Shift+G | Git source control |
| Ctrl+Shift+M | Problems |
| Ctrl+Shift+A | Agent chat |
| Ctrl+Shift+X | Manage extensions |
| Enter in agent chat | Send message, or queue a follow-up while the agent is working |
| Shift+Enter in agent chat | Insert a newline |
| Up / Down at the start of agent input | Recall older / newer messages in the current conversation; Down past the newest restores your unsent draft |
| Shift+Alt+F | Format document |
| F5 / Shift+F5 | [Start/continue debugging / stop or detach](debugger.md) |
| F6 / F9 | Pause debugger / toggle source breakpoint |
| F10 / F11 / Shift+F11 | Step over / into / out |
| F11 with a PDF/PPTX/DOCX/spreadsheet editor pane focused / Escape in fullscreen | Toggle document fullscreen / exit fullscreen |
| Ctrl+~ / Ctrl+` | Toggle tools sidebar, restoring its last selected tab |
| Ctrl+Shift+T | Toggle / focus terminal |
| Ctrl+Plus / Minus | Editor/terminal font size, or image zoom when the image canvas has focus |
| Ctrl+0 | Reset interface scale to 100% (outside the terminal) |

Use Command for editor shortcuts on macOS; Control+Tab tab cycling remains
available. In a terminal, ordinary editing/control keys go to the shell.

## Standard source editing

| Shortcut | Action |
| --- | --- |
| Ctrl+] / Ctrl+[ | Indent / outdent the current line or selected lines |
| Tab / Shift+Tab | Indent selected lines / outdent; Tab without a selection inserts indentation to the next stop |
| Ctrl+/ | Toggle line comments for the current line or selected lines |
| Ctrl+L | Select the whole line; repeat to extend to following lines |
| Ctrl+Shift+D | Duplicate the current line or selected lines |
| Ctrl+Shift+K | Delete the current line or selected lines |
| Ctrl+Enter / Ctrl+Shift+Enter | Insert an indented line below / above without splitting the current line |
| Ctrl+Z / Ctrl+Shift+Z or Ctrl+Y | Undo / redo |

Indentation follows the document, with a four-space fallback (tabs for new Go
files/Makefiles). A selection ending at the start of a line excludes that line.
Supported line comments use the detected language; formats without a supported
line-comment prefix leave the buffer unchanged with a notice. Each block edit
is one native undo step.

## Pane and control navigation

| Style | Source editing | Pane/file command prefix |
| --- | --- | --- |
| Standard (default) | Existing editor shortcuts | `Ctrl+Space` |
| Emacs | Control-key movement, mark, kill/yank and search | `Ctrl+X` |
| Vim | Normal, insert and visual modes | `Ctrl+W` |

Press the style's prefix, release it, then use an action key. Terminals and
dialogs use Ctrl+Space in every style to preserve their native editing keys.
The Standard actions below follow Ctrl+Space; Escape cancels and the sequence
expires after five seconds.

| After the leader | Action |
| --- | --- |
| `a` / `g` | Show keyboard hints / find a visible control |
| `h` / `j` / `k` / `l`, or arrows | Focus a visible pane left / below / above / right |
| `Tab` / `Shift+Tab` | Next / previous visible pane |
| `e` / `f` / `t` / `p` | Focus editor / explorer / terminal / project tools |
| `u` | Focus the application menu; use Enter and Tab to operate controls |
| `Shift+H` / `Shift+L` | Shrink / grow the explorer or detached tools window |
| `Shift+J` / `Shift+K` | Shrink / grow the detached tools window height |
| `m` | Maximize / restore the focused pane |
| `q` | Hide the focused side pane; terminal jobs keep running |
| `n` / `[` / `]` | New / previous / next terminal view |
| `s` | Toggle the active native terminal's persistence |
| `o` / `r` / `c` | Open file / open project folder / command palette |
| `/` | Edit navigation bindings and view existing editor shortcuts |

Hint codes focus controls; they do not activate them. Enter/Space then uses
the focused control normally. Control search uses Up/Down, Enter and Escape and
searches rendered controls in the current window/modal, not unloaded tree entries.

Tab strips/toolbars use one Tab stop; Left/Right moves within them and Enter/Space
selects. Shift+F10 opens an item's context menu. Explorer uses arrows, Home/End,
PageUp/PageDown, Enter and filename-prefix typing over its loaded rows.

## Emacs style

| Key | Action |
| --- | --- |
| `Ctrl+A` / `Ctrl+E` | Start / end of line |
| `Ctrl+B` / `Ctrl+F`, `Ctrl+P` / `Ctrl+N` | Previous / next character, previous / next line |
| `Ctrl+Space` | Toggle mark; subsequent movement extends the selection |
| `Ctrl+G` | Cancel mark and selection |
| `Ctrl+D` / `Ctrl+H` | Delete forward / backward |
| `Ctrl+K` / `Ctrl+W` | Kill to line end (or its newline), kill selected region |
| `Ctrl+Y` | Yank the last killed text, including across source tabs |
| `Ctrl+/` | Undo |
| `Ctrl+S` | Open RODE's find bar; Enter selects a match |
| `Ctrl+X`, `Ctrl+F` / `Ctrl+S` / `Ctrl+W` | Open file / save / Save As |
| `Ctrl+X`, `o` / `k` / `b` / `Shift+B` | Next pane / close document / next document / previous document |
| `Ctrl+X`, `e` / `f` / `t` / `p` / `x` / `/` | Editor / explorer / terminal / tools / command palette / bindings |

Release the prefix before the next key; Ctrl+X Ctrl+S also works with Ctrl
held. Killed text uses the clipboard and a bounded last-kill buffer shared across
source tabs.

## Vim style

Source tabs start in NORMAL mode. Use `i` to enter Insert, or Escape / Ctrl+[ to
return to Normal.

| Key | Action |
| --- | --- |
| `h/j/k/l`, arrows | Character / line movement |
| `w/b/e` | Next word / previous word / end of word |
| `0`, `^`, `$`, `gg`, `G` | Line start, first non-space, line end, document start/end |
| Counts such as `3w`, `2dd`, `d2w` | Repeat a motion or operator, up to 999 |
| `i/a/I/A`, `o/O` | Insert before/after cursor, at line start/end, or on a new line below/above |
| `v` / `Shift+V` | Character / line visual selection; movement extends it |
| `d/c/y` plus a motion; `dd/cc/yy` | Delete / change / yank a range or line; also work on visual selections |
| `x/X/s`, `D/C/Y` | Delete forward/backward, substitute, delete/change to line end, yank line |
| `p/P` | Paste the last yanked/killed text after/before the cursor or line |
| `u` / `Ctrl+R` | Undo / redo |
| `/`, `n`, `Shift+N` | Open find, next match, previous match |
| `:w`, `:q`, `:e`, `:help`, then Enter | Save, guarded document close, open file, keyboard settings |
| `Ctrl+W`, `h/j/k/l` / `w` / `o` / `q` | Directional focus / next pane / maximize-restore / hide side pane |
| `Ctrl+W`, `e/f/t/p` | Editor / explorer / terminal / tools |

These presets implement core commands using the same source buffer and undo
history. Full editor emulation, Vim text objects/macros/named registers/block
selection and extended Ex commands are not implemented.

## Change bindings

Open **View → Keyboard shortcuts…**, or use leader `/`. Select a style and edit its
leader/action fields, then **Apply bindings** (**Ctrl+Enter**). Palette commands
**Keyboard style: Standard / Emacs / Vim** apply a style immediately.

Fields accept `Leader+h`, direct chords such as `Ctrl+Shift+Left`, or up to four
comma-separated alternatives. Blank disables an action. Invalid/duplicate bindings
leave the active configuration intact. **Restore preset bindings** fills the form;
Apply activates it. Each style retains its own saved bindings.

Direct bindings run before preset editing keys and fixed editor shortcuts; choose
them carefully. Window-manager grabs still take priority. Existing custom bindings
can leave newly introduced defaults unassigned; use the dialog to resolve them.
Other running processes load saved changes on their next launch.
