//! Host-owned notebook, debugger and inference controllers with exclusive UI leases.
use super::*;
use rode_runtime_core::{
    debugger, json_size, notebook,
    service::{
        self, Cell, Command as Action, DebugAction, Envelope, Info, Kind, Spec, Start,
        State as View, Update,
    },
};
use std::sync::Condvar;

const FRAME_LIMIT: usize = super::framing::RUNTIME.limit();
mod attachment;
mod execution;
mod notebook_output;
mod registry;
#[cfg(test)]
mod tests;
pub(super) use attachment::bridge;
pub(super) use registry::Store;

/// Mutex-protected runtime view, stable-cell outputs, terminal parsers and replay
/// events, published under one revision for the exclusive controlling view.
struct Shared {
    model_endpoint: Option<crate::inference::Endpoint>,
    view: View,
    cells: BTreeMap<String, Cell>,
    output_bytes: usize,
    revision: u64,
    terminals: BTreeMap<u64, (String, vt100::Parser, bool)>,
    events: VecDeque<(u64, debugger::Event)>,
    event_sequence: u64,
    /// Last event copied into the controlling writer's bounded output batch.
    /// Later events must not be evicted while that attachment is still live.
    terminal_read_sequence: u64,
    ever_attached: bool,
    finished: bool,
}
/// Runtime worker ownership with separate stop, discard and completed flags:
/// ending computation and removing retained discoverable state are different operations.
struct Job {
    _helpers: Vec<rode_host_core::temporary::Directory>,
    _runtime_images: Vec<rode_host_core::runtime_cache::retention::Lease>,
    model_profile: Option<rode_runtime_core::inference::Profile>,
    dependents: Arc<std::sync::atomic::AtomicUsize>,
    shared: Mutex<Shared>,
    changed: Condvar,
    input: mpsc::SyncSender<Envelope>,
    /// Ask the worker to stop its controller, without discarding retained output by itself.
    stop: AtomicBool,
    /// Remove the registry record after cleanup, including completed persistent runtimes.
    discard: AtomicBool,
    /// The controller worker has finished; only then can final registry removal be immediate.
    completed: AtomicBool,
    created: Instant,
}
