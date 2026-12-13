//! Project-relative Git selection. Browsing uses the shared host picker; changing
//! repositories invalidates cached actions without changing the workspace.
use super::*;
use std::path::{Component, Path};

fn search_directory(root: &str, relative: &str) -> Option<String> {
    let root = Path::new(root);
    let relative = Path::new(relative);
    if !root.is_absolute()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let path = if relative.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(relative)
    };
    path.to_str().map(str::to_owned)
}

/// Picker directories are canonicalized by the project host, including over SSH.
fn relative_directory(root: &str, directory: &str) -> Option<String> {
    let directory = Path::new(directory);
    if !directory.is_absolute()
        || directory
            .components()
            .any(|part| part == Component::ParentDir)
    {
        return None;
    }
    let relative = directory.strip_prefix(Path::new(root)).ok()?;
    let relative = relative.to_str()?;
    search_directory(root, relative)?;
    Some(relative.into())
}

impl State {
    /// Old diff, identity, history and confirmation state must not target another
    /// repository. Keep the user's commit text and selected view.
    pub(super) fn reset_repository(&mut self) {
        *self = Self {
            host_plan: self.host_plan.clone(),
            commit_message: std::mem::take(&mut self.commit_message),
            git_tab: self.git_tab,
            ..Default::default()
        };
    }
}

impl EditorApp {
    pub(in crate::app) fn git_repository_ready(&self) -> bool {
        self.project_ready()
            && !self.workbench.git.git_busy
            && !self.workbench.git.auth.open()
            && self.workbench.git.confirm.is_none()
    }

    pub(in crate::app) fn git_repository_directory(&self, directory: &str) -> bool {
        relative_directory(&self.root(), directory).is_some()
    }

    pub(in crate::app) fn git_repository_start(&self) -> String {
        search_directory(&self.root(), &self.workbench.prefs.git_directory)
            .unwrap_or_else(|| self.root())
    }

    pub(super) fn git_request_root(&self) -> Option<String> {
        let directory = search_directory(&self.root(), &self.workbench.prefs.git_directory)?;
        Some(if self.workbench.git.git_root.is_empty() {
            directory
        } else {
            self.workbench.git.git_root.clone()
        })
    }

    pub(in crate::app) fn select_git_repository(&mut self, directory: String, ctx: &egui::Context) {
        if !self.git_repository_ready() {
            return;
        }
        let Some(relative) = relative_directory(&self.root(), &directory) else {
            self.notify("Choose the project folder or one of its subfolders.", true);
            return;
        };
        self.dialog = Dialog::None;
        if relative == self.workbench.prefs.git_directory {
            return;
        }
        self.workbench.prefs.git_directory = relative.clone();
        self.workbench.draft.git_directory = relative;
        self.workbench.save_preferences();
        self.workbench.git.reset_repository();
        self.refresh_git(ctx);
    }

    pub(super) fn git_repository_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let ready = self.git_repository_ready();
        ui.horizontal_wrapped(|ui| {
            ui.label("Repository");
            let choose = ui.add_enabled(ready, crate::keyboard::Button::outlined("Choose folder…"));
            ui_probe::button(ui, "git-repository-choose", &choose);
            if choose.clicked() {
                self.set_dialog(Dialog::GitRepository);
            }
            if !self.workbench.prefs.git_directory.is_empty() {
                let reset =
                    ui.add_enabled(ready, crate::keyboard::Button::new("Use project folder"));
                ui_probe::button(ui, "git-repository-project", &reset);
                if reset.clicked() {
                    self.select_git_repository(self.root(), ctx);
                }
            }
            let path = self.git_request_root().unwrap_or_else(|| self.root());
            let project = self.root();
            let prefix = format!("{}/", project.trim_end_matches('/'));
            let display = if path == project {
                "Project folder"
            } else {
                path.strip_prefix(&prefix).unwrap_or(&path)
            };
            let label = ui
                .add(
                    egui::Label::new(
                        RichText::new(display)
                            .small()
                            .color(self.themes.active().palette.muted),
                    )
                    .truncate(),
                )
                .on_hover_text(&path);
            ui_probe::value(ui, "git-repository", &label, &path);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_folders_are_project_relative_and_cannot_escape() {
        assert_eq!(
            search_directory("/project", "").as_deref(),
            Some("/project")
        );
        for folder in ["", "inner", "repo with spaces/nested"] {
            let path = search_directory("/project", folder).unwrap();
            assert_eq!(
                relative_directory("/project", &path).as_deref(),
                Some(folder)
            );
        }
        for folder in ["/outside", "../outside", "inner/../../outside"] {
            assert!(search_directory("/project", folder).is_none());
        }
        for path in [
            "/project-other/repo",
            "/project/../outside",
            "/outside",
            "relative",
        ] {
            assert!(relative_directory("/project", path).is_none());
        }
        assert_eq!(
            relative_directory("/project/", "/project/repo").as_deref(),
            Some("repo")
        );
    }

    #[test]
    fn changing_repository_preserves_drafts_and_discards_old_actions() {
        let mut state = State {
            git_root: "/project/old".into(),
            commit_message: "Keep my draft".into(),
            amend: true,
            git_tab: GitTab::History,
            git_tab_data: "Old commits".into(),
            confirm: Some(("Old mutation".into(), vec!["reset".into()].into())),
            ..Default::default()
        };
        state.reset_repository();
        assert_eq!(state.commit_message, "Keep my draft");
        assert_eq!(state.git_tab, GitTab::History);
        assert!(state.git_root.is_empty() && state.git_tab_data.is_empty());
        assert!(state.confirm.is_none() && !state.amend && !state.git_busy);
    }
}
