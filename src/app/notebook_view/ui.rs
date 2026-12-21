//! Notebook toolbar, cell editors and virtualized output presentation.
//!
//! Editors grow to fit their source. Only the notebook owns scrolling; cached
//! cell heights skip offscreen layouts without creating nested scroll areas.

use super::*;

impl EditorApp {
    /// Render cell controls, growing source editors and bounded outputs. Defer run/host
    /// actions until the document borrow ends so rendering never directly launches a process.
    pub(in crate::app) fn notebook_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        let index = self.documents.active_index();
        let Some(mut view) = self
            .documents
            .get_mut(index)
            .and_then(|d| d.take_notebook())
        else {
            return false;
        };
        if self.python_environments().is_none() && self.python_environment_error().is_empty() {
            self.refresh_environment(false, ctx);
        }
        view.pictures(ctx);
        let palette = self.themes.active().palette;
        let font_size = self.font_size;
        let mut jobs = Vec::new();
        let mut image_export = None;
        let mut image_copy = None;
        let mut widget_messages = vec![];
        let widgets_live = view.session.kernel().is_some_and(Kernel::widgets_connected);
        view.render.widgets.begin();
        let copying_image = self.notebook_clipboard.busy();
        let mut changed = false;
        let mut link = None;
        let focus = if view.render.source_mode {
            false
        } else {
            self.take_editor_focus(ui, ctx).is_some()
        };
        if focus {
            view.render.focus = Some(view.render.active);
        }
        let id = self.documents[index].id;
        let path = self.documents[index]
            .path
            .clone()
            .unwrap_or_else(|| self.join_root("untitled.ipynb"));
        let mut action = self.notebook_toolbar(ui, ctx, index, &mut view);
        if !view.render.source_mode {
            // Unconsumed horizontal input at a plot's edge must not become
            // vertical notebook scrolling in the enclosing single-axis area.
            ui.style_mut().always_scroll_the_only_direction = false;
            let mut visible = HashSet::new();
            // Cached heights can shrink when execution clears old output.
            // Keep revealing a pending source target until it actually renders.
            // Reading Markdown has no source editor, so its initial focus intent
            // must not continually reset ordinary scrolling.
            let pending_focus = view.render.focus.and_then(|uid| {
                view.book.cells.iter().position(|cell| {
                    cell.uid == uid
                        && (cell.kind() != "markdown"
                            || view
                                .render
                                .cells
                                .get(&uid)
                                .is_some_and(|state| !state.previewing))
                })
            });
            if pending_focus.is_some() {
                ctx.request_repaint();
            }
            let reveal =
                pending_focus.or_else(|| view.render.reveal.then(|| view.active_index()).flatten());
            view.render.reveal = false;
            let scroll_offset = reveal.map(|at| {
                view.book.cells[..at]
                    .iter()
                    .map(|c| {
                        view.render
                            .cells
                            .get(&c.uid)
                            .map(|c| c.height)
                            .unwrap_or(ESTIMATED_CELL_HEIGHT)
                    })
                    .sum::<f32>()
            });
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(("notebook", id))
                // Commit geometry corrections before wheel input, so scrolling
                // cannot cancel a queued correction or animate back to old content.
                .animated(false)
                .auto_shrink([false, false]);
            if let Some(y) = scroll_offset {
                scroll = scroll.vertical_scroll_offset(y);
            }
            let themes = &self.themes;
            let focus_cell = view.render.focus;
            let selection = view.render.selection;
            let running_uid = view.session.kernel().and_then(Kernel::running_uid);
            scroll.show_viewport(ui, |ui, viewport| {
                ui.spacing_mut().item_spacing.y = 0.;
                // Preserve the first visible cell and the reader's offset in it
                // when a preceding cell is remeasured (images, output or wrapping).
                // Explicit navigation owns its requested position instead.
                let anchor = if reveal.is_none() {
                    let mut bottom = 0.;
                    view.book.cells.iter().position(|cell| {
                        bottom += view.render.cells.get(&cell.uid).map_or(ESTIMATED_CELL_HEIGHT, |state| state.height);
                        bottom > viewport.top()
                    })
                } else {
                    None
                };
                let mut anchor_shift = 0.;
                let mut y = 0.;
                let cell_count = view.book.cells.len();
                for at in 0..cell_count {
                    let uid = view.book.cells[at].uid;
                    let height = view.render.cells.entry(uid).or_default().height;
                    if y + height < viewport.top() - 60. || y > viewport.bottom() + 60. {
                        ui.add_space(height);
                        y += height;
                        continue;
                    }
                    visible.insert(uid);
                    let top = ui.cursor().top();
                    let active = view.render.active == uid;
                    let running = running_uid == Some(uid);
                    let cell = &mut view.book.cells[at];
                    let state = view.render.cells.get_mut(&uid).unwrap();
                    let reading = cell.kind() == "markdown" && state.previewing;
                    let frame = egui::Frame::new()
                        .fill(if reading { palette.background } else if active || running { palette.raised } else { palette.panel })
                        .stroke(if reading { Stroke::NONE } else { Stroke::new(1_f32, if active || running { palette.accent } else { palette.border }) })
                        .inner_margin(egui::Margin::symmetric(8, if reading { 3 } else { 8 }))
                        .outer_margin(egui::Margin::symmetric(10, if reading { 2 } else { 5 }));
                    frame.show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.push_id(("notebook-cell", id, uid), |ui| {
                            let mut controls = |ui: &mut egui::Ui| {
                                if ui.add(crate::keyboard::Button::new(format!("Cell {}", at + 1))
                                    .selected(active).frame(false).min_size(egui::vec2(52., 28.))).clicked()
                                {
                                    view.render.active = uid;
                                    view.render.focus = Some(uid);
                                }
                                let mut kind = cell.kind().to_owned();
                                crate::keyboard::ComboBox::new("kind", "Cell type").width(108.).selected_text(&kind)
                                    .show_ui(ui, |ui| {
                                        for value in ["code", "markdown", "raw"] {
                                            crate::keyboard::selectable_value(ui, &mut kind, value.into(), value);
                                        }
                                    });
                                if kind != cell.kind() { action = Some(Action::Kind(at, kind)); }
                                if cell.kind() == "code" {
                                    if ui.add_enabled(!view.session.kernel().is_some_and(Kernel::busy),
                                        IconButton::new(Icon::Play, "Run").min_size(egui::vec2(68., 28.)))
                                        .on_hover_text("Run cell").clicked()
                                    {
                                        view.render.active = uid;
                                        action = Some(Action::Run(false));
                                    }
                                } else if cell.kind() == "markdown" {
                                    if ui.add(crate::keyboard::Button::new(if state.previewing { "Edit" } else { "Preview" })
                                        .min_size(egui::vec2(68., 28.))).clicked()
                                    {
                                        state.previewing = !state.previewing;
                                        view.render.active = uid;
                                        view.render.focus = Some(uid);
                                    }
                                } else {
                                    ui.allocate_space(egui::vec2(68., 28.));
                                }
                                if ui.add_enabled(at > 0, crate::keyboard::Button::new("Up"))
                                    .on_hover_text("Move cell up").clicked()
                                { action = Some(Action::Move(at, -1)); }
                                if ui.add_enabled(at + 1 < cell_count, crate::keyboard::Button::new("Down"))
                                    .on_hover_text("Move cell down").clicked()
                                { action = Some(Action::Move(at, 1)); }
                                if crate::keyboard::button(ui, "Delete").on_hover_text("Delete cell").clicked()
                                { action = Some(Action::Delete(at)); }
                                if cell.kind() == "code" {
                                    if crate::keyboard::button(ui, "Clear").on_hover_text("Clear cell outputs").clicked()
                                    { action = Some(Action::Clear(Some(at))); }
                                    if running {
                                        let indicator = ui.label(RichText::new("Running [*]").strong().color(palette.accent))
                                            .on_hover_text("This cell is currently executing");
                                        ui_probe::button(ui, &format!("notebook-running-cell:{uid}"), &indicator);
                                    } else {
                                        ui.label(palette.tag(format!("[{}]", cell.data["execution_count"].as_u64()
                                            .map(|n| n.to_string()).unwrap_or_default())))
                                            .on_hover_text("Execution count");
                                    }
                                }
                            };
                            let edit = if reading {
                                markdown_header(ui, uid, at + 1, active)
                            } else {
                                cell_toolbar(ui, &mut controls);
                                false
                            };
                            if edit {
                                view.render.active = uid;
                                view.render.focus = Some(uid);
                                state.previewing = false;
                            }
                            ui.add_space(if reading { 2. } else { 8. });
                            if cell.kind() == "markdown" && state.previewing {
                                let preview = state.preview.get_or_insert_with(|| markdown::Preview::new_notebook(view.images.clone()));
                                let mut embedded = HashMap::new();
                                let mut attachment_data = HashMap::new();
                                if let Some(attachments) = cell.data["attachments"].as_object() {
                                    for (name, bundle) in attachments {
                                        if let Some((data, path)) = image_bundle(bundle) {
                                            let key = format!("attachment:{name}");
                                            embedded.insert(key.clone(), key.clone());
                                            attachment_data.insert(key, (data, path));
                                        }
                                    }
                                }
                                let requests = preview.prepare_embedded(cell.version, &path, &cell.source, &embedded);
                                if let Some((version, dimensions)) = &state.markdown_images
                                    && *version == cell.version
                                {
                                    preview.reserve_image_dimensions(dimensions);
                                }
                                state.markdown_images = Some((cell.version, preview.image_dimensions()));
                                let token = preview.token;
                                let cancel = preview.cancelled();
                                for (uri, target) in requests {
                                    jobs.push(PictureJob {
                                        target: Target::Markdown { uid, token, uri },
                                        encoded: attachment_data.get(&target).cloned(),
                                        path: target,
                                        cancel: cancel.clone()
                                    });
                                }
                                link = preview.inline_ui(ui, font_size, palette).or(link.take());
                            } else {
                                let language = match cell.kind() {
                                    "code" => view.book.data["metadata"]["language_info"]["name"].as_str().unwrap_or("python"),
                                    "markdown" => "Markdown",
                                    _ => "text",
                                };
                                let selected = selection.filter(|(owner, _, _)| *owner == uid)
                                    .map(|(_, start, end)| (start, end));
                                let edit = source::Editor { themes, document: id, font_size, palette }
                                    .show(ui, cell, language, focus_cell == Some(uid), selected);
                                if selected.is_some() { view.render.selection = None; }
                                if focus_cell == Some(uid) { view.render.focus = None; }
                                if edit.focused { view.render.active = uid; }
                                if edit.submitted && edit.error.is_none() {
                                    action = Some(if cell.kind() == "code" {
                                        Action::RunNext
                                    } else {
                                        Action::Advance(at)
                                    });
                                }
                                if let Some(error) = edit.error { view.render.error = error.into(); }
                                changed |= edit.changed;
                            }
                            if cell.kind() == "code" {
                                state.image_views.retain(|index, presentation| {
                                    cell.outputs().get(*index).is_some_and(|output| presentation.matches(output))
                                });
                                for (output_index, output) in cell.outputs().iter().take(state.output_limit).enumerate() {
                                    ui.add_space(6.);
                                    if output["data"][widgets::VIEW].is_object() {
                                        for request in view.render.widgets.show(ui, output, widgets_live, &mut jobs, copying_image) {
                                            match request {
                                                widgets::Action::Send { id, data } => widget_messages.push((id, data)),
                                                widgets::Action::Image(action, bundle) => {
                                                    match export::ImageExport::capture(id, &path, at + 1, output_index + 1, &bundle) {
                                                        Ok(snapshot) => match action {
                                                            output_image::Action::Save => image_export = Some(snapshot),
                                                            output_image::Action::Copy => image_copy = Some(snapshot),
                                                        },
                                                        Err(error) => view.render.error = error.to_string(),
                                                    }
                                                }
                                            }
                                        }
                                    } else if export::is_image_bundle(&output["data"]) {
                                        let key = (uid, output_index);
                                        if view.render.pictures.get(&key).is_some_and(|cached| !cached.identity.matches(output)) {
                                            view.render.pictures.remove(&key);
                                        }
                                        if !view.render.pictures.contains_key(&key) && view.render.pictures.len() < 16 {
                                            let Some((data, image_path)) = image_bundle(&output["data"]) else {
                                                ui.label("Image output exceeds its preview limit or has invalid data; the original is preserved.");
                                                continue;
                                            };
                                            view.render.pictures.insert(key, CachedPicture {
                                                identity: output_image::Identity::new(output, cell.outputs_version),
                                                picture: Picture::Pending,
                                            });
                                            jobs.push(PictureJob {
                                                target: Target::Output { uid, generation: cell.outputs_version, index: output_index },
                                                encoded: Some((data, image_path)),
                                                path: String::new(),
                                                cancel: Arc::new(AtomicBool::new(false))
                                            });
                                        }
                                        let identity = view.render.pictures.get(&key)
                                            .map(|cached| cached.identity.clone())
                                            .unwrap_or_else(|| output_image::Identity::new(output, cell.outputs_version));
                                        let presentation = state.image_views.entry(output_index)
                                            .or_insert_with(|| output_image::Presentation::new(identity));
                                        let content = match view.render.pictures.get_mut(&key).map(|cached| &mut cached.picture) {
                                            Some(Picture::Ready(image)) => output_image::Content::Ready(image),
                                            Some(Picture::Error(error)) => output_image::Content::Error(error),
                                            Some(Picture::Pending) => output_image::Content::Pending,
                                            None => output_image::Content::Deferred,
                                        };
                                        // Metadata and controls survive offscreen texture eviction.
                                        let requested = ui.push_id(("output-image", uid, presentation.identity.generation, output_index), |ui| {
                                            presentation.show(ui, content, at + 1, uid, output_index, copying_image)
                                        }).inner;
                                        if let Some(requested) = requested {
                                            match export::ImageExport::capture(id, &path, at + 1, output_index + 1, &output["data"]) {
                                                Ok(snapshot) => match requested {
                                                    output_image::Action::Save => image_export = Some(snapshot),
                                                    output_image::Action::Copy => image_copy = Some(snapshot),
                                                },
                                                Err(error) => view.render.error = error.to_string(),
                                            }
                                        }
                                    } else {
                                        let text = output_text(output);
                                        let color = if output["output_type"] == "error" || output["name"] == "stderr" { palette.error } else { palette.text };
                                        ui.add(egui::Label::new(RichText::new(text).monospace().color(color)).wrap().selectable(true));
                                    }
                                }
                                if cell.outputs().len() > state.output_limit {
                                    let more = crate::keyboard::button(ui, format!("Show more outputs ({} remaining)", cell.outputs().len() - state.output_limit));
                                    ui_probe::button(ui, &format!("notebook-more-outputs:{uid}"), &more);
                                    if more.clicked() { state.output_limit = state.output_limit.saturating_add(64); }
                                }
                            }
                        });
                    });
                    if !reading { ui.push_id(("insert-cell", id, uid), |ui| {
                        egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 18, top: 4, bottom: 8 })
                            .show(ui, |ui| {
                                cell_toolbar(ui, |ui| {
                                    if crate::keyboard::button(ui, "+ Code cell").on_hover_text("Insert a code cell here").clicked()
                                    { action = Some(Action::Add("code", at + 1)); }
                                    let markdown = crate::keyboard::button(ui, "+ Markdown cell").on_hover_text("Insert a text cell here");
                                    ui_probe::button(ui, &format!("notebook-insert-markdown:{at}"), &markdown);
                                    if markdown.clicked()
                                    { action = Some(Action::Add("markdown", at + 1)); }
                                });
                            });
                    }); }
                    // Reading cells can be shorter than a source editor. Their
                    // cached extent must match the allocated height so repeated
                    // short sections do not accumulate scroll/reveal drift.
                    state.height = (ui.cursor().top() - top).max(if reading { 1. } else { 60. });
                    if anchor.is_some_and(|anchor| at < anchor) {
                        anchor_shift += state.height - height;
                    }
                    y += state.height;
                }
                if anchor_shift.abs() > 0.5 {
                    ui.scroll_with_delta(egui::vec2(0., -anchor_shift));
                    ctx.request_repaint();
                }
            });
            for (uid, state) in &mut view.render.cells {
                if !visible.contains(uid) {
                    state.preview = None;
                }
            }
            view.render.pictures.retain(|(uid, index), cached| {
                visible.contains(uid)
                    && view
                        .book
                        .cells
                        .iter()
                        .find(|cell| cell.uid == *uid)
                        .and_then(|cell| cell.outputs().get(*index))
                        .is_some_and(|output| cached.identity.matches(output))
            });
            if let Some(selected_action) = action.take() {
                match selected_action {
                    Action::Add(kind, at) => {
                        if view.book.cells.len() < notebook::MAX_CELLS {
                            let cell = Cell::new(kind);
                            view.render.active = cell.uid;
                            view.render.focus = Some(cell.uid);
                            view.render.cells.entry(cell.uid).or_default().previewing = false;
                            view.book.cells.insert(at, cell);
                            view.render.reveal = true;
                            changed = true;
                        } else {
                            view.render.error = "Notebook is limited to 1024 cells.".into();
                        }
                    }
                    Action::Delete(at) => {
                        let uid = view.book.cells.remove(at).uid;
                        view.render.cells.remove(&uid);
                        view.invalidate_pictures(uid);
                        view.render.active = view
                            .book
                            .cells
                            .get(at)
                            .or_else(|| view.book.cells.last())
                            .map(|c| c.uid)
                            .unwrap_or(0);
                        changed = true;
                    }
                    Action::Move(at, delta) => {
                        let to = at.saturating_add_signed(delta);
                        view.book.cells.swap(at, to);
                        changed = true;
                    }
                    Action::Kind(at, kind) => {
                        view.book.cells[at].change_kind(&kind);
                        changed = true;
                    }
                    Action::Clear(at) => {
                        let cell = at.and_then(|at| view.book.cells.get(at)).map(|cell| {
                            cell.data["id"]
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| format!("uid:{}", cell.uid))
                        });
                        if let Some(kernel) = view.session.kernel_mut()
                            && let Err(error) = kernel.clear_outputs(cell)
                        {
                            view.render.error = error.to_string();
                        }
                        for (index, cell) in view.book.cells.iter_mut().enumerate() {
                            if at.is_none() || at == Some(index) {
                                cell.clear_outputs();
                            }
                        }
                        view.render.pictures.clear();
                        view.render.display_ids.clear();
                        changed = true;
                    }
                    Action::Kernel => match view.book.set_kernel(&view.session.kernel_name) {
                        Ok(()) => {
                            view.stop("Kernel changed · Run to start");
                            changed = true;
                        }
                        Err(e) => view.render.error = e.to_string(),
                    },
                    Action::Interrupt => {
                        if let Some(kernel) = view.session.kernel_mut()
                            && let Err(e) = kernel.interrupt()
                        {
                            view.render.error = e.to_string();
                        }
                    }
                    Action::Shutdown => {
                        view.stop("Kernel shut down · Run to restart");
                    }
                    Action::Advance(at) => {
                        view.render.active = view.book.cells[at].uid;
                        if view.book.cells[at].kind() == "markdown" {
                            view.render
                                .cells
                                .entry(view.render.active)
                                .or_default()
                                .previewing = true;
                        }
                        view.focus_next_cell();
                        ctx.request_repaint();
                    }
                    other => action = Some(other),
                }
            }
            if changed {
                view.sync(&mut self.documents[index]);
            }
        }
        view.render.widgets.end(&view.book);
        for (id, data) in widget_messages {
            if let Some(kernel) = view.session.kernel_mut()
                && let Err(error) = kernel.widget(id, data)
            {
                view.render.error = error.to_string();
            }
        }
        let source = view.render.source_mode;
        ui_probe::notebook(
            ctx,
            &view.book,
            view.session.execution_blocked(),
            source,
            !self.documents[index].dirty() && !self.documents[index].saving,
        );
        self.notebook_picture_jobs(&view, jobs, ctx);
        self.documents[index].restore_notebook(view);
        if let Some(snapshot) = image_export {
            self.set_dialog(Dialog::NotebookImage(Box::new(snapshot)));
        }
        if let Some(snapshot) = image_copy {
            self.copy_notebook_image(snapshot, ctx);
        }
        match action {
            Some(Action::Run(all)) => self.run_notebook(all, ctx),
            Some(Action::RunNext) => self.run_notebook_next(ctx),
            Some(Action::Restart) => self.restart_notebook(ctx),
            Some(Action::Source) => self.toggle_notebook_source(ctx),
            Some(Action::RetryShutdown) => self.notebook_shutdowns.retry_failed(),
            _ => {}
        }
        if let Some(link) = link {
            if link.starts_with("https://")
                || link.starts_with("http://")
                || link.starts_with("mailto:")
            {
                ctx.open_url(egui::OpenUrl::new_tab(link));
            } else {
                self.notify("Use the explorer to open local notebook links.", false);
            }
        }
        !source
    }
}

/// Keep reading controls to one visible, keyboard-accessible Edit button. Cell
/// type and structural actions use the existing toolbar once source editing opens.
fn markdown_header(ui: &mut egui::Ui, uid: u64, number: usize, active: bool) -> bool {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = ui.text_style_height(&egui::TextStyle::Small) + 4.;
        ui.horizontal(|ui| {
            let color = if active {
                ui.visuals().selection.stroke.color
            } else {
                ui.visuals().weak_text_color()
            };
            ui.label(RichText::new(format!("Cell {number}")).small().color(color));
            let edit = crate::keyboard::small_button(ui, "Edit");
            ui_probe::button(ui, &format!("notebook-markdown-edit:{uid}"), &edit);
            edit.clicked()
        })
        .inner
    })
    .inner
}

fn cell_toolbar(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        // Set the row height before layout so selectors, labels and buttons share a centre line.
        ui.spacing_mut().interact_size.y = ui.spacing().interact_size.y.max(28.);
        ui.spacing_mut().button_padding = egui::vec2(8., 4.);
        ui.spacing_mut().item_spacing = egui::vec2(6., 6.);
        ui.horizontal_wrapped(add_contents);
    });
}

// Borrow strings/lines so a 100 MiB retained result never becomes a 100 MiB
// temporary allocation just to render its first few visible kilobytes.
fn text_parts(value: &Value) -> Option<Box<dyn Iterator<Item = &str> + '_>> {
    match value {
        Value::String(text) => Some(Box::new(std::iter::once(text.as_str()))),
        Value::Array(lines) => Some(Box::new(lines.iter().filter_map(Value::as_str))),
        _ => None,
    }
}
pub(super) fn output_text(output: &Value) -> String {
    let parts: Box<dyn Iterator<Item = &str> + '_> = match output["output_type"].as_str().unwrap_or("") {
        "stream" => text_parts(&output["text"]).unwrap_or_else(|| Box::new(std::iter::empty())),
        "error" if output["traceback"].as_array().is_some_and(|lines| !lines.is_empty()) => {
            Box::new(output["traceback"].as_array().unwrap().iter().filter_map(Value::as_str)
                .flat_map(|line| [line, "\n"]))
        }
        "error" => Box::new([output["ename"].as_str().unwrap_or("Error"), ": ", output["evalue"].as_str().unwrap_or("")].into_iter()),
        _ => text_parts(&output["data"]["text/plain"]).or_else(|| text_parts(&output["data"]["text/markdown"]))
            .unwrap_or_else(|| Box::new(std::iter::once("[Rich output has no supported text/PNG/JPEG/GIF representation; its data is preserved.]"))),
    };
    let mut result = String::new();
    let mut raw = parts.flat_map(str::chars);
    let mut clipped = false;
    {
        // Bound both visible text and scanning of invisible escape sequences.
        let mut chars = raw.by_ref().take(64 * 1024).peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if chars.next() == Some('[') {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
            } else if !c.is_control() || "\n\t\r".contains(c) {
                result.push(c);
            }
            if result.len() >= 64 * 1024 {
                clipped = true;
                break;
            }
        }
    }
    if clipped || raw.next().is_some() {
        result
            .push_str("\n[Output display limited to 64 KiB; full output remains in the notebook.]");
    }
    result
}
