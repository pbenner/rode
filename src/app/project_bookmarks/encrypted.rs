//! Explicit encrypted-bookmark continuation: authenticate the captured host,
//! collect a transient password, then bind sharing recipes to a verified mount.
use super::*;

impl EditorApp {
    /// Connect only to the saved host first; encrypted backing folders must
    /// never be opened as ordinary projects while waiting for credentials.
    pub(super) fn open_encrypted_bookmark(&mut self, bookmark: Bookmark, ctx: &egui::Context) {
        if let Project::Ssh { profile } = &bookmark.project {
            let connected = self
                .workspace
                .as_ref()
                .filter(|w| w.connected)
                .and_then(|w| w.remote.as_ref())
                .is_some_and(|remote| Project::same_connection(&remote.profile, profile));
            if !connected {
                // Cancellation must never turn the backing store into an
                // ordinary project when this connection completes later.
                let mut connection = *profile.clone();
                connection.root = "~".into();
                connection.sandbox = Default::default();
                self.connect(connection, ctx, false);
                if self
                    .workspace
                    .as_ref()
                    .and_then(|w| w.remote.as_ref())
                    .is_some_and(|remote| Project::same_connection(&remote.profile, profile))
                {
                    self.project_bookmarks.encrypted_open = Some(EncryptedOpen::Connecting {
                        bookmark,
                        generation: self.workers.generation(),
                    });
                }
                return;
            }
        }
        self.prompt_encrypted_bookmark(bookmark);
    }

    fn prompt_encrypted_bookmark(&mut self, bookmark: Bookmark) {
        let Some(settings) = bookmark.encryption.clone() else {
            return;
        };
        let (remote, options) = match &bookmark.project {
            Project::Local { sandbox, .. } => (false, sandbox.clone()),
            Project::Ssh { profile } => (true, profile.sandbox.clone()),
        };
        self.vaults.configure_opening(*settings, remote, options);
        if self.prompt_encrypted_password(false) {
            self.project_bookmarks.encrypted_open = Some(EncryptedOpen::Unlocking(bookmark));
        }
    }

    /// A captured connection completion consumes exactly its own bookmark intent.
    pub(in crate::app) fn encrypted_bookmark_connected(&mut self) -> bool {
        let Some(EncryptedOpen::Connecting {
            bookmark,
            generation,
        }) = self.project_bookmarks.encrypted_open.take()
        else {
            return false;
        };
        let matches = generation == self.workers.generation()
            && self.workspace.as_ref().filter(|w| w.connected).and_then(|w| w.remote.as_ref())
                .is_some_and(|remote| matches!(&bookmark.project, Project::Ssh { profile } if Project::same_connection(&remote.profile, profile)));
        if matches {
            self.prompt_encrypted_bookmark(bookmark);
        }
        matches
    }

    /// Only a verified reply for the requested storage may restore its recipes.
    pub(in crate::app) fn take_unlocked_bookmark(
        &mut self,
        info: &crate::vault::Info,
    ) -> Option<Bookmark> {
        let Some(EncryptedOpen::Unlocking(bookmark)) = self.project_bookmarks.encrypted_open.take()
        else {
            return None;
        };
        (bookmark.project.root() == info.cipherdir).then_some(bookmark)
    }

    pub(in crate::app) fn restore_encrypted_bookmark_shares(
        &mut self,
        mut bookmark: Bookmark,
        mountpoint: &str,
    ) {
        let id = bookmark.id();
        let Some(configs) = bookmark.shared_folders.take() else {
            return;
        };
        let remote = match &mut bookmark.project {
            Project::Local { root, .. } => {
                *root = mountpoint.into();
                false
            }
            Project::Ssh { profile } => {
                profile.root = mountpoint.into();
                true
            }
        };
        self.project_bookmarks.restore_shares = Some(Restoration {
            id,
            project: bookmark.project,
            configs,
            stage: RestoreStage::Armed,
        });
        if let Some(preparation) = self.workspace.preparation_id() {
            self.bookmark_project_preparing(preparation, mountpoint, remote);
        }
    }
}
