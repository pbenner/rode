# RODE Teamtype provider

This independently replaceable MIT-licensed executable integrates the separately
installed [Teamtype](https://github.com/teamtype/teamtype) engine with RODE.
It uses the documented editor protocol and does not contain or link Teamtype
source code. Teamtype's own licence remains separate.

The provider ships with normal RODE source installs and Debian packages. Enable
**Teamtype** in Extensions, then open the **Collaboration** project tool. On SSH,
both `rode-teamtype` and `teamtype` must be installed on the project host.

See [the user guide](../../docs/collaboration.md) for sharing terminals,
connection controls, automatic disk synchronisation, undo boundaries and limits.

`--manifest` emits installation metadata. `--stdio` handles one explicit
project-tool command. `--client` serves persistent bounded JSON-line requests,
starting `teamtype client` under its inherited project policy. Teamtype's
Content-Length framing stays inside this adapter.

The first request is JSON-RPC `initialize` with `params.settings`. The adapter
acknowledges `result.auto_save = true`. Normal `open`, `close`, `edit` and
`cursor` messages follow Teamtype's protocol. An additional `checkpoint` request
returns the exact on-host UTF-8 contents and SHA-256 digest of an already opened
file. Canonical-path checks reject project escapes. Teamtype errors and EOF are
reported through `provider.error`; stderr remains bounded diagnostics in RODE.

```sh
cargo build --locked -p rode-teamtype
cargo test --locked -p rode-teamtype
cargo clippy --locked -p rode-teamtype --all-targets -- -D warnings
```
