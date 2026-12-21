//! Shared Welcome content for startup, explicit navigation and empty editor windows.
//!
//! Discovery and navigation retain the host's ownership of the project,
//! connection, sidebar arrangement and documents in other windows.

use super::*;
mod services;
pub(super) use services::State;

impl EditorApp {
    /// Share the landing page between explicit Welcome navigation and empty editor
    /// viewports. Rendering never changes the selected area, sidebar or project.
    pub(super) fn welcome(&mut self, ui: &mut egui::Ui) {
        let palette = self.themes.active().palette;
        let canvas = ui.available_rect_before_wrap();
        let compact = canvas.height() < 620.;
        let available_width = (canvas.width() - 32.).max(0.);
        let side_by_side = available_width >= 960.;
        let width = available_width.min(if side_by_side { 1120. } else { 720. });
        let occupied = egui::ScrollArea::vertical()
            .id_salt("welcome-page")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let page_top = ui.cursor().top();
                ui.add_space(if compact { 12. } else { 24. });
                ui.vertical_centered(|ui| {
                    let title = ui.label(
                        RichText::new("Welcome to RODE")
                            .size(if compact { 26. } else { 32. })
                            .strong()
                            .color(palette.text),
                    );
                    ui_probe::button(ui, "welcome-screen", &title);
                    let subtitle = ui.label(
                        RichText::new("Local projects and remote compute, together.")
                            .size(15.0)
                            .color(palette.muted),
                    );
                    ui.add_space(if compact { 16. } else { 24. });
                    // Measure relative to the page, so scrolling never changes
                    // the list's height or causes the page to reflow underneath it.
                    let header_height = ui.cursor().top() - page_top;
                    let footer_height = theme::control_height(ui) + 16.;
                    let body_height = (canvas.height() - header_height - footer_height).max(0.);
                    let body = ui.allocate_ui_with_layout(
                        egui::vec2(width, body_height),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            if side_by_side {
                                ui.horizontal_top(|ui| {
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(320., body_height),
                                        egui::Layout::top_down(egui::Align::Min),
                                        |ui| self.welcome_actions(ui, 320., 1),
                                    );
                                    ui.add_space(24. - ui.spacing().item_spacing.x);
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(width - 344., body_height),
                                        egui::Layout::top_down(egui::Align::Min),
                                        |ui| self.welcome_services_ui(ui, body_height),
                                    );
                                });
                            } else {
                                let columns = if width >= 480. { 2 } else { 1 };
                                let actions_width =
                                    if columns == 2 { width } else { width.min(320.) };
                                let actions = self.welcome_actions(ui, actions_width, columns);
                                ui.add_space(16.);
                                self.welcome_services_ui(ui, body_height - actions.height() - 16.);
                            }
                        },
                    );
                    ui.add_space(12.);
                    let shortcuts =
                        ui.link(palette.tag("Keyboard shortcuts").color(palette.accent));
                    ui_probe::button(ui, "welcome-shortcuts", &shortcuts);
                    if shortcuts.clicked() {
                        self.set_dialog(Dialog::Shortcuts);
                    }
                    [
                        title.rect,
                        subtitle.rect,
                        body.response.rect,
                        shortcuts.rect,
                    ]
                    .into_iter()
                    .fold(egui::Rect::NOTHING, egui::Rect::union)
                })
                .inner
            });
        palette.paint_welcome_artwork(ui, canvas, occupied.inner);
    }

    /// Keep every landing-page action in aligned rows and use complete native
    /// control heights. Narrow layouts put shortcuts in tooltips instead of
    /// squeezing labels against a second text column.
    fn welcome_actions(&mut self, ui: &mut egui::Ui, width: f32, columns: usize) -> egui::Rect {
        let palette = self.themes.active().palette;
        let ctx = ui.ctx().clone();
        let panel = ui.allocate_ui_with_layout(
            egui::vec2(width, 0.),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(width);
                if columns == 1 {
                    ui.horizontal_wrapped(|ui| {
                        let title = ui.strong("Get started");
                        ui_probe::button(ui, "welcome-actions-heading", &title);
                    });
                }
                ui.label(palette.tag(if self.workspace.is_some() {
                    "Choose a file in Explorer, or open another workspace."
                } else {
                    "Open a folder or connect to a remote project to begin."
                }));
                ui.add_space(8.);
                let gap = 12.;
                let cell_width = (width - gap * (columns - 1) as f32) / columns as f32;
                let size = egui::vec2(cell_width, theme::control_height(ui).max(36.));
                let actions = [
                    (
                        Command::Connect,
                        Icon::Workspace,
                        "Connect via SSH",
                        "welcome-connect",
                    ),
                    (
                        Command::Folder,
                        Icon::Folder,
                        "Open project folder",
                        "welcome-open-project",
                    ),
                    (Command::New, Icon::NewFile, "New file", "editor-empty-new"),
                    (
                        Command::Open,
                        Icon::Search,
                        "Open file…",
                        "editor-empty-open",
                    ),
                ];
                // Explicit row widths avoid Grid's cached column widths
                // overlapping buttons during a window resize.
                for (index, row) in actions.chunks(columns).enumerate() {
                    if index > 0 {
                        ui.add_space((8. - ui.spacing().item_spacing.y).max(0.));
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for &(command, icon, label, probe) in row {
                            let hint = self.command_hint(command);
                            let response = if command == Command::Connect {
                                ui.add_sized(
                                    size,
                                    crate::keyboard::Button::new(
                                        RichText::new(label).color(palette.background).strong(),
                                    )
                                    .fill(palette.accent)
                                    .truncate(),
                                )
                            } else {
                                ui.add_sized(
                                    size,
                                    IconButton::new(icon, label)
                                        .shortcut(if columns == 1 { &hint } else { "" })
                                        .truncate(),
                                )
                            }
                            .on_hover_text(format!("{label}\n{hint}"));
                            ui_probe::button(ui, probe, &response);
                            if response.clicked() {
                                self.execute_command(command, &ctx);
                            }
                        }
                    });
                }
            },
        );
        ui_probe::button(ui, "welcome-actions", &panel.response);
        panel.response.rect
    }
}
