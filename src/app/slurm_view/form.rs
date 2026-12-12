//! Resource request form. Allocation owners are created without opening a shell.
use super::*;

#[cfg(test)]
mod tests;

impl EditorApp {
    /// Open the allocation form using this project's saved scheduler defaults.
    pub(in crate::app) fn open_slurm(&mut self, ctx: &egui::Context) {
        self.slurm.draft = self.workbench.slurm_allocation().clone();
        self.slurm.form_error.clear();
        self.slurm.keep = false;
        self.sessions.confirm = None;
        self.set_dialog(Dialog::Slurm);
        self.refresh_slurm(None, ctx);
    }

    /// Validate requested resources and queue an explicit allocation on the selected project host.
    pub(in crate::app) fn slurm_dialog(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        let top = ui.cursor().top();
        layout::heading(
            ui,
            "Slurm allocation",
            "Reserve compute resources for terminals, notebooks, debugging or model servers.",
            palette,
        );
        let host = self
            .session_remote()
            .map(|r| format!("SSH · {}", r.profile.endpoint()))
            .unwrap_or_else(|| "LOCAL HOST".into());
        ui.add(egui::Label::new(palette.tag(&host)).truncate())
            .on_hover_text(&host);
        ui.add_space(8.);
        let ready = self.terminal_creation_ready();
        let labels = ["Create allocation", "Close"];
        let spacing = ui.spacing().item_spacing;
        let stacked = labels
            .iter()
            .map(|label| layout::button_width(ui, label))
            .sum::<f32>()
            + 2. * spacing.x
            > ui.available_width();
        let control_height = layout::control_height(ui);
        // Reserve the actual action rows before sizing the sole scroll area.
        // Errors, expanded options and short viewports cannot displace the footer.
        let actions_height = if stacked {
            2. * control_height + spacing.y
        } else {
            control_height
        };
        let footer_height = actions_height + 3. * spacing.y + 8.;
        let body_height =
            (ctx.content_rect().height() - 64. - (ui.cursor().top() - top) - footer_height).max(1.);
        let form = egui::ScrollArea::vertical()
            .id_salt("allocation-form")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .auto_shrink([false, true])
            .min_scrolled_height(body_height)
            .max_height(body_height)
            .show(ui, |ui| self.slurm_allocation_form(ui));
        ui.separator();
        ui.add_space(8.);
        let action_width = if stacked { ui.available_width() } else { 0. };
        let action_layout = if stacked {
            Layout::top_down(Align::Min)
        } else {
            Layout::left_to_right(Align::Center)
        };
        // A horizontal scope otherwise centres controls in all remaining height.
        // Bound both footer variants to their measured rows, even in a tall modal.
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), actions_height),
            action_layout,
            |ui| {
                let create = ui.add_enabled(
                    ready,
                    crate::keyboard::Button::new(
                        RichText::new(labels[0]).color(palette.background).strong(),
                    )
                    .fill(palette.accent)
                    .min_size(egui::vec2(action_width, control_height)),
                );
                super::super::ui_probe::button(ui, "slurm-create", &create);
                if create.clicked() {
                    let settings = self.slurm.draft.clone();
                    match settings.validate() {
                        Ok(()) => {
                            self.workbench.save_slurm_allocation(settings.clone());
                            self.request_session(
                                self.slurm.keep,
                                super::super::sessions::Start::Allocation(settings),
                                self.session_plan(),
                                ctx,
                            );
                            if self.sessions.starting {
                                if self.dialog == Dialog::SlurmModel {
                                    self.models.allocation_submitted();
                                }
                                self.dialog = Dialog::None;
                            }
                        }
                        Err(error) => {
                            self.slurm.form_error = error.to_string();
                            let mut state = form.state;
                            state.offset.y = form.content_size.y;
                            state.store(ctx, form.id);
                            ctx.request_repaint();
                        }
                    }
                }
                let close = ui.add(
                    crate::keyboard::Button::new(labels[1])
                        .min_size(egui::vec2(action_width, control_height)),
                );
                super::super::ui_probe::button(ui, "slurm-close", &close);
                if close.clicked() {
                    self.dialog = Dialog::None;
                }
            },
        );
    }

    /// Scrollable fields and feedback; all creation actions live in the fixed footer.
    fn slurm_allocation_form(&mut self, ui: &mut egui::Ui) {
        let palette = self.themes.active().palette;
        if !self.slurm.error.is_empty() {
            let error = ui.colored_label(palette.error, &self.slurm.error);
            ui_probe::button(ui, "slurm-scheduler-error", &error);
        }
        layout::section(ui, "Resources", palette, |ui| {
            let draft = &mut self.slurm.draft;
            let compact = ui.available_width() < 460.;
            egui::Grid::new("slurm-resource-counts")
                .num_columns(if compact { 2 } else { 4 })
                .spacing([12., 6.])
                .show(ui, |ui| {
                    for (label, probe, value, minimum, enabled) in [
                        ("CPUs per node", "slurm-cpus", &mut draft.cpus, 1, true),
                        (
                            "GPUs (total)",
                            "slurm-gpus",
                            &mut draft.gpus,
                            0,
                            draft.gres.trim().is_empty(),
                        ),
                    ] {
                        layout::field_label(ui, label, false);
                        let response = ui.add_enabled(
                            enabled,
                            crate::keyboard::named(
                                label,
                                egui::DragValue::new(value).range(minimum..=65536),
                            ),
                        );
                        super::super::ui_probe::button(ui, probe, &response);
                        if compact {
                            ui.end_row();
                        }
                    }
                    if !compact {
                        ui.end_row();
                    }
                });
            egui::Grid::new("slurm-resources")
                .num_columns(if compact { 1 } else { 2 })
                .spacing([12., 6.])
                .show(ui, |ui| {
                    for (label, value, hint) in [
                        (
                            "Time (H or H:MM)",
                            &mut draft.time,
                            "2 or 2:30; full Slurm time also accepted",
                        ),
                        (
                            "Memory (GB/node)",
                            &mut draft.memory,
                            "80; explicit units such as 80000M also accepted",
                        ),
                    ] {
                        layout::field_label(ui, label, compact);
                        ui.add(crate::keyboard::named(
                            label,
                            layout::text_input(ui, value)
                                .hint_text(hint)
                                .char_limit(1024)
                                .desired_width(ui.available_width().max(1.)),
                        ));
                        ui.end_row();
                    }
                });
            ui.small("CPU and memory requests apply to each node. The GPU count is for the whole allocation.");
            if !draft.gres.trim().is_empty() {
                ui.horizontal_wrapped(|ui| {
                    let label = ui.add(
                        egui::Label::new(
                            RichText::new(format!("Custom GRES per node: {}", draft.gres.trim()))
                                .small(),
                        )
                        .wrap(),
                    );
                    super::super::ui_probe::button(ui, "slurm-gres-override", &label);
                    let clear = ui.add(crate::keyboard::Button::outlined("Use GPU total"));
                    super::super::ui_probe::button(ui, "slurm-use-gpu-total", &clear);
                    if clear.clicked() {
                        draft.gres.clear();
                    }
                });
            }
            let advanced =
                crate::keyboard::collapsing(ui, "Advanced resources / site settings", |ui| {
                    egui::Grid::new("slurm-advanced")
                        .num_columns(if compact { 1 } else { 2 })
                        .spacing([12., 6.])
                        .show(ui, |ui| {
                            for (label, value, hint) in [
                                ("Partition", &mut draft.partition, "Site default"),
                                ("Account", &mut draft.account, "Site default"),
                                ("QoS", &mut draft.qos, "Site default"),
                                ("Reservation", &mut draft.reservation, "None"),
                                (
                                    "GRES per node",
                                    &mut draft.gres,
                                    "Optional gpu:a100:2; replaces the total GPU field",
                                ),
                                (
                                    "Node features",
                                    &mut draft.constraint,
                                    "Optional --constraint value",
                                ),
                            ] {
                                layout::field_label(ui, label, compact);
                                ui.add(crate::keyboard::named(
                                    label,
                                    layout::text_input(ui, value)
                                        .hint_text(hint)
                                        .char_limit(1024)
                                        .desired_width(ui.available_width().max(1.)),
                                ));
                                ui.end_row();
                            }
                            layout::field_label(ui, "Nodes", compact);
                            ui.add(crate::keyboard::named(
                                "Nodes",
                                egui::DragValue::new(&mut draft.nodes).range(1..=4096),
                            ));
                            ui.end_row();
                        });
                    ui.label("Launch executables / site wrappers");
                    ui.label("salloc");
                    ui.add(crate::keyboard::named(
                        "salloc executable",
                        layout::text_input(ui, &mut draft.allocator),
                    ));
                    ui.label("srun");
                    ui.add(crate::keyboard::named(
                        "srun executable",
                        layout::text_input(ui, &mut draft.runner),
                    ));
                });
            super::super::ui_probe::button(ui, "slurm-advanced", &advanced.header_response);
            self.slurm_settings_ui(ui);
        });
        let keep = crate::keyboard::checkbox(ui, &mut self.slurm.keep, "Keep after disconnect")
            .on_hover_text("Keep this allocation after closing RODE or disconnecting. Otherwise it is released when the last RODE allocation view disconnects. Closing a terminal or kernel does not release it.");
        super::super::ui_probe::button(ui, "slurm-keep", &keep);
        if !self.slurm.form_error.is_empty() {
            ui.colored_label(palette.error, &self.slurm.form_error);
        }
    }
}
