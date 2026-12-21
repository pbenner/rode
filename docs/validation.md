# Validation reference

Use [Development](development.md) for the everyday workflow. This reference helps
you choose specialist checks, prepare fixtures and interpret failures. The
executable suite inventory lives in `scripts/ci.py`; fixture contracts live beside
the harness and owning tests.

## Choose a run

```sh
python3 scripts/validate.py --preflight
python3 scripts/validate.py
python3 scripts/validate.py --phases build ui --suite documents
```

Preflight reports prerequisites only. The full command builds the checkout, runs
lint and harness regressions, ordinary Rust tests and doctests, then every fast
and extended suite. Release packaging and optional upstream downloads are separate.
It installs nothing.

`--suite` selects UI suites; `--phases` selects validation phases. Omitting
`build` deliberately uses existing artifacts and does not prove they match the
source. `--jobs N` controls concurrency; cases within a UI suite remain serial.
Failures stay failures even when later cases succeed.

## Installed tools

Use the pinned toolchain from `rust-toolchain.toml` and developer tools from
`mise.toml`. `scripts/ci-deps.sh` lists OS dependencies by suite; it uses sudo and
is intended for disposable runners. Install workstation dependencies separately.

| Feature | Tools or fixture overrides |
| --- | --- |
| Native UI | Xvfb, xauth, x11-utils, ImageMagick, libXtst, X11 keyboard and Mesa runtime libraries; xclip for clipboard cases |
| SSH fixtures | OpenSSH server/client tools and Python 3; fresh fixture keys/configuration are created automatically |
| Static helper | `cargo xtask build-helper`; Linux C headers/compiler and a musl target toolchain |
| Python notebooks | `RODE_TEST_JUPYTER` points to Python with `jupyter_client`, `ipykernel` and Matplotlib |
| Python debugger | `RODE_TEST_DEBUGPY` points to Python with debugpy; notebook Python may supply it |
| Native debugger | `RODE_TEST_LLDB` points to `lldb-dap`; C/C++/Rust compilers must be available |
| Formatters and mise | `RODE_TEST_RUFF`, `RODE_TEST_PRETTIER`, `RODE_TEST_MISE`; Go/gofmt, clang-format and shfmt for their real-tool cases |
| Marp | `RODE_TEST_MARP` selects the CLI and `RODE_TEST_MARP_BROWSER` its installed browser |
| LaTeX | latexmk, pdfLaTeX and a usable format; optional `RODE_TEST_TEXMF` / `RODE_TEST_TEXFORMATS` select test trees |
| Kerberos | MIT Kerberos KDC/admin/client tools and OpenSSH server for `scripts/test-kerberos.py` |
| Mounted shares/encryption | SSHFS or gocryptfs, fusermount and usable `/dev/fuse` plus mount permissions |
| Real Codex protocol | `RODE_TEST_CODEX` points to a complete supported runtime; see [agent compatibility](#real-agent-compatibility) |

Bundled PDF, PowerPoint, Word and spreadsheet readers need no external viewer. Bundled web
formatters need no Node/npm; installed-tool tests still exercise configured
formatter precedence. See the relevant user guide for application prerequisites.

## Rust tests and private fixtures

```sh
python3 scripts/rust_tests.py
python3 scripts/rust_tests.py --locked --profile ci -p rode --lib navigation
python3 scripts/rust_tests.py --locked --profile ci --test sessions --test runtimes
```

The default runner collects Cargo's ordinary workspace invocations and runs them
with separate private HOME, XDG, temporary, session and vault directories. Explicit
tool overrides remain available; the developer's active virtual environment is
removed from fixture command lookup. Extra arguments replace the default Cargo
selection. `--runner PATH` executes a prebuilt test binary in the same isolation.

Independent binaries run concurrently, up to four by default and bounded by CPU
affinity. `RODE_TEST_JOBS=1` selects serial execution; `RUST_TEST_THREADS` explicitly
controls libtest threads. To reproduce a small runner, use
`RODE_TEST_JOBS=2 RUST_TEST_THREADS=1`. Keep readiness markers independent of
libtest stdout, which can include a test-name prefix in single-thread runs.

`RODE_TEST_TMPDIR` selects the fixture parent; otherwise Python's normal temporary
directory selection applies. It must exist, be writable and remain short enough
for nested Unix sockets. Invalid explicit overrides fail rather than falling back.
Fixtures replacing HOME create it with private permissions; do not change the
process-wide umask inside parallel Rust tests.

Agent protocol, history and background-controller tests share their provider
setup in `tests/support/agent.rs`. Keep its provider match exhaustive when adding
a backend. Direct stdio peers do not perform inference; native managed-agent
fixtures start the deterministic HTTP peer under the real model-runtime service
and release it through ordinary attachment and dependency leases. They need no
account, model download or GPU. Keep startup failures, advertised model choices,
reattachment and final-agent cleanup covered alongside successful prompts.

When changing provider setup, run all three suites with both serial and parallel
libtest execution. Preserve each run's result; a later pass does not erase a
failure:

```sh
RUST_TEST_THREADS=1 python3 scripts/rust_tests.py --locked --profile ci -p rode \
  --test agents --test history --test background_agents --no-fail-fast
RUST_TEST_THREADS=4 python3 scripts/rust_tests.py --locked --profile ci -p rode \
  --test agents --test history --test background_agents --no-fail-fast
```

Native-host cases need a matching `RODE_HOST_HELPER`. Full validation publishes a
stripped private helper snapshot automatically. For standalone work, build with
`cargo xtask build-helper` and select its reported path. Unstripped debug binaries
can exceed the deployment size limit; do not strip Cargo's original in place.
`RODE_TEST_SESSION_HELPER` and `RODE_SESSION_HELPER` select service fixtures.

## Native UI and SSH

Prefer a fresh build with the selected suite:

```sh
python3 scripts/validate.py --phases build ui --suite workspace
python3 scripts/validate.py --phases build ui --suite ssh
```

For an individual script against prepared artifacts:

```sh
RODE_TEST_BINARY="$PWD/target/ci/rode" \
RODE_TEST_SESSION_HELPER="$PWD/target/ci/rode-sessiond-test" \
RODE_SESSION_HELPER="$PWD/target/ci/rode-sessiond-test" \
RODE_HOST_HELPER="$PWD/target/ci/rode-sessiond-test" \
python3 scripts/ui_display.py -- python3 scripts/test-pdf-ui.py
```

The `rode-sessiond-test` snapshot is produced by full validation's build phase.
The display launcher removes inherited desktop routes, selects Mesa software
rendering and stops only its owned display. For the DPI fixture use
`--screen 3000x2000x24` before `--`. Never direct automated input at the user's
desktop or substitute a visible Xephyr window when headless setup fails.

The private SSH wrapper creates a loopback daemon, fresh credentials and isolated
host storage without modifying the user's SSH files. With prepared editor/helper
artifacts, run a focused transport case or a UI-only command:

```sh
RODE_SSH_TEST_FILTER=interactive_slurm bash scripts/test-ssh.sh
RODE_SSH_RUN_TRANSPORT=0 python3 scripts/ui_display.py -- \
  bash scripts/test-ssh.sh python3 scripts/test-transfers-ui.py
```

The first command includes transport tests; the second runs only its supplied
command. Remote viewer subgroups in `scripts/ci.py` select their own script flags.
Use those groups when checking several related remote cases. Missing SSH PTY
permissions and optional installed tools are reported separately from native
service PTY coverage.

## CI coverage

| Tier | Suites and purpose |
| --- | --- |
| Fast | Lint/build/Rust tests, plus `workspace`, `agents`, `terminals`, `ssh` integration/UI jobs |
| Extended | `tools`, `documents`, `remote`, `runtimes`, `sandbox`, `landlock` |
| Release | Optimized packages and extracted-package validation; see [release checklist](release.md) |

Fast checks run on every PR and main push. Extended checks run on main, nightly,
full manual runs and relevant PR changes. Shared source/harness changes select
all extended jobs; the **full-ci** PR label forces that tier. A full manual run
also selects release packaging. The required **linux** aggregate checks fast and
selected extended jobs; skipped required coverage is a failure.

Each top-level UI suite gets its own display and private fixtures. Tests within
it remain sequential. `runtimes` enables real Jupyter/debugger tools; `sandbox`
and `landlock` require actual enforcement of their respective backend. Optional
coverage in an ordinary run cannot substitute for these lanes.

Inspect the current inventory with `python3 scripts/ci.py list`. CI selection and
aggregation are tested by `scripts/test-ci.py`; do not maintain a second suite
manifest in documentation.

## Reading failures and coverage

Full validation writes a fresh `target/ci-results/validation-*/` directory with
`summary.json`, command logs and native UI artifacts. The report records selected
phases, tools/capabilities, source identity and binary hashes. Changing source or
artifacts during a run invalidates its comparison evidence. Prebuilt binary hashes
identify what ran without proving how it was built.

A failed command prints a `CI FAILURE:` headline, the failing target and a bounded
panic/traceback excerpt before buffered startup output. The complete log and a
neighboring command-context JSON retain the invocation, deadline and allowed
fixture settings. On timeout, `*-processes.json` records the owned process tree.
Read the child failure, not only the aggregate job status.

For GitHub build failures, download **ci-build** and inspect
`commands/rust-tests.log` and the individual `rust-tests/` logs. Extended runtime
artifacts use **ci-extended-runtimes**. Other jobs upload their corresponding
artifacts; UI outputs may be under `ui/<script>/` after relocation. Failure
collectors retain layout/log diagnostics even when screenshot capture fails.

A command marked `passed-with-skips` did not exercise every optional feature.
Required missing capabilities fail; ordinary optional omissions and libtest's
ignored tests remain distinct. Raw test totals alone do not describe coverage.
Tests are not automatically retried.

### Investigating intermittent failures

```sh
python3 scripts/validate.py --phases build ui --suite reliability --repeat 3
python3 scripts/validate.py --phases build ui --suite reliability --repeat 3 --stress
```

Equivalent mise tasks are `test-repeat` and `test-stress`. Stress varies paths,
umasks and GUI scheduling. Each attempt has fresh fixtures and retained results;
a later pass cannot erase a failure. Compare only unchanged source/artifacts/tools.
A few successful repetitions do not establish a long-term failure rate.

## Feature checks

Use the isolated Rust runner with the Cargo selections below. Native scripts
require the display/SSH setup above. Choose the owning CI suite for complete
local/remote and capability-required coverage.

| Change | Rust selection | Native script or owning suite |
| --- | --- | --- |
| Document/input lifecycle | `--lib app::documents`, `--lib app::transitions`, `--lib app::lifecycle` | `test-layout-ui.py`, `test-project-ui.py`, `test-workspace-ui.py` |
| Keyboard routing | `--lib navigation`, `--lib keyboard` | `test-navigation-ui.py`, `test-shortcut-styles-ui.py`, `test-keyboard-controls-ui.py` |
| File saves/preferences | `--test files --test persistence --test concurrency` | `test-multiprocess-ui.py`, `test-file-browser-ui.py` |
| Agent controls/history | `--test agents --test background_agents --test history --test prompt_history` | `agents` suite |
| Terminals and allocations | `--test sessions --test slurm` | `test-sessions-ui.py`, `test-slurm-ui.py` |
| Notebook output/kernels | `--test notebooks --test runtimes`; library tests in `rode-runtime-core` and `rode-session` | `test-notebooks-ui.py`, `test-slurm-notebooks-ui.py` |
| Debugger | `--test debugger --test runtimes` | `test-debugger-ui.py`, `runtimes` suite |
| Images, HTML, paged documents and workbooks | `--test images --test pdf --test spreadsheets`, `--lib pdf`, `--lib html` | `test-images-ui.py`, `test-pdf-ui.py`, `test-pptx-ui.py`, `test-docx-ui.py`, `test-spreadsheets-ui.py`, `test-html-ui.py` |
| Markdown/math | `--lib markdown`, `--lib math` | `test-markdown-ui.py`, `test-agent-markdown-ui.py` |
| Language tools | `--test languages --test project` | `test-languages-ui.py`, `tools` suite |
| LaTeX/Marp | `--test latex --test marp` | `test-latex-ui.py`, `test-marp-ui.py` |
| Themes and scaling | `--test themes`, `--lib theme`, `--lib interface_scale` | `test-syntax-themes-ui.py`, `test-terminal-colors-ui.py`, `test-scale-ui.py` |
| File manager | `--lib transfers`, `--test transfers` | `test-transfers-ui.py` inside the SSH wrapper |
| Shares and encrypted projects | `--test vaults`, `--lib vaults`, `--lib project_bookmarks` | `test-shared-folders-ui.py`, `test-vaults-ui.py` |
| Extension contracts/panels | `--test extensions`; `-p rode-extension-api --lib` | `test-extension-panels-ui.py`, `test-extension-charts-ui.py` |
| Process ownership | `-p rode-runtime-core --lib process`, `-p rode-host-core --lib command::` | `test-desktop-lifetime-ui.py`, service/SSH integration suites |

The agent, SSH, document and remote document lanes provision a checksum-verified
Chrome for Testing with `scripts/html_test_browser.py`. Its fixture-only launcher
disables the browser sandbox for CI hosts without user namespaces; production previews
keep Chromium's sandbox enabled. Set `RODE_HTML_BROWSER` when running HTML UI
tests locally. Missing-runtime editing is tested independently of browser availability.

Exact test names and assertions belong in the test sources. Preserve focused
coverage for stale results, cancellation and acknowledged cleanup when refactoring
an owner. Deterministic peers establish protocol behavior without requiring a
model account; they do not establish subjective quality or site compatibility.

### Sandbox, SSH and mount coverage

Run `sandbox` and `landlock` through full validation on capable Linux hosts.
For focused tests, `RODE_TEST_REQUIRE_SANDBOX=1` and
`RODE_TEST_REQUIRE_LANDLOCK=1` make unavailable enforcement fatal. Full validation
assigns requirement flags per suite, keeping deliberate unavailable-backend tests
able to exercise visible Normal-mode fallback.

`scripts/test-ssh.sh` covers direct/ProxyJump transport and the explicit OpenSSH
backend. `RODE_SSH_TEST_NO_PYTHON=1` exercises general native operations without a
remote interpreter. `scripts/test-kerberos.py` owns a private test realm for the
Kerberos cases. These fixtures need no production account.

FUSE availability and mount-namespace inspection permissions are separate
requirements. Encrypted-project checks must report a refused lock truthfully;
fixture cleanup cannot turn an unverified lock into success. Shared-folder CI
requires usable FUSE, while other hosts report optional omissions. Neither fake
scheduler tests nor parser fixtures establish behavior on real Slurm/GPU hardware.

### Real agent compatibility

For an installed complete Codex runtime, without a model or account:

```sh
RODE_TEST_CODEX=/absolute/path/to/codex \
python3 scripts/rust_tests.py --locked --profile ci --test codex -- --nocapture
```

The test uses an isolated Codex home and loopback Responses fixture. It covers
streamed turns, replay, style context and real shell tool execution. Prepare the
pinned runtime explicitly with `python3 scripts/bundle-codex.py` if needed; that
step downloads upstream artifacts. Keep required adjacent helper executables.
Real model inference and third-party ACP installations remain separate checks.

## Harness rules

When adding a fixture, reuse `scripts/ui_fixture.py`, `scripts/ui_harness.py` and
`scripts/fixture_support.py` rather than another setup/cleanup implementation.

- Use named controls and stable document/cell identities. Wait for actual focus,
  complete values and backend/file effects. Native input receipts confirm delivery,
  not completion. Do not retry activating input or substitute fixed delays.
- Read complete newline-terminated protocol records. Publish file readiness markers
  atomically; existence before a write finishes is not an acknowledgement.
- UI snapshots and input receipts wake on file-change notifications. Keep bounded
  fallback checks for hosts without notifications. Hold delayed fixture work with
  `scripts/fixture_events.py` release gates or `tests/support/gate.rs` until the
  observer confirms the state under test, rather than guessing a work duration.
- Keep private fixture directories and explicit tool overrides. Test under varied
  umasks without weakening production ownership/permission checks.
- Bind helpers, jobs and SSH masters to their exact fixture identities. Cleanup
  must stop and reap owned processes, including retained jobs outside the GUI's
  process group, without hiding the original failure.
- Exercise launchers through pipes, PTYs and affected SSH paths. Check actual argv,
  literal arguments, stdin and cancellation against the [launch contract](architecture.md#compact-process-arguments).
- Keep screenshots and probes observational. A failed screenshot must not prevent
  saving logs/state, and fixture probes must not repair broken application behavior.
- Keep behavior checks independent of appearance defaults. Pixel checks use
  `NativeUI.pixels()` with named control bounds and the observed DPI. After an
  action, use `NativeUI.wait_pixels()` to await expected painted content: layout
  snapshots and input receipts precede GPU presentation. Palette and
  outline comparisons explicitly select their theme and opaque fills; asset color
  expectations use `theme_color()` rather than copied RGB values. Fresh-start and
  transparency checks retain the real defaults. Timing samples and deliberately
  stalled peers may use measured intervals; ordinary input uses acknowledgements.
- Poll only for an observable condition and stop immediately when it arrives.
  Input receipts replace pacing sleeps; backpressure tests acknowledge blocked
  I/O, and lock tests observe inode access. Keep real-time intervals for deliberate
  fault injection or testing time itself (expiry, leases, shutdown or idle RPCs), and
  explain which boundary the interval must cross. Informational CPU samples do
  not belong in ordinary smoke tests; use the manual performance checks below.

Harness regressions are `scripts/test-ci.py`, `scripts/test-validation.py`,
`scripts/test-rust-tests.py`, `scripts/test-fixture-support.py`,
`scripts/test-ssh-fixture.py` and the `test-ui-*.py` checks. Run affected harness
checks before relying on changed test infrastructure.

## Performance checks

Ignored manual profiles include `source_frame_profile`, `hex_frame_profile` and
`debugger_frame_profile`. Run the relevant library test with `--ignored --nocapture`
and compare identical profiles, fonts, viewports and machines. These measure
CPU-side work, not end-to-end display or SSH latency. Keep machine-specific
timings out of pass/fail assertions.

## README tour

Build the release editor/helper first. Provide the UI/SSH dependencies and
`RODE_TEST_JUPYTER` with Matplotlib, then capture on a private display:

```sh
cargo build --locked --release --bins
RODE_TEST_BINARY="$PWD/target/release/rode" \
RODE_SESSION_HELPER="$PWD/target/release/rode-sessiond" \
RODE_TEST_JUPYTER=/absolute/path/to/python \
RODE_SSH_RUN_TRANSPORT=0 \
python3 scripts/ui_display.py -- \
  bash scripts/test-ssh.sh python3 scripts/capture-readme-tour.py
python3 scripts/build-readme-tour.py target/readme-demo/captures
```

Encoding needs FFmpeg with libx264/drawtext and DejaVu Sans. Scene order and captions
live in `scripts/readme_tour.py`. Captures are native screens from a disposable
project; the agent is a labelled deterministic peer and Slurm uses a fake scheduler.
SSH scenes require the requested sandbox. On a restricted host, explicitly pass
`--sandbox-backend none` to the capture script and retain the Normal-mode caption.
Never capture personal chats, credentials or private projects.

The recorder also shows the missing-runtime Install control without activating
it, Monokai Classic and Monokai Pro (CE), and four of the bundled background
pictures. Background scenes use the real selector and wait for its decoded
preview and saved selection; pane opacity is set to 85% through the UI. Credits
remain in each picture's caption. Keep the README duration and scene description
in sync with the freshly encoded assets, not merely with edits to the recorder.
The 880-pixel GIF preview has a 2 MiB limit, including the picture scenes; the
full-resolution MP4 and poster retain independent image quality.

The capture manifest records source/artifact identities and frame hashes; encoding
rejects incomplete or mixed captures. Review all frames and the resulting
`assets/rode-tour.gif`, MP4 and poster PNG at README size. Check links, duration,
dimensions and codec. Keep raw captures under ignored `target/`; re-encoding them
needs no application rebuild.
