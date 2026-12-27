# RODE Constitution

**Status:** review draft, not yet ratified. `TODO(RATIFICATION_DATE)` remains
until this initial constitution is adopted.

These principles summarize existing project rules. They guide changes to RODE;
they do not turn every observed implementation detail into a requirement.
The behavior baseline records existing behavior and its evidence.

## Core Principles

### I. Protect unsaved work

Preserve edits through handled failures, view replacement and host transitions.
A save acknowledges its submitted snapshot; newer edits remain unsaved. Close, project
change and exit guards must account for current edits and pending acknowledgements.
Conflicting writes must preserve the losing buffer and existing disk contents.

### II. Preserve execution authority

Capture the host, project and access policy before dispatching work. Remote paths
must not become local paths after disconnect. An operation that fails inside an
active sandbox must not retry outside it. Report requested and actual sandbox
states distinctly; explicit execution-mode choices belong to their own workload.

### III. Keep ownership and lifetime explicit

Views present work; host services own retained jobs. Moving or hiding a view must
not restart its work. Persistence, attached consumers and explicit termination
determine lifetime. Retain ownership until saves, shutdowns and mount cleanup are
acknowledged, including after a failure or a view closes.

### IV. Reuse existing boundaries

Keep blocking I/O off the UI thread. Reuse the shared host implementations,
domain controllers, layout components and versioned extension protocols. Admit
replies against their captured context and document versions before changing
state. Remove superseded paths when replacing an implementation.

### V. Verify observable behavior

Choose tests for the changed behavior and the boundaries it crosses, including
local/SSH, execution policy, document format and lifetime where relevant. Use
readiness or state feedback rather than fixed settling delays. Timeouts bound
failure; they are not synchronization. Report exercised, skipped and unavailable
coverage separately. A focused pass is not a full-suite result.

### VI. Keep documentation small and evidence-backed

Maintain user behavior in guides and the baseline, architecture rationale in the
architecture guide and owning modules, and test commands in the validation
reference. Link these sources rather than copy them. Record disagreements between
code, tests and documentation; resolve intent before promoting uncertain behavior
to a contract.

## Delivery artifacts

Feature specifications describe bounded intended changes, including acceptance
criteria and compatibility requirements. The baseline and existing code/tests
provide context, not a replacement for deciding that intent.

This draft proposes constitution-only retention for Spec Kit delivery artifacts.
Use feature specifications, plans and tasks during delivery and review. Before
retiring them, preserve enduring requirements, decisions and verification in the
guides, baseline, architecture documentation and tests; retain the delivery
artifacts with the associated change review. This is a project convention, not a
Spec Kit requirement.

## Governance

Once ratified, these principles govern feature plans and implementation reviews.
Check applicable principles before planning research and after design; resolve
conflicts in the design or propose an explicit amendment before implementation.

Amend through a reviewed repository change that explains the reason and impact,
updates affected guidance, and records the version and amendment date. Use major
versions for incompatible rule changes, minor versions for new or materially
expanded principles, and patch versions for clarifications. Feature-specific
requirements belong in feature specifications, not new constitutional rules.

The canonical source is `.specify/memory/constitution.md`; the documentation site
publishes the same text as Project principles. This file alone does not install
Spec Kit or establish compatibility with its agent integrations.

See the [behavior baseline](../../docs/behavior.md),
[source architecture](../../docs/architecture.md) and
[validation reference](../../docs/validation.md).

**Version**: 0.1.0 | **Ratified**: TODO(RATIFICATION_DATE) | **Last Amended**: 2026-12-27
