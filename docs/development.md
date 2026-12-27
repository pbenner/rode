# Development

Start here to build RODE, run the usual checks and find the code you need.
The [draft project principles](../.specify/memory/constitution.md) and
[behavior baseline](behavior.md) record proposed rules and existing behavior to
review when changing the application.
The [architecture guide](architecture.md) explains ownership and design decisions;
the [validation reference](validation.md) covers specialist fixtures, CI reports
and troubleshooting.

## Set up

From the repository root, install [mise](mise.md#developing-rode-with-mise) and
activate the pinned tools:

```sh
mise trust
mise install --locked
python3 scripts/validate.py --preflight
```

Mise manages developer tooling. Native builds also need the operating-system
libraries listed in `scripts/ci-deps.sh`; that installer is intended for disposable
CI runners. Install appropriate dependencies separately on your workstation.
Preflight reports available tools and capabilities without installing or testing them.

Build and launch the editor:

```sh
cargo build --locked --profile ci --bins
./target/ci/rode
```

For a source installation with a verified static SSH helper, use
`cargo xtask install`. See [packaging](packaging.md) for installation and platform
requirements.

## Everyday checks

| Command | What it checks |
| --- | --- |
| `mise run test` | Ordinary workspace Rust tests with private fixtures |
| `mise run check` | Formatting, lint, harness/package regressions, Rust API docs and ordinary Rust tests |
| `scripts/uvx.sh --from mkdocs==1.6.1 mkdocs build --strict` | Published documentation and its links |
| `python3 scripts/validate.py` | Fresh build, lint, Rust/doctests and every fast/extended integration/UI suite |

The full validation command requires the installed tools and host capabilities
in the [validation reference](validation.md#installed-tools). It installs nothing.
Missing required capabilities fail their owning suite; optional omissions are
reported separately from exercised coverage.

For a focused Rust test, pass Cargo arguments through the isolated runner:

```sh
python3 scripts/rust_tests.py --locked --profile ci -p rode --lib app::documents
python3 scripts/rust_tests.py --locked --profile ci --test sessions
```

Extra arguments replace the runner's default Cargo selection. A filtered pass
does not establish that the full suite passes. Set `RODE_TEST_RUFF` to an installed
Ruff executable when running real formatter checks outside mise.

For a freshly built UI suite on its own private display:

```sh
python3 scripts/validate.py --phases build ui --suite workspace
```

See [native UI and SSH checks](validation.md#native-ui-and-ssh) for focused scripts
and helper overrides. Automated input must run on an owned headless display.

## Code and documentation

Run `python3 scripts/rust_format.py` to format workspace Rust code, or add
`--check` to verify it. This includes every workspace package and preserves
vendored dependencies in their upstream formatting.

Use the [source map](architecture.md#source-map) to locate a domain owner.
Preserve captured host/policy, source versions and cleanup acknowledgements when
changing behavior. Put tests beside the owning module or in the corresponding
service integration suite.

Build browsable API documentation, including internal contracts:

```sh
RUSTDOCFLAGS="-D warnings" cargo doc --locked --profile ci --workspace --no-deps --document-private-items --open
```

The desktop entry point is `target/doc/rode/index.html`; linked crate pages cover
the headless services and extension API. Public API documentation is checked in
CI. Module comments explain local invariants and design tradeoffs.

To preview the user documentation:

```sh
scripts/uvx.sh --from mkdocs==1.6.1 mkdocs serve
```

The preview is at `http://127.0.0.1:8000/rode/`; generated output goes to
`target/site/`. `scripts/docs_hook.py` exports shared theme/example assets and
rewrites repository-relative links. A file outside `docs/` needs that export or a
suitable source link to work on the published site.

Write guides around the reader's task, supported controls and current defaults.
Keep low-level contracts beside code and specialist commands in the validation
reference. The [README tour instructions](validation.md#readme-tour) cover
regenerating screenshots and video after visible design changes.

## Spec Kit workflow

The constitution and baseline prepare for
[Spec Kit's existing-project workflow](https://github.github.io/spec-kit/how-to/existing-projects.html).
Installing the CLI does not install project skills. Register the Codex integration
with `.venv/bin/specify integration install codex --integration-options="--skills"`,
then refresh RODE's Skills menu with Codex or Local selected. Skills live in
`.agents/skills/`; their shared scripts and templates live in `.specify/`.

For a change delivered with Spec Kit:

1. Define one bounded change in `spec.md`, using the active feature template:
   prioritized, independently testable user scenarios, acceptance criteria,
   requirements, edge cases and measurable outcomes. Reference affected baseline
   IDs and clarify uncertain intent; avoid deriving requirements solely from code.
2. Put technical decisions in `plan.md`, check the applicable constitutional
   principles before research and after design, and derive `tasks.md`. Analyze
   consistency before implementing, then use convergence checks and the relevant
   tests to establish completion.
3. Update the enduring guides, baseline, architecture rationale and tests before
   retiring completed delivery artifacts under the constitution's proposed
   [retention convention](https://github.github.io/spec-kit/how-to/persisting-specs.html#constitution-only).

The baseline remains ordinary project documentation. It does not need the feature
template's user stories and success criteria for the entire existing application.

## Formatting hooks

With uv installed, enable the repository hooks once per clone:

```sh
scripts/uvx.sh pre-commit@4.7.0 install
scripts/uvx.sh pre-commit@4.7.0 run --all-files
```

The hooks run Ruff fixes and formatting using the pinned version. Review and
stage their edits before committing. `mise run check` performs read-only
formatting checks as part of its broader validation.

## Before committing

- Review the diff for unrelated files, obsolete paths and duplicated logic.
- Run the checks appropriate to the change, including the affected feature's
  integration/UI cases. For documentation-only changes, build MkDocs strictly and
  check links; build Rust docs when API comments change.
- Update the user guide and design rationale where behavior or ownership changed.
- Update covered contracts and their evidence in the [behavior baseline](behavior.md).
- Keep `Cargo.lock` tracked. Leave binaries, generated documentation, credentials
  and local preferences outside the commit.

Full validation writes logs and a coverage report under
`target/ci-results/validation-*/`. Inspect omissions as well as pass counts. CI
failures print a `CI FAILURE:` summary; the [report guide](validation.md#reading-failures-and-coverage)
explains the retained logs and diagnostic artifacts.

Before a release, use the [release checklist](release.md), including package and
platform validation. Local fixtures do not establish compatibility with every
cluster, GPU or desktop environment.
