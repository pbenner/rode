//! Lock progress and retained-lease knowledge are independent state machines.
use super::AfterLock;

/// The continuation belongs to the lock operation until unmount is acknowledged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum LockPhase {
    #[default]
    Idle,
    ClosingViews(AfterLock),
    DrainingWork(AfterLock),
    AwaitingUnmount(AfterLock),
}
impl LockPhase {
    pub(super) fn active(self) -> bool {
        !matches!(self, Self::Idle)
    }
    pub(super) fn preparing(self) -> bool {
        matches!(self, Self::ClosingViews(_) | Self::DrainingWork(_))
    }
    pub(super) fn waiting_for_views(self) -> bool {
        matches!(self, Self::ClosingViews(_))
    }
    pub(super) fn waiting_for_work(self) -> bool {
        matches!(self, Self::DrainingWork(_))
    }
    pub(super) fn awaiting_unmount(self) -> bool {
        matches!(self, Self::AwaitingUnmount(_))
    }
    pub(super) fn after(self) -> AfterLock {
        match self {
            Self::Idle => AfterLock::Project,
            Self::ClosingViews(after)
            | Self::DrainingWork(after)
            | Self::AwaitingUnmount(after) => after,
        }
    }
}

/// A lost connection cannot establish whether a mount is locked. A release reply
/// additionally establishes that this view no longer owns the decrypted project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Connection {
    #[default]
    Verified,
    Unknown,
    Released,
}
impl Connection {
    pub(super) fn lost(self) -> bool {
        !matches!(self, Self::Verified)
    }
    pub(super) fn released(self) -> bool {
        matches!(self, Self::Released)
    }
    pub(super) fn lose(&mut self) {
        if matches!(self, Self::Verified) {
            *self = Self::Unknown;
        }
    }
}
