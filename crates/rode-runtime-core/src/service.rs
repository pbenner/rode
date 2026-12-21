//! Captured runtime identities, commands and bounded reattachment state.
use crate::{debugger, notebook};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
pub mod outputs;
/// Inclusive process-line allowance for atomic source queues in either direction.
/// Large output uses smaller packets; the command side still accepts Run All queues.
pub const ATTACHMENT_LINE_LIMIT: usize = 16 * 1024 * 1024;
static NEXT_OUTPUT: AtomicU64 = AtomicU64::new(1);

/// Type of host-owned computation.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Managed model server with a private host-side relay.
    Inference,
    /// Stateful Jupyter kernel.
    Notebook,
    /// Installed DAP debugger.
    Debugger,
}
/// Immutable launch context, resolved on the selected project host.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Spec {
    /// Saved source digests captured by the debugger's creating desktop.
    #[serde(default)]
    pub sources: BTreeMap<String, String>,
    /// Random native identity.
    pub id: String,
    /// User-visible name.
    pub name: String,
    /// Original canonical project root.
    pub root: String,
    /// Original sandbox fingerprint.
    pub policy: String,
    /// Actual sandbox label.
    pub mode: String,
    /// Document path for notebook discovery; no source file is modified.
    pub document: String,
    /// Installed executable and literal arguments, including the compute launcher.
    pub argv: Vec<String>,
    /// Enforcing project-host sandbox prefix.
    pub prefix: Vec<String>,
    /// Caller environment, independent of the first service client.
    pub env: BTreeMap<String, String>,
    /// Selected Python interpreter identity.
    pub python: String,
    /// Replace `argv[0]` with the selected interpreter on the host.
    pub python_program: bool,
    /// Keep running without a controlling desktop.
    pub persistent: bool,
    /// Captured Slurm target, if any, for discovery and reattachment.
    pub target: Option<crate::slurm::Target>,
    /// Controller-specific initialization and launch metadata.
    pub start: Start,
}
impl Spec {
    /// Check the command before a host resolves `argv[0]` or the service reserves a
    /// controller. Arguments stay literal; empty commands and NULs are invalid.
    pub fn validate_command(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.argv.is_empty()
                && !self.argv[0].is_empty()
                && self.argv.len() <= 256
                && self.argv.iter().all(|v| !v.contains('\0'))
                && self.argv.iter().map(String::len).sum::<usize>() <= 256 * 1024,
            "Runtime command is empty, invalid or exceeds its limit"
        );
        anyhow::ensure!(
            self.prefix.len() <= 256
                && self
                    .prefix
                    .first()
                    .is_none_or(|program| !program.is_empty())
                && self.prefix.iter().all(|v| !v.contains('\0'))
                && self.prefix.iter().map(String::len).sum::<usize>() <= 64 * 1024,
            "Runtime sandbox command is invalid or exceeds its limit"
        );
        Ok(())
    }
}
/// Initial controller configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Start {
    /// Start a managed inference engine through the native compute helper.
    Inference {
        /// Explicit executable, model and token capacities.
        profile: crate::inference::Profile,
        /// Original preset destination, retained for later editing. Older clients omit it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<crate::inference::ProfileScope>,
    },
    /// Start an installed Jupyter kernel.
    Notebook {
        /// Installed kernelspec.
        name: String,
    },
    /// Start one debugger coordinator.
    Debugger {
        /// Adapter/program configuration.
        launch: Box<debugger::Start>,
        /// Initial breakpoints and watches.
        settings: Box<debugger::Settings>,
    },
}
/// Discoverable runtime identity and acknowledged lifetime.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Info {
    /// Original saved source digests; unknown/changed sources remain visibly stale.
    #[serde(default)]
    pub sources: BTreeMap<String, String>,
    /// Native runtime identity.
    pub id: String,
    /// Human-readable title.
    pub name: String,
    /// Computation type.
    pub kind: Kind,
    /// Original project root.
    pub root: String,
    /// Policy required for later attachments.
    pub policy: String,
    /// Original sandbox label.
    pub mode: String,
    /// Notebook path or debugged source path.
    pub document: String,
    /// Slurm target captured at creation.
    pub target: Option<crate::slurm::Target>,
    /// Selected Python identity at creation.
    pub python: String,
    /// Kernel name or debugger backend label.
    pub configuration: String,
    /// Original inference preset destination; absent for other runtimes and older clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_scope: Option<crate::inference::ProfileScope>,
    /// Whether the runtime is still executing.
    pub alive: bool,
    /// Whether initialization or execution is underway.
    pub busy: bool,
    /// Last acknowledged status.
    pub status: String,
    /// Whether a controlling desktop owns the lease.
    pub attached: bool,
    /// Whether detach preserves execution.
    pub persistent: bool,
    /// Creation time in Unix seconds.
    pub created: u64,
}
/// High-level debugger actions; stopped epochs prevent stale handle use.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum DebugAction {
    /// Continue, pause or step.
    Control {
        /// DAP control name.
        command: String,
    },
    /// Select one paused thread.
    Thread {
        /// Adapter thread ID.
        id: i64,
    },
    /// Select one paused frame.
    Frame {
        /// Adapter frame ID.
        id: i64,
    },
    /// Expand one paused variable.
    Variables {
        /// DAP reference.
        reference: i64,
    },
    /// Explicit expression evaluation.
    Evaluate {
        /// Expression in selected frame.
        expression: String,
    },
    /// Synchronize validated settings, breakpoints and watches.
    Configure {
        /// Current settings.
        settings: debugger::Settings,
        /// Sources requiring breakpoint refresh.
        paths: Vec<String>,
        /// Whether to refresh watches.
        watches: bool,
    },
    /// Coordinator terminal input/resize; never changes captured launch policy.
    Terminal {
        /// Validated terminal operation.
        command: debugger::Command,
    },
}
/// Commands accepted only from the current controlling lease.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Command {
    /// Send a standard widget trait update or custom event to the owned kernel.
    Widget {
        /// Existing Jupyter widget comm identity.
        comm_id: String,
        /// Widget protocol data; never executable source text.
        data: Value,
    },
    /// Update discovery after an explicit notebook Save As.
    Document {
        /// Current document path on the same project host.
        path: String,
    },
    /// Clear retained output while preserving kernel variables and execution.
    ClearOutputs {
        /// Stable cell ID, or all retained cells.
        cell: Option<String>,
    },
    /// Resend a complete cell after the view skipped source-incompatible deltas.
    Replay {
        /// Stable cell identity; output and execution remain unchanged.
        cell: String,
    },
    /// Execute one atomic submitted queue. Controller continues while detached.
    Run {
        /// Cell snapshots.
        runs: Vec<notebook::Run>,
        /// Notebook-wide output RAM allowance captured by this queue, in MiB.
        #[serde(default)]
        output_budget: notebook::outputs::MemoryBudget,
    },
    /// Drop queued cells whose stable ID/source changed.
    Retain {
        /// Current cell IDs and source versions.
        cells: Vec<(String, String)>,
    },
    /// Interrupt the active notebook execution.
    Interrupt,
    /// Control a current debugger stop.
    Debug {
        /// Epoch drawn in the controlling UI.
        epoch: u64,
        /// Requested operation.
        operation: Box<DebugAction>,
    },
    /// Update explicit last-view policy.
    Persistence {
        /// Desired persistence.
        persistent: bool,
    },
    /// Stop this computation and retain its final outputs for discovery.
    Stop,
}
/// Idempotent attachment mutation, acknowledged by the host after application.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Envelope {
    /// Random request token, never reused for another operation.
    pub id: String,
    /// Requested operation.
    pub command: Command,
}
/// One retained output and its Jupyter display identity.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Output {
    /// nbformat output.
    pub value: Arc<Value>,
    /// Cross-cell display update identity.
    pub display: Option<String>,
    /// Cached retention charge; serialization never repeats payload measurement.
    #[serde(skip)]
    pub bytes: usize,
    /// Slot generation for incremental replay; stream appends preserve it.
    #[serde(skip)]
    pub generation: u64,
}
impl Output {
    /// Retain one owned MIME payload with its cached RAM charge.
    pub fn new(value: Value, display: Option<String>) -> anyhow::Result<Self> {
        Self::shared(Arc::new(value), display)
    }
    /// Share one immutable display update across all matching output slots.
    pub fn shared(value: Arc<Value>, display: Option<String>) -> anyhow::Result<Self> {
        let bytes = notebook::outputs::retained_bytes(&value)?
            .saturating_add(display.as_ref().map_or(0, String::len));
        Ok(Self {
            value,
            display,
            bytes,
            generation: NEXT_OUTPUT.fetch_add(1, Ordering::Relaxed),
        })
    }
}
/// Latest bounded execution result for one stable notebook cell.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cell {
    /// Source snapshot that owns the result.
    pub run: notebook::Run,
    /// Latest ordered outputs.
    pub outputs: Vec<Output>,
    /// Execution count when known.
    pub count: Option<u64>,
    /// Completion status, absent while running.
    pub done: Option<String>,
    /// Monotonic cell revision for replay/deduplication.
    pub revision: u64,
    /// Cached charge for all retained output records in this cell.
    #[serde(skip)]
    pub output_bytes: usize,
    /// Execution/reset identity, independent of source identity and wire revision.
    #[serde(skip)]
    pub epoch: u64,
}
/// Ordered changes to an already delivered cell; payloads are shared until sent.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum OutputEdit {
    /// Append a newly published output record.
    Append {
        /// Retained output.
        output: Output,
    },
    /// Replace an existing output, usually a Jupyter display update.
    Replace {
        /// Existing output position.
        index: usize,
        /// Replacement payload.
        output: Output,
    },
    /// Append only newly printed bytes to an existing stream.
    Text {
        /// Existing stream position.
        index: usize,
        /// Newly appended UTF-8 text.
        text: String,
    },
}
/// Incremental replay carrying only changed output records and small cell metadata.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CellDelta {
    /// Source digest and version owning this update.
    pub run: RunRef,
    /// Monotonic cell revision.
    pub revision: u64,
    /// Start a new execution or clear the previous output list before applying edits.
    pub reset: bool,
    /// Ordered output mutations.
    pub edits: Vec<OutputEdit>,
    /// Current execution count.
    pub count: Option<u64>,
    /// Completion status, absent while executing.
    pub done: Option<String>,
}
/// Small authoritative snapshot; output cells stream as separate bounded frames.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
    /// Managed model-server diagnostics, absent for other runtime types.
    #[serde(default)]
    pub inference: Option<crate::inference::View>,
    /// RAM allowance captured by the current notebook queue.
    #[serde(default)]
    pub output_budget: notebook::outputs::MemoryBudget,
    /// Accounted retained output, allowing replay after a later budget reduction.
    #[serde(default)]
    pub output_retained_bytes: usize,
    /// Last applied mutation token, including a rejected operation.
    pub acknowledgement: String,
    /// Recent applied tokens so interleaved terminal writes cannot hide an acknowledgement.
    pub acknowledgements: Vec<String>,
    /// Discoverable identity and lifetime.
    pub info: Info,
    /// Present for a notebook, including currently executing/queued cells.
    pub runs: Vec<RunRef>,
    /// Jupyter language information from initialization.
    pub language: Value,
    /// Actual runtime interpreter.
    pub python: String,
    /// Actual hostname/allocation.
    pub execution: String,
    /// Authoritative debugger state, present for debugger runtimes.
    pub debugger: Option<debugger::protocol::View>,
    /// Last rejected command or runtime failure.
    pub error: String,
}
/// Small queue identity; source text is retained on the host and not repeated in snapshots.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunRef {
    /// Creating view's cell identity.
    pub uid: u64,
    /// Stable nbformat cell identity.
    pub cell: String,
    /// Creating view's source version.
    pub version: u64,
    /// SHA-256 of the submitted source text.
    pub source: String,
}
impl From<&notebook::Run> for RunRef {
    fn from(run: &notebook::Run) -> Self {
        use sha2::{Digest, Sha256};
        Self {
            uid: run.uid,
            cell: run.cell.clone(),
            version: run.version,
            source: format!("{:x}", Sha256::digest(run.code.as_bytes())),
        }
    }
}
/// Streamed attachment update. Cell replay always includes its source identity.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Update {
    /// Current controller state.
    State(Box<State>),
    /// Latest result for one cell.
    Cell(Cell),
    /// Changes since this attachment's last delivered cell revision.
    CellDelta(CellDelta),
    /// Debug terminal history or incremental output.
    Terminal(debugger::Event),
    /// Attachment protocol failure.
    Error(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inference::{Profile, ProfileScope};

    #[test]
    fn inference_scope_survives_serialization_and_older_launches_remain_readable() {
        let legacy = serde_json::json!({"kind": "inference", "profile": Profile::default()});
        assert!(matches!(
            serde_json::from_value::<Start>(legacy).unwrap(),
            Start::Inference { scope: None, .. }
        ));
        for scope in [ProfileScope::Project, ProfileScope::Host] {
            let start = Start::Inference {
                profile: Profile::default(),
                scope: Some(scope),
            };
            let decoded: Start =
                serde_json::from_slice(&serde_json::to_vec(&start).unwrap()).unwrap();
            assert!(
                matches!(decoded, Start::Inference { scope: Some(actual), .. } if actual == scope)
            );
        }
    }
}
