//! Encrypted-project UI and host leases, independent of editor buffers/saves.
//!
//! Unlock stages a verified host lease before committing a project. Lock gates new work,
//! drains tracked operations and requires relevant jobs to stop; a busy, failed or
//! unreachable unmount must preserve recoverable state without claiming the mount is locked.
use super::*;
use crate::vault::{self, Client};
use std::sync::atomic::AtomicUsize;

#[cfg(test)]
mod opening_tests;
#[cfg(test)]
mod recovery_tests;

mod lifecycle;
use lifecycle::{Connection, LockPhase};
mod form;
use form::{Form, UnlockContext, password_field};
mod locking;
mod opening;
mod ownership;
#[cfg(test)]
pub(in crate::app) mod tests;
mod view;
pub(super) use view::{Opening, OpeningIntent};

/// RAII count of captured operations that may still use the decrypted mount;
/// dropping the last guard allows the lock sequence to proceed.
pub(super) struct Work(Arc<AtomicUsize>);

/// Requested ownership change, projected without giving the guard access to leases.
pub(super) enum Transition<'a> {
    Stay,
    Project(&'a str, Option<&'a Remote>),
    Connection,
    RecoveryConnection,
    Close,
}
/// Lease-owner admission result for a proposed project/host transition. A nonempty barrier prevents
/// the adapter from changing file-I/O authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Barrier {
    None,
    Locking,
    Cleanup,
    MustLock,
    Recovery,
}
/// Vault exit policy stays with the lease owner; the adapter executes these effects.
pub(super) enum QuitPolicy {
    Close,
    ClearLostProject,
    Lock,
    RecoveryRequired,
}
/// A lock acknowledgement owns its continuation. No project or SSH teardown is
/// allowed to run merely because unmount was requested.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum AfterLock {
    #[default]
    Project,
    Disconnect,
    Quit,
}
/// A lease held across project-view teardown stays opaque to other components.
#[must_use = "Return retained encrypted leases to the vault owner after teardown"]
pub(super) struct RetainedLease(Option<Client>);
/// Read-only footer state belongs to the retained lease, even after SSH loss
/// restores a different workspace. Its tooltip identifies the storage host.
pub(super) struct Status {
    pub label: &'static str,
    pub compact_label: &'static str,
    pub details: String,
    pub uncertain: bool,
}
impl Barrier {
    /// User-facing explanation of a denied or delayed transition; an absent barrier has an empty
    /// message.
    pub fn message(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Locking => "Wait for encrypted-project locking to finish.",
            Self::Cleanup => {
                "Finish locking the encrypted project before switching projects or hosts."
            }
            Self::MustLock => "Lock the encrypted project before switching projects or hosts.",
            Self::Recovery => "Unlock the encrypted project again before reopening its files.",
        }
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
#[derive(Default)]
/// Staged/active verified mount leases and lock-form state. Closing leases and
/// work counters remain window-owned until normal unmount is acknowledged.
pub(super) struct State {
    active: Option<Client>,
    pending: Option<Client>,
    staged: Option<Client>,
    closing: Vec<(Client, bool)>,
    needs_lock: bool,
    phase: LockPhase,
    connection: Connection,
    work: Arc<AtomicUsize>,
    form: Form,
}
