//! Window-local document selection and find presentation. The worker owns indexing;
//! snapshots contain immutable Unicode cells, never source edits or host paths.
use super::*;
#[cfg(test)]
mod interaction_tests;
mod selection;
mod worker;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Hit {
    page: usize,
    range: [usize; 2],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Position {
    page: usize,
    byte: usize,
}

#[derive(Default)]
pub(super) struct State {
    worker: Option<worker::Worker>,
    open: bool,
    focus: bool,
    composing: bool,
    query: String,
    case_sensitive: bool,
    revision: u64,
    submitted: Option<(String, bool)>,
    active: Option<Hit>,
    reveal: Option<Hit>,
    jump: Option<usize>,
    selection: Option<(Position, Position)>,
    dragging: bool,
    drag_moved: bool,
    drag_target: Option<(f32, Position)>,
    context_link: Option<pdf::LinkTarget>,
    link_press: Option<(usize, usize)>,
    click: Option<selection::Click>,
    pending_link: Option<(f64, pdf::LinkTarget)>,
    canvas_frame: Option<u64>,
}
impl State {
    fn stop_dragging(&mut self) {
        self.dragging = false;
        self.drag_moved = false;
        self.drag_target = None;
    }
    pub fn stop_worker(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.submitted = None;
        self.active = None;
        self.reveal = None;
        self.selection = None;
        self.context_link = None;
        self.link_press = None;
        self.click = None;
        self.pending_link = None;
        self.stop_dragging();
        self.worker.take().and_then(worker::Worker::stop)
    }
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
    }
    pub fn close_on_escape(&mut self, ctx: &egui::Context) -> bool {
        if self.open && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape))
        {
            self.open = false;
            self.focus = false;
            true
        } else {
            false
        }
    }
    pub fn search_button(&mut self, ui: &mut egui::Ui) {
        let response = ui.add(IconButton::new(Icon::Search, "Find").shortcut("Ctrl+F"));
        ui_probe::button(ui, "pdf-find", &response);
        if response.clicked() {
            self.open();
        }
    }
    pub fn search_ui(&mut self, ui: &mut egui::Ui, format: pdf::Format) {
        if !self.open {
            return;
        }
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            let id = ui.make_persistent_id("pdf-find-input");
            let step =
                if crate::keyboard::text_shortcuts_allowed(ui, id, false, &mut self.composing) {
                    ui.input_mut(|input| {
                        if input.consume_key(egui::Modifiers::SHIFT, Key::Enter) {
                            -1
                        } else if input.consume_key(egui::Modifiers::NONE, Key::Enter) {
                            1
                        } else {
                            0
                        }
                    })
                } else {
                    0
                };
            let input = ui.add(crate::keyboard::named(
                if format == pdf::Format::Pptx {
                    "Find in PowerPoint"
                } else {
                    "Find in PDF"
                },
                crate::text_edit::TextEdit::singleline(&mut self.query)
                    .id(id)
                    // Match navigation handles Enter; IME confirmation must
                    // retain focus rather than taking TextEdit's default exit.
                    .return_key(None)
                    .hint_text(if format == pdf::Format::Pptx {
                        "Find in PowerPoint…"
                    } else {
                        "Find in PDF…"
                    })
                    .desired_width((ui.available_width() - 320.).clamp(120., 320.))
                    .char_limit(1024),
            ));
            ui_probe::button(ui, "pdf-find-input", &input);
            ui_probe::value(ui, "pdf-find-input-value", &input, &self.query);
            if self.focus {
                input.request_focus();
                self.focus = false;
            }
            let sensitive = crate::keyboard::checkbox(ui, &mut self.case_sensitive, "Match case");
            ui_probe::button(ui, "pdf-find-case", &sensitive);
            for (direction, label, name) in [
                (-1, "Previous match", "pdf-find-previous"),
                (1, "Next match", "pdf-find-next"),
            ] {
                let button = ui.add(IconButton::toolbar(
                    if direction < 0 {
                        Icon::ChevronUp
                    } else {
                        Icon::ChevronDown
                    },
                    label,
                ));
                ui_probe::button(ui, name, &button);
                if button.clicked() || step == direction {
                    self.step(direction);
                }
            }
            let (count, searching, indexed, error, limited) = self
                .worker
                .as_ref()
                .map(|worker| {
                    let snapshot = worker.output.lock().unwrap();
                    let current = snapshot.revision == self.revision
                        && self.submitted.as_ref()
                            == Some(&(self.query.clone(), self.case_sensitive));
                    (
                        if current { snapshot.matches.len() } else { 0 },
                        snapshot.searching || !current,
                        snapshot.indexed,
                        snapshot.error.clone(),
                        snapshot.limited,
                    )
                })
                .unwrap_or_default();
            let current = self
                .worker
                .as_ref()
                .and_then(|worker| {
                    worker
                        .output
                        .lock()
                        .unwrap()
                        .matches
                        .iter()
                        .position(|hit| Some(hit) == self.active.as_ref())
                })
                .map_or(0, |i| i + 1);
            let status = ui.label(if self.query.trim().is_empty() {
                "Type to search".into()
            } else {
                format!("{current} / {count}{}", if limited { "+" } else { "" })
            });
            ui_probe::button(ui, &format!("pdf-find-count:{count}"), &status);
            if searching {
                ui.spinner()
                    .on_hover_text(format!("Indexed {indexed} pages"));
            }
            if let Some(error) = error {
                ui.label("Partial results").on_hover_text(error);
            }
            let close = ui.add(IconButton::toolbar(Icon::Close, "Close search · Escape"));
            ui_probe::button(ui, "pdf-find-close", &close);
            if close.clicked() {
                self.open = false;
            }
        });
    }
    fn step(&mut self, direction: i32) {
        if self.submitted.as_ref() != Some(&(self.query.clone(), self.case_sensitive)) {
            return;
        }
        let hit = self.worker.as_ref().and_then(|worker| {
            let snapshot = worker.output.lock().unwrap();
            if snapshot.revision != self.revision || snapshot.matches.is_empty() {
                return None;
            }
            let current = snapshot
                .matches
                .iter()
                .position(|hit| Some(hit) == self.active.as_ref());
            let index = current.map_or(
                if direction < 0 {
                    snapshot.matches.len() - 1
                } else {
                    0
                },
                |index| {
                    (index as i32 + direction).rem_euclid(snapshot.matches.len() as i32) as usize
                },
            );
            Some(snapshot.matches[index].clone())
        });
        if let Some(hit) = hit {
            self.select_match(hit);
        }
    }
    fn select_match(&mut self, hit: Hit) {
        self.jump = Some(hit.page);
        self.selection = None;
        self.stop_dragging();
        self.reveal = Some(hit.clone());
        self.active = Some(hit);
    }
    pub fn update(
        &mut self,
        source: &Arc<pdf::Source>,
        ctx: &egui::Context,
        visible: Vec<usize>,
        keyboard: bool,
        id: u64,
    ) -> Option<usize> {
        let worker = self
            .worker
            .get_or_insert_with(|| worker::Worker::new(source.clone(), ctx.clone()));
        let current_page = visible.first().copied().unwrap_or(1);
        let query = (self.query.clone(), self.case_sensitive);
        if self.submitted.as_ref() != Some(&query) {
            self.revision = self.revision.wrapping_add(1);
            self.submitted = Some(query);
            self.active = None;
            self.reveal = None;
            self.jump = None;
        }
        worker.request(worker::Request {
            visible,
            selection: self
                .selection
                .map(|(a, b)| [a.page.min(b.page), a.page.max(b.page)]),
            query: self.query.clone(),
            case_sensitive: self.case_sensitive,
            revision: self.revision,
            search: self.open,
        });
        let first = {
            let snapshot = worker.output.lock().unwrap();
            if self.open && self.active.is_none() && snapshot.revision == self.revision {
                snapshot.matches.first().cloned()
            } else {
                None
            }
        };
        if let Some(hit) = first {
            self.select_match(hit);
        }
        if keyboard {
            self.close_on_escape(ctx);
            let step = ctx.input_mut(|input| {
                if input.consume_key(egui::Modifiers::SHIFT, Key::F3) {
                    -1
                } else if input.consume_key(egui::Modifiers::NONE, Key::F3) {
                    1
                } else {
                    0
                }
            });
            if step != 0 {
                self.step(step);
            }
            if ctx.memory(|m| m.has_focus(image_view::ImageView::focus_id(id))) {
                if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::A)) {
                    self.select_page(current_page);
                }
                if ctx.input(|input| {
                    input
                        .events
                        .iter()
                        .any(|event| matches!(event, egui::Event::Copy))
                }) && let Some(text) = self.selected_text()
                {
                    ctx.copy_text(text);
                }
            }
        }
        self.jump.take()
    }
    fn select_page(&mut self, page: usize) {
        self.stop_dragging();
        if let Some(text) = self.page(page) {
            self.selection = Some((
                Position { page, byte: 0 },
                Position {
                    page,
                    byte: text.text.len(),
                },
            ));
        }
    }
    fn page(&self, page: usize) -> Option<Arc<pdf::PageText>> {
        self.worker
            .as_ref()?
            .output
            .lock()
            .unwrap()
            .pages
            .get(&page)
            .cloned()
    }
    fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection?;
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        if start == end {
            return None;
        }
        let mut result = String::new();
        for page in start.page..=end.page {
            let text = self.page(page)?;
            let first = if page == start.page { start.byte } else { 0 };
            let last = if page == end.page {
                end.byte
            } else {
                text.text.len()
            };
            if !result.is_empty() {
                result.push('\n');
            }
            result.push_str(text.text.get(first..last)?);
        }
        Some(result)
    }
    fn open_link(&mut self, ctx: &egui::Context, target: &pdf::LinkTarget) {
        match target {
            pdf::LinkTarget::Url(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            pdf::LinkTarget::Page(page) => self.jump = Some(*page),
        }
    }
    /// Once per canvas, route wheel input during a selection drag and scroll
    /// near its edges. ScrollArea otherwise suppresses wheel input while a
    /// widget owns the pointer. The returned motion also drives single-page turns.
    pub fn begin_frame(&mut self, ui: &egui::Ui) -> Option<egui::Vec2> {
        self.drag_target = None;
        let frame = ui.ctx().cumulative_frame_nr();
        if !ui.is_enabled() || self.canvas_frame.is_some_and(|last| frame > last + 1) {
            self.click = None;
            self.pending_link = None;
            self.stop_dragging();
        }
        self.canvas_frame = Some(frame);
        let click_distance = ui
            .ctx()
            .options(|options| options.input_options.max_click_dist);
        ui.input(|input| {
            self.drag_moved |= self.dragging
                && input
                    .pointer
                    .total_drag_delta()
                    .is_some_and(|delta| delta.length() > click_distance);
            if input.pointer.any_pressed()
                || input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::Key { pressed: true, .. }))
            {
                self.pending_link = None;
            }
            if self.drag_moved
                || (input.pointer.any_pressed()
                    && input
                        .pointer
                        .interact_pos()
                        .is_some_and(|point| !ui.clip_rect().contains(point)))
            {
                self.click = None;
            }
        });
        if !self.dragging || self.selection.is_none() || !ui.is_enabled() {
            return None;
        }
        let (scroll, page_scroll) = ui.input_mut(|input| {
            if !input.pointer.primary_down()
                || input.pointer.button_pressed(egui::PointerButton::Primary)
                || input.pointer.middle_down()
            {
                return None;
            }
            let point = input.pointer.interact_pos()?;
            // Merely holding a click near a margin must not scroll or turn slides.
            let auto = if self.drag_moved {
                edge_scroll(point, ui.clip_rect(), input.stable_dt)
            } else {
                egui::Vec2::ZERO
            };
            let mut wheel = egui::Vec2::ZERO;
            if !input.modifiers.ctrl && !input.modifiers.command && !input.modifiers.alt {
                wheel = std::mem::take(&mut input.smooth_scroll_delta);
            }
            Some((
                auto + wheel,
                if ui.clip_rect().contains(point) {
                    wheel
                } else {
                    auto + wheel
                },
            ))
        })?;
        if scroll != egui::Vec2::ZERO {
            ui.scroll_with_delta_animation(scroll, egui::style::ScrollAnimation::none());
            ui.ctx().request_repaint();
        }
        Some(page_scroll)
    }
    /// Attach interaction to the existing canvas response, preserving one focus
    /// identity and preventing the scroll container from stealing selection drags.
    pub fn paint(
        &mut self,
        ui: &mut egui::Ui,
        page: usize,
        rect: egui::Rect,
        response: &egui::Response,
        format: pdf::Format,
    ) {
        let Some(text) = self.page(page) else {
            return;
        };
        let pointer = ui.ctx().input(|input| input.pointer.clone());
        let mut hovered_link = None;
        for (index, link) in text.links.iter().enumerate() {
            let bounds = egui::Rect::from_min_max(
                rect.min + egui::vec2(link.rect[0] * rect.width(), link.rect[1] * rect.height()),
                rect.min + egui::vec2(link.rect[2] * rect.width(), link.rect[3] * rect.height()),
            )
            .intersect(ui.clip_rect());
            if !bounds.is_positive() {
                continue;
            }
            ui_probe::region(ui, &format!("pdf-link:{page}:{index}"), response, || {
                Some(bounds)
            });
            if response.hovered()
                && pointer
                    .hover_pos()
                    .is_some_and(|point| bounds.contains(point))
            {
                hovered_link = Some(link.target.clone());
                response.clone().on_hover_text(link.target.label());
                if ui.is_enabled() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    if pointer.button_pressed(egui::PointerButton::Primary)
                        && (response.is_pointer_button_down_on() || response.clicked())
                    {
                        self.link_press = Some((page, index));
                    }
                }
            }
        }
        if response.secondary_clicked() {
            self.context_link = hovered_link.clone();
        }
        let cell_rect = |cell: &pdf::TextCell| {
            egui::Rect::from_min_max(
                rect.min + egui::vec2(cell.rect[0] * rect.width(), cell.rect[1] * rect.height()),
                rect.min + egui::vec2(cell.rect[2] * rect.width(), cell.rect[3] * rect.height()),
            )
        };
        let nearest_cell = |point: egui::Pos2| {
            text.cells.iter().min_by(|a, b| {
                cell_rect(a)
                    .distance_sq_to_pos(point)
                    .total_cmp(&cell_rect(b).distance_sq_to_pos(point))
            })
        };
        let nearest = |point: egui::Pos2| {
            if point.y < rect.top() {
                return 0;
            }
            if point.y > rect.bottom() {
                return text.text.len();
            }
            nearest_cell(point)
                .map(|cell| {
                    let offset = point - cell_rect(cell).center();
                    let direction = egui::vec2(
                        cell.direction[0] * rect.width(),
                        cell.direction[1] * rect.height(),
                    );
                    if offset.dot(direction) < 0. {
                        cell.range[0]
                    } else {
                        cell.range[1]
                    }
                })
                .unwrap_or(0)
        };
        if ui.is_enabled()
            && !text.cells.is_empty()
            && ((pointer.button_pressed(egui::PointerButton::Primary)
                && response.is_pointer_button_down_on())
                || (!self.dragging
                    && (response.clicked()
                        || response.drag_started_by(egui::PointerButton::Primary))))
            && let Some(origin) = pointer.press_origin().or(response.interact_pointer_pos())
            && rect.contains(origin)
        {
            let byte = nearest(origin);
            self.selection = Some((Position { page, byte }, Position { page, byte }));
            self.dragging = pointer.primary_down();
            self.drag_moved = false;
            if self.dragging {
                ui.ctx().request_repaint();
            }
        }
        let drag_point = pointer
            .interact_pos()
            .map(|point| ui.clip_rect().clamp(point));
        if ui.is_enabled()
            && self.dragging
            && let Some(point) = drag_point
            && (pointer.primary_down() || pointer.button_released(egui::PointerButton::Primary))
            && self
                .drag_target
                .is_none_or(|(distance, _)| rect.distance_sq_to_pos(point) < distance)
            && self.selection.is_some()
        {
            self.drag_target = Some((
                rect.distance_sq_to_pos(point),
                Position {
                    page,
                    byte: nearest(point),
                },
            ));
        }
        if ui.is_enabled()
            && response.clicked_by(egui::PointerButton::Primary)
            && !pointer.primary_down()
        {
            let changed = self.dragging
                && self
                    .selection
                    .zip(self.drag_target)
                    .is_some_and(|((anchor, _), (_, head))| anchor != head);
            let clicks = ui.input(|input| {
                input
                    .events
                    .iter()
                    .filter_map(|event| match event {
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            ..
                        } if rect.intersect(response.interact_rect).contains(*pos) => Some(*pos),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            });
            let options = ui.ctx().options(|options| options.input_options);
            let mut count = 0;
            for point in clicks {
                count = selection::Click::count(
                    &mut self.click,
                    page,
                    point,
                    ui.input(|input| input.time),
                    options,
                );
            }
            if count >= 2
                && let Some(point) = pointer.interact_pos()
                && let Some(cell) = nearest_cell(point)
            {
                let [start, end] = if count >= 3 {
                    selection::line(&text.text, cell.range[0])
                } else {
                    selection::word(&text.text, cell.range[0])
                };
                self.selection =
                    Some((Position { page, byte: start }, Position { page, byte: end }));
                self.stop_dragging();
            } else if changed {
                // A short drag can cross a glyph boundary without exceeding egui's click threshold.
                self.pending_link = None;
            } else if count == 1
                && let Some((pressed_page, index)) = self.link_press
                && pressed_page == page
                && let Some(target) = hovered_link.as_ref()
                && text
                    .links
                    .get(index)
                    .is_some_and(|link| &link.target == target)
            {
                let over_text = pointer.interact_pos().is_some_and(|point| {
                    nearest_cell(point).is_some_and(|cell| cell_rect(cell).contains(point))
                });
                if over_text {
                    // Give a second click the native double-click interval before following linked text.
                    self.pending_link = Some((
                        ui.input(|input| input.time) + options.max_double_click_delay,
                        target.clone(),
                    ));
                    ui.ctx().request_repaint_after(Duration::from_secs_f64(
                        options.max_double_click_delay,
                    ));
                } else {
                    self.open_link(ui.ctx(), target);
                }
            }
        }
        if rect
            .intersect(ui.clip_rect())
            .contains(pointer.hover_pos().unwrap_or(egui::Pos2::ZERO))
            && !text.cells.is_empty()
            && hovered_link.is_none()
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        let hits = self
            .worker
            .as_ref()
            .map(|worker| {
                let snapshot = worker.output.lock().unwrap();
                if self.open && snapshot.revision == self.revision {
                    snapshot
                        .matches
                        .iter()
                        .filter(|hit| hit.page == page)
                        .cloned()
                        .collect::<Vec<_>>()
                } else {
                    vec![]
                }
            })
            .unwrap_or_default();
        for hit in hits {
            let active = Some(&hit) == self.active.as_ref();
            paint_range(
                ui,
                &text,
                hit.range,
                &cell_rect,
                if active {
                    egui::Color32::from_rgba_unmultiplied(255, 155, 0, 115)
                } else {
                    egui::Color32::from_rgba_unmultiplied(255, 215, 0, 75)
                },
            );
            if self.reveal.as_ref() == Some(&hit)
                && let Some(cell) = text.cells.iter().find(|cell| cell.range[1] > hit.range[0])
            {
                ui.scroll_to_rect(cell_rect(cell).expand(20.), None);
                self.reveal = None;
            }
        }
        if let Some((a, b)) = self.selection {
            let (start, end) = if a <= b { (a, b) } else { (b, a) };
            if (start.page..=end.page).contains(&page) {
                let range = [
                    if page == start.page { start.byte } else { 0 },
                    if page == end.page {
                        end.byte
                    } else {
                        text.text.len()
                    },
                ];
                paint_range(
                    ui,
                    &text,
                    range,
                    &cell_rect,
                    egui::Color32::from_rgba_unmultiplied(40, 120, 245, 85),
                );
            }
        }
        ui_probe::button(ui, &format!("pdf-text-ready:{page}"), response);
        ui_probe::region(ui, "pdf-text-viewport", response, || Some(ui.clip_rect()));
        ui_probe::region(ui, &format!("pdf-text-bounds:{page}"), response, || {
            text.cells.iter().map(&cell_rect).reduce(|a, b| a.union(b))
        });
        // Only bounded, borrowed values reach the opt-in hashing probe; never
        // reconstruct a multi-page selection during ordinary frame rendering.
        if let Some((a, b)) = self.selection
            && a.page == page
            && b.page == page
            && a.byte.abs_diff(b.byte) <= 64 * 1024
        {
            ui_probe::value(
                ui,
                "pdf-selection",
                response,
                &text.text[a.byte.min(b.byte)..a.byte.max(b.byte)],
            );
        }
        if let Some((a, b)) = self.selection {
            ui_probe::button(
                ui,
                &format!(
                    "pdf-selection-pages:{}:{}",
                    a.page.min(b.page),
                    a.page.max(b.page)
                ),
                response,
            );
        }
        if !format.supports_text() && self.context_link.is_none() {
            return;
        }
        let menu = response.context_menu(|ui| {
            if let Some(target) = self.context_link.clone() {
                let open = crate::keyboard::button(ui, "Open link");
                ui_probe::button(ui, "pdf-open-link", &open);
                if open.clicked() {
                    self.open_link(ui.ctx(), &target);
                    ui.close();
                }
                if let pdf::LinkTarget::Url(url) = target {
                    let copy = crate::keyboard::button(ui, "Copy link address");
                    ui_probe::button(ui, "pdf-copy-link", &copy);
                    if copy.clicked() {
                        ui.ctx().copy_text(url);
                        ui.close();
                    }
                }
                ui.separator();
            }
            if !format.supports_text() {
                return;
            }
            let selected = self.selected_text();
            if ui
                .add_enabled(
                    selected.is_some(),
                    crate::keyboard::Button::new("Copy").shortcut_text("Ctrl+C"),
                )
                .clicked()
            {
                if let Some(text) = selected {
                    ui.ctx().copy_text(text);
                }
                ui.close();
            }
            let label = if format == pdf::Format::Pptx {
                "Select slide text"
            } else {
                "Select page text"
            };
            if crate::keyboard::button(ui, label).clicked() {
                self.select_page(page);
                ui.close();
            }
        });
        if menu.is_none() {
            self.context_link = None;
        }
    }
    pub fn end_frame(&mut self, ctx: &egui::Context) {
        // All visible pages contribute a hit before the endpoint is committed.
        // A stationary pointer over a later page must not keep toggling it.
        if let Some((_, next)) = self.drag_target.take()
            && let Some((_, end)) = &mut self.selection
            && *end != next
        {
            *end = next;
            ctx.request_repaint();
        }
        if !ctx.input(|input| input.pointer.primary_down()) {
            self.link_press = None;
            self.stop_dragging();
        }
        if self
            .pending_link
            .as_ref()
            .is_some_and(|(deadline, _)| ctx.input(|input| input.time) >= *deadline)
        {
            let (_, target) = self.pending_link.take().unwrap();
            self.open_link(ctx, &target);
            ctx.request_repaint();
        }
    }
}

/// Pointer distance into the edge band controls speed; elapsed frame time
/// keeps dragging equally fast at different refresh rates and bounds stalls.
fn edge_scroll(point: egui::Pos2, viewport: egui::Rect, dt: f32) -> egui::Vec2 {
    let axis = |position: f32, start: f32, end: f32| {
        let band = 32_f32.min((end - start) * 0.25).max(1.);
        ((start + band - position) / band).clamp(0., 1.)
            - ((position - (end - band)) / band).clamp(0., 1.)
    };
    egui::vec2(
        axis(point.x, viewport.left(), viewport.right()),
        axis(point.y, viewport.top(), viewport.bottom()),
    ) * (720. * dt.clamp(0., 0.05))
}

fn paint_range(
    ui: &egui::Ui,
    text: &pdf::PageText,
    range: [usize; 2],
    rect: &impl Fn(&pdf::TextCell) -> egui::Rect,
    color: egui::Color32,
) {
    if range[0] == range[1] {
        return;
    }
    let first = text.cells.partition_point(|cell| cell.range[1] <= range[0]);
    for cell in text.cells[first..]
        .iter()
        .take_while(|cell| cell.range[0] < range[1])
    {
        let rect = rect(cell).intersect(ui.clip_rect());
        if rect.is_positive() {
            ui.painter().rect_filled(rect, 1, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_hover_click_page_navigation_and_selection_drag_share_the_canvas() {
        for format in [pdf::Format::Pdf, pdf::Format::Pptx, pdf::Format::Docx] {
            check_link_interaction(format);
        }
    }

    fn check_link_interaction(format: pdf::Format) {
        let ctx = egui::Context::default();
        let mut state = State {
            worker: Some(worker::Worker::fixture(worker::Snapshot {
                pages: [(
                    1,
                    Arc::new(pdf::PageText {
                        text: if format.supports_text() {
                            "Linked text".into()
                        } else {
                            String::new()
                        },
                        cells: if format.supports_text() {
                            vec![pdf::TextCell {
                                range: [0, 11],
                                rect: [0.1, 0.1, 0.4, 0.3],
                                direction: [1., 0.],
                            }]
                        } else {
                            vec![]
                        },
                        links: vec![pdf::PageLink {
                            rect: [0.1, 0.1, 0.4, 0.3],
                            target: pdf::LinkTarget::Url("https://example.com".into()),
                        }],
                    }),
                )]
                .into(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let mut time = 0.;
        let mut frame = |state: &mut State, events| {
            time += 0.1;
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400., 400.),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let rect =
                            egui::Rect::from_min_size(egui::pos2(20., 20.), egui::vec2(300., 300.));
                        let response = ui.allocate_rect(
                            rect,
                            if format.supports_text() {
                                egui::Sense::click_and_drag()
                            } else {
                                egui::Sense::click()
                            },
                        );
                        state.paint(ui, 1, rect, &response, format);
                        state.end_frame(ctx);
                    });
                },
            )
        };
        let point = egui::pos2(70., 70.);
        let button = |point, pressed| egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(&mut state, vec![]);
        let hover = frame(&mut state, vec![egui::Event::PointerMoved(point)]);
        assert_eq!(
            hover.platform_output.cursor_icon,
            egui::CursorIcon::PointingHand
        );
        frame(&mut state, vec![button(point, true)]);
        let clicked = frame(&mut state, vec![button(point, false)]);
        let opened = |output: &egui::FullOutput| {
            output.platform_output.commands.iter().any(|command| matches!(command,egui::OutputCommand::OpenUrl(url) if url.url=="https://example.com"))
        };
        let mut did_open = opened(&clicked);
        for _ in 0..4 {
            did_open |= opened(&frame(&mut state, vec![]));
        }
        assert!(did_open);

        frame(&mut state, vec![button(point, true)]);
        let end = egui::pos2(130., 70.);
        frame(&mut state, vec![egui::Event::PointerMoved(end)]);
        let dragged = frame(&mut state, vec![button(end, false)]);
        assert!(
            dragged
                .platform_output
                .commands
                .iter()
                .all(|command| !matches!(command, egui::OutputCommand::OpenUrl(_)))
        );
        assert_eq!(state.selected_text().is_some(), format.supports_text());

        let worker = state.worker.as_ref().unwrap();
        Arc::get_mut(worker.output.lock().unwrap().pages.get_mut(&1).unwrap())
            .unwrap()
            .links[0]
            .target = pdf::LinkTarget::Page(2);
        frame(&mut state, vec![egui::Event::PointerMoved(point)]);
        frame(&mut state, vec![button(point, true)]);
        frame(&mut state, vec![button(point, false)]);
        for _ in 0..4 {
            frame(&mut state, vec![]);
        }
        assert_eq!(state.jump, Some(2));
    }

    #[test]
    fn selection_survives_wheel_scrolling_and_auto_scrolls_until_release() {
        let ctx = egui::Context::default();
        let mut state = State {
            worker: Some(worker::Worker::fixture(worker::Snapshot {
                pages: ["One", "Two", "Three"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, text)| {
                        (
                            index + 1,
                            Arc::new(pdf::PageText {
                                text: text.into(),
                                cells: vec![pdf::TextCell {
                                    range: [0, text.len()],
                                    rect: [0.1, 0.1, 0.3, 0.2],
                                    direction: [1., 0.],
                                }],
                                links: vec![],
                            }),
                        )
                    })
                    .collect(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let mut time = 0.;
        let mut frame = |state: &mut State, events| {
            time += 1. / 60.;
            let mut offset = egui::Vec2::ZERO;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(500., 300.),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        offset = egui::ScrollArea::both()
                            .auto_shrink([false, false])
                            .scroll_source(egui::scroll_area::ScrollSource {
                                drag: false,
                                ..Default::default()
                            })
                            .show(ui, |ui| {
                                state.begin_frame(ui);
                                ui.set_min_size(egui::vec2(450., 1050.));
                                for page in 1..=3 {
                                    let rect = egui::Rect::from_min_size(
                                        ui.min_rect().min
                                            + egui::vec2(0., (page - 1) as f32 * 350.),
                                        egui::vec2(400., 300.),
                                    );
                                    if rect.intersects(ui.clip_rect()) {
                                        let response = ui.interact(
                                            rect,
                                            egui::Id::new(page),
                                            Sense::click_and_drag(),
                                        );
                                        state.paint(ui, page, rect, &response, pdf::Format::Pdf);
                                    }
                                }
                            })
                            .state
                            .offset;
                    });
                },
            );
            state.end_frame(&ctx);
            offset
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut state, vec![]);
        let start = egui::pos2(50., 55.);
        for _ in 0..2 {
            frame(
                &mut state,
                vec![egui::Event::PointerMoved(start), button(start, true)],
            );
            frame(&mut state, vec![button(start, false)]);
        }
        assert_eq!(
            state.selected_text().as_deref(),
            Some("One"),
            "Double-click must retain the whole word"
        );
        frame(
            &mut state,
            vec![egui::Event::PointerMoved(start), button(start, true)],
        );
        assert!(
            state.dragging,
            "Pressing text must anchor selection before moving"
        );
        let end = egui::pos2(140., 55.);
        frame(&mut state, vec![egui::Event::PointerMoved(end)]);
        assert!(state.dragging);
        let mut scrolled = frame(
            &mut state,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -350.),
                modifiers: egui::Modifiers::NONE,
            }],
        );
        for _ in 0..60 {
            if state.selected_text().as_deref() == Some("One\nTwo") {
                break;
            }
            scrolled = frame(&mut state, vec![]);
        }
        assert!(scrolled.y > 0., "Wheel input was lost during selection");
        assert_eq!(state.selection.unwrap().0, Position { page: 1, byte: 0 });
        assert_eq!(state.selected_text().as_deref(), Some("One\nTwo"));
        let edge = egui::pos2(200., 291.);
        let before = frame(&mut state, vec![egui::Event::PointerMoved(edge)]);
        let mut after = before;
        for _ in 0..40 {
            after = frame(&mut state, vec![]);
        }
        assert!(
            after.y > before.y,
            "Holding the pointer at the edge did not scroll"
        );
        assert_eq!(state.selected_text().as_deref(), Some("One\nTwo\nThree"));
        let released = frame(&mut state, vec![button(edge, false)]);
        assert!(!state.dragging);
        assert_eq!(
            frame(&mut state, vec![]),
            released,
            "Releasing the button did not stop scrolling"
        );
    }

    #[test]
    fn edge_scrolling_has_bounded_speed_and_does_not_scroll_in_the_middle() {
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 300.));
        assert_eq!(
            edge_scroll(viewport.center(), viewport, 1.),
            egui::Vec2::ZERO
        );
        let up = edge_scroll(egui::pos2(200., -100.), viewport, 1. / 60.);
        let down = edge_scroll(egui::pos2(200., 400.), viewport, 1. / 60.);
        assert!(up.y > 0. && down.y < 0.);
        assert_eq!(up, -down);
        assert!((edge_scroll(egui::pos2(200., -100.), viewport, 10.) - up * 3.).length() < 0.001);
    }

    #[test]
    fn find_enter_confirms_ime_before_navigating_and_disabled_fields_keep_their_keys() {
        let ctx = egui::Context::default();
        let first = Hit {
            page: 1,
            range: [0, 1],
        };
        let second = Hit {
            page: 2,
            range: [0, 1],
        };
        let mut state = State {
            open: true,
            focus: true,
            query: "字".into(),
            revision: 1,
            submitted: Some(("字".into(), false)),
            active: Some(first.clone()),
            worker: Some(worker::Worker::fixture(worker::Snapshot {
                revision: 1,
                matches: vec![first.clone(), second.clone()],
                ..Default::default()
            })),
            ..Default::default()
        };
        let mut frame = |events, enabled| {
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.add_enabled_ui(enabled, |ui| state.search_ui(ui, pdf::Format::Pdf));
                    });
                },
            );
            state.submitted = Some((state.query.clone(), state.case_sensitive));
            state.active.clone()
        };
        let enter = |modifiers| {
            [true, false]
                .into_iter()
                .map(|pressed| egui::Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                })
                .collect::<Vec<_>>()
        };
        frame(vec![], true);
        frame(vec![egui::Event::Ime(egui::ImeEvent::Enabled)], true);
        frame(
            vec![egui::Event::Ime(egui::ImeEvent::Preedit("字".into()))],
            true,
        );
        let mut confirming = vec![egui::Event::Ime(egui::ImeEvent::Commit("字".into()))];
        confirming.extend(enter(egui::Modifiers::NONE));
        assert_eq!(
            frame(confirming, true),
            Some(first.clone()),
            "IME confirmation changed the active match"
        );
        assert_eq!(frame(enter(egui::Modifiers::NONE), true), Some(second));
        assert_eq!(
            frame(enter(egui::Modifiers::SHIFT), true),
            Some(first.clone())
        );
        assert_eq!(frame(enter(egui::Modifiers::NONE), false), Some(first));
    }
}
