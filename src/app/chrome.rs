//! Compact editor chrome. Geometry is explicit so long labels and open panels
//! cannot change row heights or push essential controls out of the viewport.
//!
//! Tab indices are presentation order; document IDs own cursor/undo/worker identity. Keep the
//! active tab visible during overflow and preserve independent click targets for selecting,
//! closing and dragging a tab.
use super::*;

const TAB_HEIGHT: f32 = 36.0;
const TAB_MIN: f32 = 140.0;
const TAB_MAX: f32 = 260.0;

/// Status-bar content is only 19 points high. Keep activity indicators smaller
/// than that row, independently of the theme's normal control/font sizing.
fn status_spinner(ui: &mut egui::Ui, color: egui::Color32, label: &str) -> egui::Response {
    ui.add(egui::Spinner::new().size(14.).color(color))
        .on_hover_text(label)
}

#[derive(Default)]
/// Window-local tab overflow, reveal and focus state. Stable document IDs,
/// rather than vector positions, survive tab reordering.
pub(super) struct Tabs {
    active: Option<u64>,
    reveal: Option<u64>,
    offset: f32,
    focus: Option<u64>,
    width: f32,
}
impl Tabs {
    /// Discard a pending editor focus transfer when another interaction takes ownership.
    pub(in crate::app) fn cancel_focus(&mut self) {
        self.focus = None;
    }
}
#[derive(Clone, Copy)]
/// Stable document identity carried through a tab drag-and-drop operation.
struct TabDrag(u64);

mod workspace;

impl EditorApp {
    /// Render a fixed-height footer, reserving the right edge for the appearance menu
    /// and document metadata before truncating connection/status text into the remainder.
    pub(super) fn statusbar(&mut self, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        let roomy = ctx.content_rect().width() >= 1100.;
        egui::TopBottomPanel::bottom("statusbar")
            .exact_height(27.)
            .frame(
                egui::Frame::new()
                    .fill(palette.surface_fill(palette.status_background.unwrap_or(palette.panel)))
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(ctx, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let full_theme = format!("Theme: {}", self.themes.active().name);
                    let label = elide(&full_theme, if roomy { 26 } else { 18 });
                    // The compact footer has 19 points of content height; normal
                    // menu-button padding would extend below the window edge.
                    let appearance = crate::keyboard::MenuButton::from_button(
                        egui::Button::new(palette.tag(label))
                            .small()
                            .min_size(egui::vec2(0., 19.)), "Appearance")
                        .ui(ui, |ui| self.appearance_menu(ui, ctx))
                        .0
                        .on_hover_text(format!(
                            "{full_theme}\nSyntax: {}\nChange interface or syntax theme · saved automatically", self.themes.active_syntax().name
                        ));
                    ui_probe::button(ui, "appearance-menu", &appearance);
                    if roomy {
                        ui.label(palette.tag("RODE 0.1"));
                    }
                    // Pending reads include parsing and queued editor admission. Keep
                    // feedback visible even before the first tab or with a hidden tree.
                    if self.documents.has_pending_opens() {
                        let opening = status_spinner(ui, palette.accent, "Opening files…");
                        ui_probe::button(ui, "document-opening", &opening);
                    }
                    if let Some(doc) = self.documents.active() {
                        if let Some(book)=doc.notebook() {ui.label(palette.tag(format!("Notebook · {} cells",book.book.cells.len())));}
                        else if let Some(hex)=doc.hex() {ui.label(palette.tag(format!("Binary · {} bytes",hex.buffer.bytes().len())));}
                        else if let Some(pdf)=doc.pdf() {
                            let unit = if pdf.source.format == crate::pdf::Format::Pptx { "slide" } else { "page" };
                            ui.label(palette.tag(format!("{} · {unit} {} / {}",pdf.source.format.label(),pdf.page,pdf.source.pages)));
                        }
                        else if let Some(image) = doc.image() {
                            ui.label(palette.tag(format!(
                                "{} · {} × {}",
                                image.format, image.original[0], image.original[1]
                            )));
                        } else {
                            if roomy {
                                ui.label(palette.tag(language(doc.display_path())));
                                ui.label(palette.tag("UTF-8"));
                            }
                            ui.label(
                                palette.tag(format!("Ln {}, Col {}", doc.cursor.0, doc.cursor.1)),
                            );
                        }
                        if doc.saving {
                            let saving = status_spinner(ui, palette.accent, "Saving document…");
                            ui_probe::button(ui, "document-saving", &saving);
                            if roomy {
                                ui.label(palette.tag("SAVING"));
                            }
                        }
                    }
                    ui.separator();
                    let width = ui.available_width().max(1.);
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, 19.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_size(egui::vec2(width, 19.));
                            self.workspace_status_ui(ui, ctx, width);
                        },
                    );
                });
            });
    }

    /// Copy a text selection or the visible project/SSH authentication terminal contents.
    pub(super) fn copy_terminal_output(&self, ctx: &egui::Context) {
        if let Some(terminal) = self.terminal.as_ref().or(self.ssh_master.as_ref()) {
            ctx.copy_text(terminal.copy_contents());
        }
    }

    /// Render terminal controls with persistence anchored at the right edge;
    /// compact widths move secondary actions into the overflow menu.
    pub(super) fn terminal_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        let wide = ui.available_width() >= 600.;
        let height = layout::compact_control_height(ui);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let native = self.terminal.as_ref().is_some_and(|t| t.is_native() && t.is_alive());
                let ready = self.terminal_lifetime_ready();
                let persistent = self.terminal.as_ref().is_some_and(Terminal::persistent);
                let mut persist_button = crate::keyboard::Button::new(
                    RichText::new(if persistent { "Persist: on" } else { "Persist: off" })
                        .color(if persistent { palette.background } else { palette.text }),
                ).selected(persistent).small().min_size(egui::vec2(84., height));
                if persistent {
                    persist_button = persist_button.fill(palette.accent).stroke(egui::Stroke::new(1.0_f32, palette.accent));
                }
                // This row flows right to left: persistence is always the
                // rightmost action, with a stable width in both states.
                let response = ui.add_enabled(ready, persist_button)
                    .on_hover_text("Keep running after exit. On: this terminal survives its last view closing. Off: it ends when its last view closes. Shared across attached RODE windows; changing this does not restart the shell.")
                    .on_disabled_hover_text(if native && !self.terminal.as_ref().is_some_and(Terminal::attached) {
                        "Waiting for the terminal attachment to connect."
                    } else if native {
                        "Waiting for the terminal service to finish the current request."
                    } else {
                        "Persistence is available for native terminals. Temporary terminals and SSH login prompts cannot be made persistent."
                    });
                super::ui_probe::button(ui, if persistent { "terminal-persist:on" } else { "terminal-persist:off" }, &response);
                if response.clicked() {
                    self.toggle_terminal_persistence(ctx);
                }
                self.terminal_new_menu(ui, ctx);
                if ui.add(icons::IconButton::icon(Icon::Close, "Hide terminal; keep session running")
                    .icon_size(14.).min_size(egui::vec2(26., height))).clicked() {
                    self.show_terminal = false;
                    self.focus_editor(ctx);
                }
                if wide && ui
                    .add(crate::keyboard::Button::new("Terminals").small().min_size(egui::vec2(0., height)))
                    .on_hover_text("Reattach native terminals and runtimes")
                    .clicked()
                {
                    self.open_sessions(ctx);
                }
                if !wide {
                    crate::keyboard::MenuButton::from_button(egui::Button::new("More").small().min_size(egui::vec2(0., height)), "Terminal actions").ui(ui, |ui| {
                        if crate::keyboard::button(ui, "Manage terminals").clicked() {
                            self.open_sessions(ctx); ui.close();
                        }
                        let detach = ui.add_enabled(ready && persistent, crate::keyboard::Button::new("Detach session"))
                            .on_hover_text("Enable Persist and wait for pending changes before detaching a terminal.");
                        super::ui_probe::button(ui, "terminal-detach", &detach);
                        if detach.clicked() {
                            self.detach_terminal(ctx);
                            ui.close();
                        }
                    });
                }
                if wide && self
                    .terminal
                    .as_ref()
                    .is_some_and(|terminal| terminal.is_native())
                {
                    let detach = ui.add_enabled(ready && persistent, crate::keyboard::Button::new("Detach session").small().min_size(egui::vec2(0., height)))
                        .on_hover_text("Enable Persist and wait for pending changes to detach and keep this terminal running.");
                    super::ui_probe::button(ui, "terminal-detach", &detach);
                    if detach.clicked() {
                        self.detach_terminal(ctx);
                    }
                }
                if wide && self.terminal.as_ref().is_some_and(|t| !t.is_alive()) {
                    ui.label(
                        RichText::new(
                            if self
                                .terminal
                                .as_ref()
                                .is_some_and(|terminal| terminal.is_native())
                            {
                                "VIEW ENDED"
                            } else {
                                "SESSION ENDED"
                            },
                        )
                        .size(10.)
                        .color(palette.error),
                    );
                }
                let remaining = ui.available_width().max(1.);
                if remaining < 80. { return; }
                ui.allocate_ui_with_layout(
                    egui::vec2(remaining, 20.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_size(egui::vec2(remaining, 20.));
                        ui.label(
                            RichText::new("TERMINAL")
                                .monospace()
                                .size(11.)
                                .color(palette.accent),
                        );
                        if let Some(terminal) = self.terminal.as_ref().or(self.ssh_master.as_ref())
                        {
                            ui.add(egui::Label::new(palette.tag(&terminal.title)).truncate())
                                .on_hover_text(&terminal.title);
                        }
                    },
                );
            });
        });
    }

    /// Request that the next tab-strip layout scroll the given document into view.
    pub(super) fn reveal_tab(&mut self, id: u64) {
        if let Some(view) = self
            .documents
            .owner(id)
            .and_then(|owner| self.editor_view_mut(owner))
        {
            view.tabs.reveal = Some(id);
        }
    }

    /// Wrap the active tab index in either direction and transfer focus to its editor.
    pub(super) fn cycle_tab(&mut self, direction: isize, ctx: &egui::Context) {
        if self.documents.active().is_none() {
            return;
        }
        self.documents.cycle(direction);
        self.editor.tabs.reveal = self.documents.selected_id();
        self.focus_editor(ctx);
    }
    /// Request source-editor focus for the active document, including a later frame
    /// when a closing modal still blocks the editor layer.
    pub(super) fn focus_editor(&mut self, ctx: &egui::Context) {
        self.focus_editor_in(self.documents.viewport(), ctx);
    }

    /// A selection or modal focus restoration must own the next input packet
    /// before keymap translation. Deferring it to layout would let an accepted
    /// leader cross a source-context change and be cancelled on the next pass.
    pub(super) fn prepare_editor_input(&mut self, ctx: &egui::Context) {
        if self.navigation.editor_focus_pending(ctx.viewport_id()) {
            self.focus_editor_in(ctx.viewport_id(), ctx);
        }
        if self.documents.viewport() == ctx.viewport_id()
            && self.editing_allowed(ctx)
            && ctx.memory(|memory| memory.allows_interaction(egui::LayerId::background()))
            && let Some(id) = self.editor.tabs.focus
            && self
                .documents
                .active_source()
                .is_some_and(|source| source.id == id)
        {
            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new(("document", id))));
        }
    }

    /// Request source focus in an explicit registered editor without changing the rendering
    /// context. Modal barriers reject the request; tab focus and native host focus retain their own
    /// IDs.
    pub(super) fn focus_editor_in(&mut self, viewport: egui::ViewportId, ctx: &egui::Context) {
        if self.dialog != Dialog::None || self.pending.modal() || self.workbench_modal() {
            return;
        }
        if !self.editors.contains(viewport) {
            return;
        }
        // Fullscreen temporarily replaces this host's layout. Giving its PDF
        // focus must preserve the pane/surface that will return on exit.
        if !self.pdf_fullscreen_active(viewport) {
            self.editor_intent_in(viewport);
        }
        ctx.memory_mut(|m| m.surrender_focus(egui::Id::new("terminal-input")));
        self.remember_editor_focus(viewport);
        self.navigation
            .request_focus(navigation::Pane::Editor, viewport);
        if ctx.viewport_id() != viewport {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
        }
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("terminal-wants-focus"), false));
        if let Some(id) = self.documents.selected_in(viewport) {
            if let Some(view) = self.editor_view_mut(viewport) {
                view.tabs.focus = Some(id);
            }
            ctx.request_repaint();
        }
    }
    /// Consume the pending document focus request only when this editor can accept input.
    pub(super) fn take_editor_focus(&mut self, ui: &egui::Ui, ctx: &egui::Context) -> Option<u64> {
        self.editor.tabs.focus?;
        // A menu/button can close above an editor in its release frame. Native
        // TextEdit still sees that click outside its bounds and drops focus;
        // retain the request until the next pass instead of consuming it early.
        if ctx.input(|input| input.pointer.any_released()) {
            ctx.request_repaint();
            return None;
        }
        if self.dialog != Dialog::None
            || self.pending.modal()
            || self.workbench_modal()
            || egui::Popup::is_any_open(ctx)
        {
            return None;
        }
        // A closed modal still blocks its background for one egui pass.
        if ctx.memory(|m| m.allows_interaction(ui.layer_id())) {
            self.editor.tabs.focus.take()
        } else {
            ctx.request_repaint();
            None
        }
    }

    /// Move a stable document ID around another tab while preserving the selected document.
    pub(super) fn reorder_tab(&mut self, source: u64, target: u64, after: bool) {
        if self.documents.reorder(source, target, after) {
            self.editor.tabs.reveal = self.documents.selected_id();
        }
    }

    /// Lay out bounded-width tabs with independent select/close/drag targets;
    /// keep the active or explicitly revealed tab reachable during overflow.
    pub(super) fn tab_strip(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        let active = self.documents.active().map(|d| d.id);
        if active != self.editor.tabs.active {
            self.editor.tabs.reveal = active;
            self.editor.tabs.active = active;
            if ctx.input(|i| i.focused) && self.navigation.accepts_editor_focus() {
                self.focus_editor(ctx);
            }
        }
        let labels = tab_labels(&self.documents);
        let font = egui::TextStyle::Button.resolve(ui.style());
        let mut widths: Vec<f32> = labels
            .iter()
            .map(|label| {
                let width = ui
                    .painter()
                    .layout_no_wrap(label.clone(), font.clone(), palette.text)
                    .size()
                    .x;
                (width + 94.0).clamp(TAB_MIN, TAB_MAX)
            })
            .collect();
        let natural: f32 = self
            .documents
            .iter()
            .enumerate()
            .filter(|(_, d)| self.documents.in_viewport(d.id))
            .map(|(i, _)| widths[i])
            .sum();
        let width = ui.available_width();
        let overflow = natural > width - 34.0;
        let tools_width = if overflow { 90.0 } else { 32.0 };
        let strip_width = (width - tools_width).max(32.0);
        if (self.editor.tabs.width - strip_width).abs() > 0.5 {
            self.editor.tabs.width = strip_width;
            self.editor.tabs.reveal = active;
        }
        for width in &mut widths {
            *width = width.min(strip_width);
        }
        let total: f32 = self
            .documents
            .iter()
            .enumerate()
            .filter(|(_, d)| self.documents.in_viewport(d.id))
            .map(|(i, _)| widths[i])
            .sum();
        let (row, _) = ui.allocate_exact_size(egui::vec2(width, TAB_HEIGHT), Sense::hover());
        ui.painter().rect_filled(row, 0, palette.panel);
        let strip = egui::Rect::from_min_size(row.min, egui::vec2(strip_width, TAB_HEIGHT));
        let tools = egui::Rect::from_min_max(egui::pos2(strip.right(), row.top()), row.max);
        let mut close = None;
        let mut move_tab = None;
        let mut selected = None;
        let mut transfer = None;
        let mut keep = None;
        let destinations = self.editor_tab_destinations();
        let tab_order: Vec<_> = self
            .documents
            .iter()
            .filter(|doc| self.documents.in_viewport(doc.id))
            .map(|doc| doc.id)
            .collect();
        let reveal = self.editor.tabs.reveal.take();
        let old_offset = self.editor.tabs.offset;
        let output = ui
            .scope_builder(egui::UiBuilder::new().max_rect(strip), |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                egui::ScrollArea::horizontal()
                    .id_salt("editor-tabs")
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .horizontal_scroll_offset(old_offset)
                    .max_height(TAB_HEIGHT)
                    .show(ui, |ui| {
                        keyboard::group(ui, "editor-tab-group", |ui| {
                            ui.horizontal(|ui| {
                                for (index, doc) in self
                                    .documents
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, doc)| self.documents.in_viewport(doc.id))
                                {
                                    let is_active = index == self.documents.active_index();
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(widths[index], TAB_HEIGHT),
                                        Sense::hover(),
                                    );
                                    let close_rect = egui::Rect::from_center_size(
                                        egui::pos2(rect.right() - 17.0, rect.center().y),
                                        egui::vec2(24., 24.),
                                    );
                                    let body = egui::Rect::from_min_max(
                                        rect.min,
                                        egui::pos2(close_rect.left() - 2., rect.bottom()),
                                    );
                                    let response = ui.interact(
                                        body,
                                        ui.id().with(("tab", doc.id)),
                                        keyboard::button_sense(
                                            ui,
                                            &format!("Editor tab: {}", labels[index]),
                                            Sense::click_and_drag(),
                                        ),
                                    );
                                    keyboard::target(
                                        ui,
                                        &format!("Editor tab: {}", labels[index]),
                                        &response,
                                    );
                                    if let Some(path) = &doc.path {
                                        ui_probe::value(ui, "editor-tab", &response, path);
                                        if doc.preview_tab() {
                                            ui_probe::value(ui, "editor-preview-tab", &response, path);
                                        }
                                    }
                                    let hovered = rect.contains(
                                        ui.input(|i| i.pointer.hover_pos().unwrap_or_default()),
                                    );
                                    let fill = if is_active {
                                        palette.background
                                    } else if hovered {
                                        palette.hover
                                    } else {
                                        palette.panel
                                    };
                                    let painter =
                                        ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
                                    palette.paint_tab(&painter, rect, fill, is_active);
                                    if response.has_focus() {
                                        painter.rect_stroke(
                                            body.shrink(2.),
                                            2.,
                                            Stroke::new(1.0_f32, palette.accent),
                                            egui::StrokeKind::Inside,
                                        );
                                    }
                                    painter.text(
                                        egui::pos2(rect.left() + 12., rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        file_icon(&doc.name()),
                                        FontId::monospace(11.),
                                        if is_active {
                                            palette.accent
                                        } else {
                                            palette.muted
                                        },
                                    );
                                    let label_rect = egui::Rect::from_min_max(
                                        egui::pos2(rect.left() + 34., rect.top()),
                                        egui::pos2(rect.right() - 50., rect.bottom()),
                                    );
                                    let mut job = egui::text::LayoutJob::simple(
                                        labels[index].clone(),
                                        font.clone(),
                                        if is_active {
                                            palette.text
                                        } else {
                                            palette.muted
                                        },
                                        label_rect.width(),
                                    );
                                    job.wrap.max_rows = 1;
                                    job.wrap.break_anywhere = true;
                                    for section in &mut job.sections {
                                        section.format.italics = doc.preview_tab();
                                    }
                                    let galley = ui.fonts_mut(|f| f.layout_job(job));
                                    painter.galley(
                                        egui::pos2(
                                            label_rect.left(),
                                            rect.center().y - galley.size().y / 2.,
                                        ),
                                        galley,
                                        palette.text,
                                    );
                                    if doc.dirty() {
                                        painter.circle_filled(
                                            egui::pos2(rect.right() - 42., rect.center().y),
                                            3.,
                                            palette.accent,
                                        );
                                    }
                                    let close_response = ui
                                        .interact(
                                            close_rect,
                                            ui.id().with(("close-tab", doc.id)),
                                            Sense::click()
                                                .difference(Sense::focusable_noninteractive()),
                                        )
                                        .on_hover_text(format!(
                                            "Close {} · {} / middle click\n{}",
                                            labels[index],
                                            self.editing_hint("Ctrl+W"),
                                            doc.display_path().unwrap_or("Unsaved file")
                                        ));
                                    if close_response.hovered() {
                                        painter.rect_filled(close_rect, 3, palette.raised);
                                    }
                                    // The close target always occupies the same space, even
                                    // when the dirty marker appears or hover changes.
                                    let color = if close_response.hovered() {
                                        palette.text
                                    } else {
                                        palette.muted
                                    };
                                    let center = close_rect.center();
                                    painter.line_segment(
                                        [
                                            center + egui::vec2(-3., -3.),
                                            center + egui::vec2(3., 3.),
                                        ],
                                        Stroke::new(1.0_f32, color),
                                    );
                                    painter.line_segment(
                                        [
                                            center + egui::vec2(-3., 3.),
                                            center + egui::vec2(3., -3.),
                                        ],
                                        Stroke::new(1.0_f32, color),
                                    );
                                    // A busy window can batch an earlier release with a
                                    // new press. egui hit-tests that click at the latest
                                    // pointer position; don't select a tab while the new
                                    // press is still held and may become a drag.
                                    if response.clicked() && !ui.input(|i| i.pointer.primary_down())
                                    {
                                        selected = Some(index);
                                    }
                                    if keyboard::double_clicked(&response, is_active) {
                                        keep = Some(doc.id);
                                    }
                                    if response.clicked_by(egui::PointerButton::Middle)
                                        || close_response.clicked_by(egui::PointerButton::Middle)
                                        || close_response.clicked()
                                    {
                                        close = Some(doc.id);
                                    }
                                    let response = response.on_hover_text(format!(
                                        "{}{}\nDouble-click to keep open · drag to reorder · middle click to close",
                                        doc.display_path().unwrap_or("Unsaved file"),
                                        if doc.dirty() { "\nUnsaved changes" } else { "" }
                                    ));
                                    response.dnd_set_drag_payload(TabDrag(doc.id));
                                    if let Some(payload) = response.dnd_hover_payload::<TabDrag>()
                                        && payload.0 != doc.id
                                    {
                                        let after = ui.input(|i| {
                                            i.pointer
                                                .hover_pos()
                                                .is_some_and(|p| p.x > rect.center().x)
                                        });
                                        let x = if after { rect.right() } else { rect.left() };
                                        painter.line_segment(
                                            [
                                                egui::pos2(x, rect.top() + 3.),
                                                egui::pos2(x, rect.bottom() - 3.),
                                            ],
                                            Stroke::new(2.0_f32, palette.accent),
                                        );
                                        if let Some(payload) =
                                            response.dnd_release_payload::<TabDrag>()
                                        {
                                            move_tab = Some((payload.0, doc.id, after));
                                        }
                                    }
                                    crate::keyboard::context_menu(&response, |ui| {
                                        if doc.preview_tab() {
                                            let pin = crate::keyboard::button(ui, "Keep open");
                                            ui_probe::button(ui, "editor-tab-keep", &pin);
                                            if pin.clicked() {
                                                keep = Some(doc.id);
                                                ui.close();
                                            }
                                            ui.separator();
                                        }
                                        let position =
                                            tab_order.iter().position(|id| *id == doc.id).unwrap();
                                        for (step, label) in
                                            [(-1_isize, "Move tab left"), (1, "Move tab right")]
                                        {
                                            let neighbor = position
                                                .checked_add_signed(step)
                                                .and_then(|index| tab_order.get(index));
                                            if ui
                                                .add_enabled(
                                                    neighbor.is_some(),
                                                    crate::keyboard::Button::new(label),
                                                )
                                                .clicked()
                                            {
                                                move_tab =
                                                    Some((doc.id, *neighbor.unwrap(), step > 0));
                                                ui.close();
                                            }
                                        }
                                        let detach = crate::keyboard::button(
                                            ui,
                                            "Move to new editor window",
                                        );
                                        ui_probe::button(ui, "editor-tab-detach", &detach);
                                        if detach.clicked() {
                                            transfer = Some((doc.id, None));
                                            ui.close();
                                        }
                                        for (viewport, label) in &destinations {
                                            let move_to = crate::keyboard::button(
                                                ui,
                                                format!("Move to {label}"),
                                            );
                                            ui_probe::button(
                                                ui,
                                                &format!("editor-tab-move:{label}"),
                                                &move_to,
                                            );
                                            if move_to.clicked() {
                                                transfer = Some((doc.id, Some(*viewport)));
                                                ui.close();
                                            }
                                        }
                                        if ui
                                            .add(IconButton::new(Icon::Close, "Close tab"))
                                            .clicked()
                                        {
                                            close = Some(doc.id);
                                            ui.close();
                                        }
                                        if let Some(path) = &doc.path
                                            && ui
                                                .add(IconButton::new(Icon::Copy, "Copy file path"))
                                                .clicked()
                                        {
                                            ctx.copy_text(path.clone());
                                            ui.close();
                                        }
                                    });
                                    if reveal == Some(doc.id) || response.gained_focus() {
                                        ui.scroll_to_rect(rect, Some(Align::Center));
                                    }
                                }
                            });
                        });
                    })
            })
            .inner;
        self.editor.tabs.offset = output.state.offset.x;
        let max_offset = (total - strip_width).max(0.0);
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(tools)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.;
                ui.spacing_mut().button_padding = egui::vec2(2., 2.);
                if overflow {
                    if ui
                        .add_enabled(
                            self.editor.tabs.offset > 0.5,
                            IconButton::icon(Icon::ChevronLeft, "Scroll tabs left")
                                .icon_size(14.)
                                .min_size(egui::vec2(28., TAB_HEIGHT)),
                        )
                        .clicked()
                    {
                        self.editor.tabs.offset =
                            (self.editor.tabs.offset - strip_width * 0.7).max(0.);
                        ctx.request_repaint();
                    }
                    if ui
                        .add_enabled(
                            self.editor.tabs.offset < max_offset - 0.5,
                            IconButton::icon(Icon::ChevronRight, "Scroll tabs right")
                                .icon_size(14.)
                                .min_size(egui::vec2(28., TAB_HEIGHT)),
                        )
                        .clicked()
                    {
                        self.editor.tabs.offset =
                            (self.editor.tabs.offset + strip_width * 0.7).min(max_offset);
                        ctx.request_repaint();
                    }
                }
                icons::overflow(ui, |ui| {
                    ui.set_max_width(420.);
                    egui::ScrollArea::vertical()
                        .max_height(320.)
                        .show(ui, |ui| {
                            for (index, doc) in self
                                .documents
                                .iter()
                                .enumerate()
                                .filter(|(_, doc)| self.documents.in_viewport(doc.id))
                            {
                                if crate::keyboard::selectable_label(
                                    ui,
                                    index == self.documents.active_index(),
                                    format!(
                                        "{}{}",
                                        labels[index],
                                        if doc.dirty() { "  •" } else { "" }
                                    ),
                                )
                                .on_hover_text(doc.path.as_deref().unwrap_or("Unsaved file"))
                                .clicked()
                                {
                                    selected = Some(index);
                                    self.editor.tabs.reveal = Some(doc.id);
                                    ui.close();
                                }
                            }
                        });
                })
                .on_hover_text("All open editors · Ctrl+PageUp / Ctrl+PageDown");
            },
        );
        if let Some(id) = keep
            && let Some(doc) = self.documents.by_id_mut(id)
        {
            doc.keep_open();
        }
        if let Some((id, viewport)) = transfer {
            self.move_editor_tab(id, viewport, ctx);
        }
        if let Some(index) = selected
            && let Some(doc) = self.documents.get(index)
        {
            self.focus_document(doc.id, ctx);
        }
        if let Some((source, target, after)) = move_tab {
            self.reorder_tab(source, target, after);
            ctx.request_repaint();
        }
        if let Some(id) = close {
            self.guarded(Action::CloseTab(id), ctx);
            ctx.request_repaint();
        }
    }
}

/// Add the shortest distinct parent suffix only when basenames collide.
fn tab_labels(documents: &[Document]) -> Vec<String> {
    let names: Vec<_> = documents.iter().map(Document::name).collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for name in &names {
        *counts.entry(name).or_default() += 1;
    }
    documents
        .iter()
        .enumerate()
        .map(|(index, doc)| {
            let name = &names[index];
            if counts[name.as_str()] == 1 {
                return name.clone();
            }
            let peers: Vec<_> = documents
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index && names[*other] == *name)
                .map(|(_, d)| d)
                .collect();
            if peers.is_empty() {
                return name.clone();
            }
            let parent = |path: Option<&str>| {
                path.and_then(|p| std::path::Path::new(p).parent())
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default()
            };
            let path = parent(doc.display_path());
            let suffix = |path: &str, count: usize| {
                path.rsplit('/')
                    .take(count)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join("/")
            };
            for depth in 1..=path.split('/').count() {
                let candidate = suffix(&path, depth);
                if peers
                    .iter()
                    .all(|peer| suffix(&parent(peer.display_path()), depth) != candidate)
                {
                    return format!("{name} · {candidate}");
                }
            }
            format!("{name} · {path}")
        })
        .collect()
}

fn elide(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.into()
    } else {
        text.chars()
            .take(limit.saturating_sub(1))
            .chain(std::iter::once('…'))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn editor() -> (EditorApp, egui::Context) {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        (EditorApp::new(&cc, Startup::default()), ctx)
    }
    #[test]
    fn pending_file_feedback_survives_hidden_explorer_and_clears_after_completion() {
        let directory = tempfile::tempdir().unwrap();
        let probe_path = directory.path().join("status.json");
        let (mut app, ctx) = editor();
        ui_probe::install_at(&ctx, probe_path.clone());
        assert!(app.documents.active().is_none());
        for width in [850., 1380.] {
            for phase in 0..5 {
                match phase {
                    1 => {
                        app.documents.begin_open("book.ipynb".into());
                        app.documents.begin_open("missing.ipynb".into());
                    }
                    2 => {
                        app.workers
                            .workspace(&ctx)
                            .send(WorkspaceEvent::Done {
                                job: Job::Open("missing.ipynb".into()),
                                result: Box::new(Err("read failed".into())),
                            })
                            .unwrap();
                        app.poll(&ctx);
                    }
                    3 => {
                        app.workers
                            .workspace(&ctx)
                            .send(WorkspaceEvent::Done {
                                job: Job::Open("book.ipynb".into()),
                                result: Box::new(Ok(Response {
                                    path: "book.ipynb".into(),
                                    ..Default::default()
                                })),
                            })
                            .unwrap();
                        app.poll(&ctx);
                    }
                    4 => {
                        app.documents.begin_open("cancelled.ipynb".into());
                        app.documents.cancel_opens();
                    }
                    _ => {}
                }
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 560.),
                        )),
                        time: Some(0.25),
                        ..Default::default()
                    },
                    |ctx| app.statusbar(ctx),
                );
                let state: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(&probe_path).unwrap()).unwrap();
                let indicator = state["buttons"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|button| button["name"] == "document-opening");
                assert_eq!(indicator.is_some(), matches!(phase, 1 | 2));
                if let Some(indicator) = indicator {
                    let rect: [f32; 4] = serde_json::from_value(indicator["rect"].clone()).unwrap();
                    assert!(rect[1] >= 533. && rect[3] <= 560.);
                    assert_eq!(rect[2] - rect[0], 14.);
                    assert_eq!(rect[3] - rect[1], 14.);
                    assert!(output.shapes.iter().any(|shape| matches!(
                        &shape.shape, egui::Shape::Path(path) if path.points.len() >= 8
                    )));
                }
            }
        }
    }
    #[test]
    fn duplicate_filenames_use_the_shortest_unique_parent_suffix() {
        let (mut app, _) = editor();
        for path in [
            "/project/api/src/config.py",
            "/project/worker/src/config.py",
            "/project/data/config.py",
            "/project/🦀/main.rs",
        ] {
            app.new_file();
            app.documents.last_mut().unwrap().fixture_content().path = Some(path.into());
        }
        assert_eq!(
            tab_labels(&app.documents),
            [
                "config.py · api/src",
                "config.py · worker/src",
                "config.py · data",
                "main.rs"
            ]
        );
        app.documents[1].fixture_content().path = Some("/project/worker/src/settings.py".into());
        assert_eq!(
            tab_labels(&app.documents),
            [
                "config.py · src",
                "settings.py",
                "config.py · data",
                "main.rs"
            ]
        );
        assert_eq!(elide("🦀你好long.txt", 5), "🦀你好l…");
    }
    #[test]
    fn rearranging_and_closing_tabs_preserves_selection_and_unsaved_buffers() {
        let (mut app, ctx) = editor();
        for text in ["one", "two", "three"] {
            app.new_file();
            app.documents.last_mut().unwrap().fixture_content().text = text.into();
        }
        let ids: Vec<_> = app.documents.iter().map(|d| d.id).collect();
        app.reorder_tab(ids[0], ids[1], true);
        assert_eq!(
            app.documents
                .iter()
                .map(|d| d.text.as_str())
                .collect::<Vec<_>>(),
            ["two", "one", "three"]
        );
        assert_eq!(app.documents[app.documents.active_index()].id, ids[2]);
        app.reorder_tab(ids[2], ids[1], false);
        assert_eq!(app.documents[app.documents.active_index()].id, ids[2]);
        assert_eq!(app.documents.active_index(), 0);
        let before: Vec<_> = app.documents.iter().map(|d| d.id).collect();
        app.reorder_tab(ids[0], u64::MAX, false);
        assert_eq!(
            app.documents.iter().map(|d| d.id).collect::<Vec<_>>(),
            before
        );
        app.guarded(Action::CloseTab(ids[0]), &ctx);
        assert!(matches!(app.pending.as_ref(),Some(Action::CloseTab(id)) if *id == ids[0]));
        assert_eq!(app.documents.len(), 3);
    }

    #[test]
    fn tab_drag_preserves_selection_when_previous_click_and_press_share_a_frame() {
        let (mut app, ctx) = editor();
        for path in ["README.md", "api.toml", "worker.toml"] {
            app.new_file();
            app.documents.last_mut().unwrap().fixture_content().path = Some(path.into());
        }
        let ids: Vec<_> = app.documents.iter().map(|doc| doc.id).collect();
        fn frame(
            app: &mut EditorApp,
            ctx: &egui::Context,
            time: f64,
            events: Vec<egui::Event>,
        ) -> egui::FullOutput {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(850., 560.),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.tab_strip(ui, ctx));
                },
            )
        }
        let output = frame(&mut app, &ctx, 0., vec![]);
        let label = |name: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape
                        && text.galley.text() == name
                    {
                        Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                    } else {
                        None
                    }
                })
                .unwrap()
        };
        let source = label("README.md").center();
        let target = label("api.toml").right_center() + egui::vec2(8., 0.);
        let previous = egui::pos2(820., source.y);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &mut app,
            &ctx,
            0.1,
            vec![egui::Event::PointerMoved(previous)],
        );
        // A busy native window may receive the previous toolbar click and the
        // new tab press together. Hit testing uses the final pointer position.
        frame(
            &mut app,
            &ctx,
            0.2,
            vec![
                button(previous, true),
                button(previous, false),
                egui::Event::PointerMoved(source),
                button(source, true),
            ],
        );
        assert_eq!(
            app.documents[app.documents.active_index()].id,
            ids[2],
            "An ongoing press must not select the drag source"
        );
        frame(
            &mut app,
            &ctx,
            0.3,
            vec![egui::Event::PointerMoved(source + egui::vec2(20., 0.))],
        );
        frame(&mut app, &ctx, 0.4, vec![egui::Event::PointerMoved(target)]);
        frame(&mut app, &ctx, 0.5, vec![button(target, false)]);
        assert_eq!(
            app.documents.iter().map(|doc| doc.id).collect::<Vec<_>>(),
            [ids[1], ids[0], ids[2]]
        );
        assert_eq!(app.documents[app.documents.active_index()].id, ids[2]);
        app.cycle_tab(-1, &ctx);
        assert_eq!(app.documents[app.documents.active_index()].id, ids[0]);
        // A completed click still selects the first tab in its new position.
        // Render the reordered geometry before starting an unrelated gesture.
        frame(&mut app, &ctx, 0.55, vec![]);
        let first = egui::pos2(60., source.y);
        frame(
            &mut app,
            &ctx,
            0.6,
            vec![egui::Event::PointerMoved(first), button(first, true)],
        );
        assert_eq!(app.documents[app.documents.active_index()].id, ids[0]);
        frame(&mut app, &ctx, 0.7, vec![button(first, false)]);
        assert_eq!(app.documents[app.documents.active_index()].id, ids[1]);
    }
    #[test]
    fn tab_navigation_wraps_and_strip_height_stays_fixed_with_long_names() {
        let (mut app, ctx) = editor();
        for index in 0..12 {
            app.new_file();
            app.documents.last_mut().unwrap().fixture_content().path =
                Some(format!("/project/a_very_long_file_name_{index}.txt"));
        }
        app.cycle_tab(1, &ctx);
        assert_eq!(app.documents.active_index(), 0);
        app.cycle_tab(-1, &ctx);
        assert_eq!(app.documents.active_index(), 11);
        for frame in 0..10 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(850., 560.),
                    )),
                    time: Some(frame as f64 * 0.1),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let before = ui.cursor().top();
                        app.tab_strip(ui, ctx);
                        assert!(
                            ui.cursor().top() - before
                                <= TAB_HEIGHT + ui.spacing().item_spacing.y + 1.
                        );
                    });
                },
            );
        }
        assert!(
            app.editor.tabs.offset > 0.,
            "The active last tab must be revealed"
        );
    }
    #[test]
    fn editor_focus_survives_the_pass_after_a_modal_closes() {
        let (mut app, ctx) = editor();
        app.new_file();
        let frame = |time: f64| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(850., 560.),
            )),
            time: Some(time),
            ..Default::default()
        };
        let _ = ctx.run(frame(0.), |ctx| {
            egui::Modal::new(egui::Id::new("previous-dialog")).show(ctx, |ui| {
                ui.label("Open file");
            });
        });
        app.focus_editor(&ctx);
        let _ = ctx.run(frame(0.1), |ctx| app.editor(ctx));
        assert!(
            app.editor.tabs.focus.is_some(),
            "Keep the focus request while the old modal layer blocks input"
        );
        let _ = ctx.run(frame(0.2), |ctx| app.editor(ctx));
        assert!(app.editor.tabs.focus.is_none());
        let mut input = frame(0.3);
        input
            .events
            .push(egui::Event::Text("typing without an extra click".into()));
        let _ = ctx.run(input, |ctx| app.editor(ctx));
        assert_eq!(app.documents[0].text, "typing without an extra click");
    }
}
