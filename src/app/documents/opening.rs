//! Preview replacement and pending reads share the document/tab-group owner.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum OpenMode {
    Keep,
    Preview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct Opening {
    pub viewport: egui::ViewportId,
    pub mode: OpenMode,
    /// Obsolete preview reads still drain, but cannot open or select a tab.
    current: bool,
}

impl Documents {
    /// Navigating again supersedes browsing reads, without cancelling explicit opens.
    pub(in crate::app) fn supersede_previews(&mut self, viewport: egui::ViewportId) {
        for opening in self.opening.values_mut() {
            if opening.viewport == viewport && opening.mode == OpenMode::Preview {
                opening.current = false;
            }
        }
    }

    pub(super) fn replace_preview(&mut self, viewport: egui::ViewportId) {
        let old = self
            .items
            .iter_mut()
            .find(|doc| self.owners.get(&doc.id) == Some(&viewport) && doc.preview_tab());
        if let Some(doc) = old {
            // A live notebook owns computation independently of its saved source.
            // Saving and disconnected recovery likewise must survive browsing.
            if doc.dirty()
                || doc.saving
                || doc.is_recovery()
                || doc.notebook().is_some_and(|view| view.has_runtime())
            {
                doc.keep_open();
            } else {
                let id = doc.id;
                self.close(id);
            }
        }
    }

    #[cfg(test)]
    pub(in crate::app) fn begin_open(&mut self, path: String) -> bool {
        self.begin_open_in(path, self.viewport, OpenMode::Keep)
    }

    /// Reserve the destination and opening policy before asynchronous I/O. Repeated
    /// clicks reuse their read; an explicit open upgrades a pending preview.
    pub(in crate::app) fn begin_open_in(
        &mut self,
        path: String,
        viewport: egui::ViewportId,
        mode: OpenMode,
    ) -> bool {
        self.supersede_previews(viewport);
        if let Some(opening) = self.opening.get_mut(&path) {
            if mode == OpenMode::Keep {
                opening.mode = OpenMode::Keep;
            }
            opening.current = true;
            return false;
        }
        self.opening.insert(
            path,
            Opening {
                viewport,
                mode,
                current: true,
            },
        );
        true
    }

    /// Only admitted reads can create tabs; a superseded result cannot take focus.
    pub(in crate::app) fn finish_open(&mut self, path: &str) -> Option<Opening> {
        self.opening.remove(path).filter(|opening| opening.current)
    }
    pub(in crate::app) fn open_current(&self, path: &str) -> bool {
        self.opening
            .get(path)
            .is_some_and(|opening| opening.current)
    }
    pub(in crate::app) fn is_opening(&self, path: &str) -> bool {
        self.opening.contains_key(path)
    }
    pub(in crate::app) fn has_pending_opens(&self) -> bool {
        !self.opening.is_empty()
    }
    pub(in crate::app) fn cancel_opens(&mut self) {
        self.opening.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(docs: &mut Documents, path: &str, viewport: egui::ViewportId, mode: OpenMode) -> u64 {
        docs.open_in(
            viewport,
            Response {
                path: path.into(),
                text: path.into(),
                revision: path.into(),
                ..Default::default()
            },
            mode,
            &Arc::new(markdown::Images::default()),
            &notebook_view::Shutdowns::default(),
        )
    }

    #[test]
    fn browsing_replaces_clean_previews_but_edits_and_explicit_keeps_are_permanent() {
        let mut docs = Documents::default();
        let root = egui::ViewportId::ROOT;
        let a = open(&mut docs, "a.txt", root, OpenMode::Preview);
        let b = open(&mut docs, "b.txt", root, OpenMode::Preview);
        assert!(docs.by_id(a).is_none());
        assert_eq!(docs.len(), 1);
        docs.by_id_mut(b).unwrap().set_source("edited".into());
        docs.by_id_mut(b).unwrap().set_source("b.txt".into());
        assert!(!docs.by_id(b).unwrap().dirty());
        let c = open(&mut docs, "c.txt", root, OpenMode::Preview);
        assert!(
            docs.by_id(b).is_some(),
            "Undo must not make an edited tab disposable"
        );
        docs.by_id_mut(c).unwrap().keep_open();
        let d = open(&mut docs, "d.txt", root, OpenMode::Preview);
        assert_eq!(docs.len(), 3);
        assert_eq!(docs.selected_id(), Some(d));
        assert!(docs.by_id(c).is_some());
        assert_eq!(open(&mut docs, "b.txt", root, OpenMode::Preview), b);
        assert_eq!(
            docs.len(),
            3,
            "Selecting an existing tab must not discard another preview"
        );
    }

    #[test]
    fn saves_and_recovery_buffers_survive_preview_replacement() {
        let mut docs = Documents::default();
        let root = egui::ViewportId::ROOT;
        let a = open(&mut docs, "a.txt", root, OpenMode::Preview);
        docs.by_id_mut(a)
            .unwrap()
            .begin_text_save("a.txt", false)
            .unwrap();
        let b = open(&mut docs, "b.txt", root, OpenMode::Preview);
        assert!(docs.by_id(a).unwrap().saving);
        docs.detach_connection(
            &workspace::ConnectionId::for_profile(&Profile::default()),
            false,
        );
        open(&mut docs, "c.txt", root, OpenMode::Preview);
        assert!(docs.by_id(b).unwrap().is_recovery());
        assert_eq!(docs.len(), 3);
    }

    #[test]
    fn remote_preview_reads_only_admit_the_latest_selection_and_keep_failed_reads_inert() {
        let mut docs = Documents::default();
        let root = egui::ViewportId::ROOT;
        let old = open(&mut docs, "old.txt", root, OpenMode::Preview);
        assert!(docs.begin_open_in("a.txt".into(), root, OpenMode::Preview));
        assert!(docs.begin_open_in("b.txt".into(), root, OpenMode::Preview));
        assert!(docs.finish_open("a.txt").is_none());
        assert!(
            docs.by_id(old).is_some(),
            "A stale reply must not close the displayed preview"
        );
        // A failed read only releases its marker; replacement happens after a successful read.
        docs.finish_open("b.txt").unwrap();
        assert!(docs.by_id(old).is_some());
        assert!(docs.begin_open_in("c.txt".into(), root, OpenMode::Preview));
        docs.supersede_previews(root);
        assert!(
            docs.finish_open("c.txt").is_none(),
            "Selecting an existing tab supersedes a pending read"
        );
        assert!(!docs.has_pending_opens());
    }

    #[test]
    fn repeated_clicks_reuse_pending_reads_and_explicit_opens_upgrade_them() {
        let mut docs = Documents::default();
        let root = egui::ViewportId::ROOT;
        assert!(docs.begin_open_in("a.txt".into(), root, OpenMode::Preview));
        assert!(docs.begin_open_in("b.txt".into(), root, OpenMode::Preview));
        assert!(!docs.begin_open_in("a.txt".into(), root, OpenMode::Preview));
        assert!(docs.open_current("a.txt"));
        assert!(!docs.open_current("b.txt"));
        assert!(!docs.begin_open_in("a.txt".into(), root, OpenMode::Keep));
        assert!(!docs.begin_open_in("a.txt".into(), root, OpenMode::Preview));
        assert_eq!(docs.finish_open("a.txt").unwrap().mode, OpenMode::Keep);
        assert!(docs.finish_open("b.txt").is_none());
    }

    #[test]
    fn editor_windows_have_independent_previews_and_moving_tabs_keeps_them() {
        let mut docs = Documents::default();
        let root = egui::ViewportId::ROOT;
        let child = egui::ViewportId::from_hash_of("child");
        let a = open(&mut docs, "a.txt", root, OpenMode::Preview);
        let b = open(&mut docs, "b.txt", child, OpenMode::Preview);
        let c = open(&mut docs, "c.txt", child, OpenMode::Preview);
        assert!(docs.by_id(b).is_none());
        assert!(docs.by_id(a).is_some());
        assert!(docs.move_to(c, root));
        open(&mut docs, "d.txt", root, OpenMode::Preview);
        assert!(docs.by_id(a).is_none());
        assert!(docs.by_id(c).is_some());
        assert!(docs.begin_open_in("pending.txt".into(), child, OpenMode::Preview));
        docs.reattach(child);
        let request = docs.finish_open("pending.txt").unwrap();
        assert_eq!(request.viewport, root);
        assert_eq!(request.mode, OpenMode::Keep);
    }
}
