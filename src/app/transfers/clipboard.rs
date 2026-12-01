//! File clipboard authority survives folder navigation, but never a host or policy reset.
use super::*;

pub(super) struct Files {
    endpoint: Endpoint,
    paths: Vec<String>,
    mode: copy::Mode,
}

impl EditorApp {
    pub(super) fn transfer_copy(
        &mut self,
        side: Side,
        entries: Vec<Entry>,
        mode: copy::Mode,
        ctx: &egui::Context,
    ) {
        let pane = &self.transfers.panes[side];
        if !pane.ready()
            || entries.is_empty()
            || (mode == copy::Mode::Move && !self.transfer_files_writable(side))
        {
            return;
        }
        let Some(endpoint) = self.transfer_endpoint(side) else {
            return;
        };
        let paths: Vec<_> = entries.into_iter().map(|entry| entry.path).collect();
        // Also provide text paths to other apps and ensure native Ctrl+V emits
        // a Paste event even when the OS clipboard was previously empty.
        ctx.copy_text(paths.join("\n"));
        self.status = format!(
            "{} items {} · choose a folder and Paste",
            paths.len(),
            if mode == copy::Mode::Move {
                "cut"
            } else {
                "copied"
            }
        );
        self.transfers.clipboard = Some(Files {
            endpoint,
            paths,
            mode,
        });
    }

    pub(super) fn transfer_paste(&mut self, side: Side, ctx: &egui::Context) {
        if !self.transfer_files_writable(side) {
            return;
        }
        let Some(files) = self.transfers.clipboard.as_ref() else {
            return;
        };
        let endpoint = files.endpoint.clone();
        let mode = files.mode;
        let paths = files.paths.clone();
        let directory = self.transfers.panes[side].browser.directory.clone();
        let queued = self.queue_files(
            Intent {
                from: endpoint,
                target: side,
                paths,
                directory,
                mode,
            },
            ctx,
        );
        if mode == copy::Mode::Move && queued {
            self.transfers.clipboard = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_survives_navigation_and_moves_update_clean_editor_paths() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let destination = root.path().join("destination");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir(&destination).unwrap();
        let file = source.join("note.txt");
        std::fs::write(&file, "saved contents").unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.workspace.set_fixture(Some(Workspace {
            root: root.path().to_string_lossy().into(),
            remote: None,
            connected: true,
            ready: true,
            plan: sandbox::Plan::default(),
            sandbox_options: Default::default(),
        }));
        app.reveal_panel(Panel::Transfers, &ctx);
        app.transfer_location(Side::Right, Location::Local);
        let listing = files::local(&files::Request::List {
            path: source.to_string_lossy().into(),
        })
        .unwrap();
        let entries = listing.entries.clone();
        app.transfers.panes[Side::Left].browser.loaded(listing);
        app.transfer_copy(Side::Left, entries, copy::Mode::Move, &ctx);
        assert!(app.transfers.clipboard.is_some());
        // Navigating the source pane must not change the captured clipboard authority.
        app.transfers.panes[Side::Left].browser.loaded(
            files::local(&files::Request::List {
                path: destination.to_string_lossy().into(),
            })
            .unwrap(),
        );
        app.transfers.panes[Side::Right].browser.loaded(
            files::local(&files::Request::List {
                path: destination.to_string_lossy().into(),
            })
            .unwrap(),
        );
        app.new_file();
        app.documents[0].fixture_content().path = Some(file.to_string_lossy().into());
        app.documents[0].set_dirty_fixture(false);
        app.transfer_paste(Side::Right, &ctx);
        assert!(app.transfers.clipboard.is_none());
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.transfers.running.is_some() {
            app.transfer_tick(&ctx);
            assert!(Instant::now() < deadline, "Move did not complete");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!file.exists());
        assert_eq!(
            std::fs::read_to_string(destination.join("note.txt")).unwrap(),
            "saved contents"
        );
        assert_eq!(
            app.documents[0].path.as_deref(),
            destination.join("note.txt").to_str()
        );
        app.transfers.reset();
        assert!(app.transfers.clipboard.is_none());
    }
}
