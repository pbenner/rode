# Built-in response styles

These UTF-8 files are compiled into the agent core. Codex receives the chosen
tone through its native `developerInstructions` conversation configuration when
starting or restoring a chat. RODE reads the resolved Codex custom instructions
first and merges them with its confined-tool guidance and the tone, preserving
existing instructions. It leaves Codex's base instructions and global settings
files alone. Codex keeps these settings fixed while the chat is loaded, so a tone
change applies to the next new or restored chat, without restarting active work.

Claude Code receives native `outputStyle` settings through its ACP adapter. A
temporary, styles-only plugin supplies the compiled-in presets on the project
host, inside the existing sandbox. Each definition sets
`keep-coding-instructions: true`; RODE selects Claude's full coding prompt for
explicit tones so that flag takes effect. Default inherits existing Claude
settings. No user or project settings files are changed. As with Codex, a tone
selection applies when a new or saved chat opens, without interrupting live work.

Other ACP agents receive a separate user-text block on each applicable turn.
RODE does not yet negotiate their optional session `systemPrompt` capability.
These prompts do not configure operating modes or tool permissions. User
messages and attachments remain separate from native conversation instructions.

Each prompt applies to follow-ups as well. A reminder scoped only to "this turn"
would expire even while the selected personality remains active.

Each personality has one current prompt: `default.txt` resets the agent's tone,
`lamb.txt` supplies the Lamb voice, and `panne.txt` supplies the Panne voice. Edit
these files directly during pre-release development; no version numbers or
historical snapshots are kept. Replay recognizes generated style envelopes
independently of their wording and preserves quoted blocks and assistant replies.

The Lamb description is a compact, original interpretation of Apple's
[character description](https://www.apple.com/tv-pr/originals/slow-horses/) and
[NPR's interview with creator Mick Herron](https://www.gpb.org/news/2023/11/29/gary-oldman-had-free-rein-in-spy-thriller-slow-horses-now-back-for-season-3).
It supplies speech traits rather than assuming the model knows the character.
Examples are original style illustrations, not quotations or results to claim.

Default leaves a fresh chat's configured tone alone. After a styled or restored
chat, its reset prompt is configured on Codex resume or sent to other ACP agents.
Claude's native style setting follows the current selection on reopen.
Backend instructions and model behavior can still limit the requested voice;
delivery is not a guarantee of compliance.

Deterministic tests check instruction roles, resets and history hygiene. They do not
measure whether a model's generated reply is sufficiently sardonic. Assess that
separately with real replies, including short final answers and follow-ups.
