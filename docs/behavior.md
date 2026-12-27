# Behavior baseline

**Status:** review draft · **Reviewed:** 2026-12-27 · **Implementation:**
[`b56a196`](https://github.com/pbenner/rode/tree/b56a196)

This baseline records existing behavior and candidate compatibility contracts for
saves, hosts, sandboxing and retained work. It supports the next bounded change;
it is not a Spec Kit feature specification or approval of every observed behavior.
Feature specifications define intended changes and their acceptance criteria,
referencing the relevant contract IDs here. The guides describe individual
features and controls, the
[draft project principles](../.specify/memory/constitution.md) propose shared rules,
and the [architecture guide](architecture.md) identifies implementation owners.

**Covered** means supporting source and regression tests were found; it establishes
neither product intent nor coverage of every host, backend or deployment. Source
links point to the current tree; the revision above identifies the implementation
reviewed here. Keep contract IDs stable when updating their wording and evidence.

## Documents and saves

| ID | Contract | Status and regression evidence |
| --- | --- | --- |
| SAV-1 | Browsing can replace a clean preview. Editing or explicitly keeping it retains the document, including its unsaved source. A superseded read cannot replace the latest selection. | Covered: [preview ownership](https://github.com/pbenner/rode/blob/main/src/app/documents/opening.rs), [reply admission](https://github.com/pbenner/rode/blob/main/src/app/editor_operations.rs). |
| SAV-2 | Saves check the read revision and publish atomically. A conflict or failed save keeps the buffer; Save As refuses an existing unrelated destination. An acknowledgement preserves edits received after submission. | Covered: [local/helper file parity](https://github.com/pbenner/rode/blob/main/tests/files.rs), `save_acknowledgement_keeps_edits_typed_during_save` in [application tests](https://github.com/pbenner/rode/blob/main/src/app/tests.rs). |
| SAV-3 | Closing a document, changing project or quitting accounts for unsaved work across editor windows and pending saves. A failed save cancels the waiting transition; a discard decision applies only to the versions it covered. | Covered: [transition guards](https://github.com/pbenner/rode/blob/main/src/app/transitions/tests.rs), [exit acknowledgements](https://github.com/pbenner/rode/blob/main/src/app/lifecycle.rs). |
| SAV-4 | `.ipynb` saves include source and accepted outputs under normal dirty-state and conflict protection. Text-notebook saves preserve their provider's source format; an unavailable provider must not replace it with internal notebook JSON. | Covered: [notebook protected saves](https://github.com/pbenner/rode/blob/main/scripts/test-notebooks-ui.py), [codec failure and retry](https://github.com/pbenner/rode/blob/main/scripts/test-notebook-formats-ui.py), each with local/SSH cases. |
| SAV-5 | File failures identify the operation, path and captured host while retaining the original error. Obsolete replies cannot replace current documents or the disconnect notice. | Covered: [worker error and lifetime regressions](https://github.com/pbenner/rode/blob/main/src/app/workers/tests.rs). |
| SAV-6 | Crash recovery restores the last completed, permitted checkpoint as unbound drafts. It does not reconnect hosts or write original paths. Encrypted-project data, binary buffers and chat attachments are excluded. | Covered: [recovery projection and exclusions](https://github.com/pbenner/rode/blob/main/src/app/documents/crash.rs), [durable checkpoint ownership](https://github.com/pbenner/rode/blob/main/src/app/crash_recovery/store.rs). |

See [editing](editing.md#files-tabs-and-saves),
[concurrent saves](configuration.md#editing-the-same-document) and
[recovery exclusions](configuration.md#crash-recovery). Cooperating RODE
writers coordinate their changes; unrelated applications retain their own locking
rules, so external-change detection remains best effort.

## Hosts and access policy

| ID | Contract | Status and regression evidence |
| --- | --- | --- |
| HOST-1 | Work uses the host and policy captured at dispatch. A failed remote request does not execute locally. Late replies from a replaced workspace cannot mutate the current one. | Covered: [captured execution](https://github.com/pbenner/rode/blob/main/src/app/execution.rs), [worker admission](https://github.com/pbenner/rode/blob/main/src/app/workers/tests.rs), [SSH policy tests](https://github.com/pbenner/rode/blob/main/tests/ssh_roundtrip/policy.rs). |
| HOST-2 | Explicit SSH disconnect closes file tabs after the normal guards. Unexpected loss retains disconnected buffers and edits, removing their writable bindings. A matching local pathname does not authorize a save; Save As or an explicit reconnect establishes the destination. | Covered: [connection regressions](https://github.com/pbenner/rode/blob/main/src/app/connections.rs), `transport_loss_preserves_dirty_remote_buffers_and_invalidates_host_work` in [application tests](https://github.com/pbenner/rode/blob/main/src/app/tests.rs). |
| POL-1 | The actual prepared policy governs project operations. Failed operations in an active sandbox cannot fall back outside it. A failed initial policy probe can expose the documented Normal/unavailable state; that state must be visible. A notebook explicitly selecting Sandboxed requires an active sandbox. | Covered: [filesystem/network enforcement](https://github.com/pbenner/rode/blob/main/tests/sandbox.rs), [Landlock](https://github.com/pbenner/rode/blob/main/tests/landlock.rs), [notebook execution-mode regressions](https://github.com/pbenner/rode/blob/main/src/app/notebook_view/tests.rs). |

See [disconnect/reconnect](remote.md#disconnect-and-reconnect) and
[sandboxing](sandbox.md). A workload's explicit Outside sandbox choice does not
change the policy for other project operations. Reattached jobs keep their
original authority.

## Retained work

| ID | Contract | Status and regression evidence |
| --- | --- | --- |
| RUN-1 | A native terminal stays alive while a view remains attached. Persist can change without restarting its shell. After the last view leaves, Persist on retains it; Persist off stops it. End stops the shared session for all views. | Covered: `persistence_changes_in_place_and_nonpersistent_sessions_end_only_after_the_last_view` and `ending_one_native_terminal_does_not_end_another` in [session tests](https://github.com/pbenner/rode/blob/main/tests/sessions.rs). |
| RUN-2 | Notebook reparse/reload retains execution target, mode and persistence; explicit kernelspec edits can change the selected kernel. Restart waits for the old kernel's shutdown acknowledgement; failed shutdown keeps replacement blocked and remains actionable. Kernel persistence controls whether detached computation continues. | Covered: [kernel ownership](https://github.com/pbenner/rode/blob/main/src/app/notebook_view/session.rs), [source/view replacement](https://github.com/pbenner/rode/blob/main/src/app/notebook_view/tests.rs), [runtime reattachment](https://github.com/pbenner/rode/blob/main/tests/runtimes.rs). |
| RUN-3 | A RODE-owned Slurm allocation stays active while an allocation view or live consumer retains it, including consumers from other projects/windows on that host. Keep after disconnect retains an unused allocation; completed output does not. Stopping a consumer ends its step; explicit allocation cancellation or scheduler expiry can end the allocation and all its steps. | Covered: `allocations_follow_live_kernels_instead_of_retained_output_or_persistence` in [runtime tests](https://github.com/pbenner/rode/blob/main/tests/runtimes.rs), [terminal/allocation ownership](https://github.com/pbenner/rode/blob/main/tests/sessions.rs), [Slurm UI](https://github.com/pbenner/rode/blob/main/scripts/test-slurm-ui.py). |

See [terminal lifetime](terminals.md#closing-rode),
[notebook persistence](notebooks.md#keep-and-reattach-a-kernel) and
[Slurm release](slurm.md#counts-and-release). Automatic allocation release applies
to RODE-owned reservations. Cancellation of an external job requires explicit
confirmation and [current ownership checks](https://github.com/pbenner/rode/blob/main/tests/slurm.rs).
Host termination, node reboot and scheduler/site policies can still end retained work.

## Verification map

Use the [validation reference](validation.md) for commands, prerequisites and
omissions. The executable suite inventory in
[`scripts/ci.py`](https://github.com/pbenner/rode/blob/main/scripts/ci.py) is
authoritative; the table below helps select it for a change.

| Changed boundary | Relevant checks |
| --- | --- |
| Shared file reads, saves or errors | Ordinary Rust tests; `workspace`, `documents` and `runtimes` UI suites for affected formats, including notebook codecs. |
| Host selection or disconnect | Ordinary Rust tests; `workspace` and `ssh`; also `runtimes` when kernel/session ownership is affected. |
| Sandbox policy or launch | Ordinary Rust tests; `sandbox`, `landlock` and `ssh`; affected notebook/terminal execution-mode cases. |
| Terminal, kernel or allocation lifetime | Ordinary Rust tests; `terminals` and `runtimes`, whose remote cases exercise SSH. |

For relevant paths, consider local/SSH, sandboxed/normal, clean/dirty/in-flight,
and attached/detached/reconnected states. Report the cases actually exercised;
do not infer UI coverage from a Rust-only pass or retain an old test result as
proof for newly changed behavior.

## Open verification scope

- Fixture coverage does not establish compatibility with every real Slurm
  cluster, GPU setup, network filesystem, FUSE mount or site logout policy. Use
  the target environment to establish those claims. Linux is the validated
  desktop platform.

When evidence disagrees, record the affected ID, source/test evidence and pending
decision here. Resolve intent before changing the contract or adapting tests to
an observed implementation. Extend this baseline when work reaches another
boundary; keep UI instructions and implementation detail in their existing homes.
