//! Interface scale, transparency, theme menus and immediate preference updates.
//!
//! Interface and syntax choices remain separate; their writes share the normal
//! preference merge path and do not alter document contents or editor font size.

use super::*;

impl EditorApp {
    /// Reflow all editor windows without changing their text, cursor or undo identity.
    pub(super) fn toggle_word_wrap(&mut self, ctx: &egui::Context) {
        self.word_wrap = !self.word_wrap;
        self.word_wrap_save_pending = true;
        self.focus_editor_in(self.command_editor(ctx), ctx);
        let viewports = ctx.input(|input| input.raw.viewports.keys().copied().collect::<Vec<_>>());
        for viewport in viewports {
            ctx.request_repaint_of(viewport);
        }
    }

    /// Merge only a changed wrap preference; idle frames do not rewrite it.
    pub(super) fn persist_word_wrap(
        &mut self,
        storage: Option<&mut (dyn eframe::Storage + 'static)>,
    ) {
        if !std::mem::take(&mut self.word_wrap_save_pending) {
            return;
        }
        if let Some(storage) = storage {
            storage.set_string("word_wrap", self.word_wrap.to_string());
            storage.flush();
        } else {
            self.notify("Word wrap changed, but could not be saved.", true);
        }
    }

    /// Apply a finite 50–200% interface zoom rounded to one percentage point;
    /// invalid input resets to 100%. Mark the new value for persistence.
    pub(super) fn set_ui_scale(&mut self, scale: f32, ctx: &egui::Context) {
        self.ui_scale = if scale.is_finite() {
            (scale.clamp(0.5, 2.0) * 100.).round() / 100.
        } else {
            1.0
        };
        ctx.set_zoom_factor(self.ui_scale);
        self.ui_scale_save_pending = true;
    }

    /// Queue a changed interface scale in preference storage; report unavailable storage
    /// without undoing the already applied zoom.
    pub(super) fn persist_ui_scale(
        &mut self,
        storage: Option<&mut (dyn eframe::Storage + 'static)>,
    ) {
        if !std::mem::take(&mut self.ui_scale_save_pending) {
            return;
        }
        if let Some(storage) = storage {
            storage.set_string("ui_scale", self.ui_scale.to_string());
            storage.flush();
        } else {
            self.notify("Interface scale changed, but could not be saved.", true);
        }
    }

    /// Render discrete zoom actions and presets; completed clicks close the menu
    /// before scaling moves its controls on the next frame.
    pub(super) fn ui_scale_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let percent = (self.ui_scale * 100.).round() as u16;
        // Scaling moves every widget. Use completed clicks and close the menu
        // before the next frame applies the zoom, rather than dragging a
        // control whose geometry changes underneath the pointer.
        menus::submenu(
            ui,
            Icon::Settings,
            &format!("Interface scale: {percent}%"),
            |ui| {
                ui.small("Relative to system display scaling");
                for (icon, label, step, enabled) in [
                    (
                        Icon::ChevronLeft,
                        "Smaller (5%)",
                        -0.05,
                        self.ui_scale > 0.5,
                    ),
                    (Icon::ChevronRight, "Larger (5%)", 0.05, self.ui_scale < 2.0),
                ] {
                    let response = ui.add_enabled(enabled, IconButton::new(icon, label));
                    ui_probe::button(
                        ui,
                        if step < 0. {
                            "interface-smaller"
                        } else {
                            "interface-larger"
                        },
                        &response,
                    );
                    if response.clicked() {
                        self.execute_command(Command::UiScaleStep(step), ctx);
                        ui.close();
                    }
                }
                ui.separator();
                for preset in [50, 75, 90, 100, 110, 125, 150, 175, 200] {
                    let label = if preset == 100 {
                        "100% (system default)".into()
                    } else {
                        format!("{preset}%")
                    };
                    let response = crate::keyboard::selectable_label(ui, percent == preset, label);
                    ui_probe::button(ui, &format!("interface-scale-{preset}"), &response);
                    if response.clicked() {
                        self.set_ui_scale(f32::from(preset) / 100., ctx);
                        ui.close();
                    }
                }
                ui.separator();
                let definition = Command::UiScaleReset.definition();
                let reset = ui.add(
                    IconButton::new(definition.icon, definition.label)
                        .shortcut(&self.command_hint(Command::UiScaleReset)),
                );
                ui_probe::button(ui, "interface-reset", &reset);
                if reset.clicked() {
                    self.execute_command(Command::UiScaleReset, ctx);
                    ui.close();
                }
            },
        );
    }

    /// Render interface-theme choices and apply only an explicit changed selection.
    pub(super) fn theme_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut selected = self.themes.active().id.clone();
        egui::ScrollArea::vertical()
            .max_height(280.0)
            .show(ui, |ui| {
                for entry in &self.themes.entries {
                    let response = crate::keyboard::radio_value(
                        ui,
                        &mut selected,
                        entry.id.clone(),
                        &entry.name,
                    );
                    ui_probe::button(ui, &format!("interface-theme:{}", entry.id), &response);
                }
            });
        if selected != self.themes.active().id {
            self.select_theme(&selected, ctx);
            ui.close();
        }
    }

    /// Render the independent syntax-theme selector without changing interface colors.
    pub(super) fn syntax_theme_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut selected = self.themes.active_syntax().id.clone();
        ui.label(RichText::new("Syntax colors and styles").small());
        egui::ScrollArea::vertical()
            .id_salt("syntax-theme-choices")
            .max_height(280.)
            .show(ui, |ui| {
                for entry in &self.themes.syntax_entries {
                    crate::keyboard::radio_value(ui, &mut selected, entry.id.clone(), &entry.name);
                }
            });
        if selected != self.themes.active_syntax().id {
            self.select_syntax_theme(&selected, ctx);
            ui.close();
        }
    }

    /// Share interface and syntax choices between the footer and other appearance menus.
    pub(super) fn appearance_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(RichText::new("Interface theme").small());
        self.theme_menu(ui, ctx);
        ui.separator();
        icons::submenu(ui, Icon::Palette, "Syntax highlighting", |ui| {
            self.syntax_theme_menu(ui, ctx)
        });
        self.transparency_menu(ui, ctx);
    }

    /// The same saved opacity controls serve the footer and View menu.
    /// Window surfaces and floating UI have independent opacity; foreground
    /// colors and inputs retain their normal styling.
    pub(super) fn transparency_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        menus::submenu(ui, Icon::Palette, "Window transparency", |ui| {
            let palette = self.themes.active().palette;
            for (label, name, opacity, apply) in [
                (
                    "Menus and popups",
                    "popup-opacity",
                    palette.popup_opacity,
                    Self::set_popup_opacity as fn(&mut Self, f32, &egui::Context),
                ),
                (
                    "Background opacity",
                    "background-opacity",
                    palette.background_opacity,
                    Self::set_background_opacity,
                ),
            ] {
                let mut percent = opacity * 100.;
                ui.label(label);
                let slider = ui.add(crate::keyboard::named(
                    label,
                    egui::Slider::new(&mut percent, 0.0..=100.0)
                        .step_by(1.)
                        .fixed_decimals(0)
                        .suffix("%"),
                ));
                ui_probe::button(ui, name, &slider);
                if slider.changed() {
                    apply(self, percent / 100., ctx);
                }
            }
            ui.small("Text and controls stay opaque");
            let image = crate::keyboard::button(ui, "Background image…");
            ui_probe::button(ui, "background-image-settings", &image);
            if image.clicked() {
                self.set_dialog(Dialog::BackgroundSettings);
                ui.close();
            }
            let reset = crate::keyboard::button(ui, "Restore opaque backgrounds");
            ui_probe::button(ui, "background-opacity-reset", &reset);
            if reset.clicked() {
                self.set_background_opacity(1., ctx);
                self.set_popup_opacity(1., ctx);
                ui.close();
            }
        });
    }

    /// Apply a user opacity edit and queue its preference delta together.
    pub(super) fn set_background_opacity(&mut self, opacity: f32, ctx: &egui::Context) {
        self.themes.set_background_opacity(opacity, ctx);
        self.background_opacity_save_pending = true;
    }

    /// Apply a floating-UI opacity edit without changing native-window opacity.
    pub(super) fn set_popup_opacity(&mut self, opacity: f32, ctx: &egui::Context) {
        self.themes.set_popup_opacity(opacity, ctx);
        self.popup_opacity_save_pending = true;
    }

    /// Apply a known interface theme and mark its preference for saving; expose errors as notices.
    pub(super) fn select_theme(&mut self, id: &str, ctx: &egui::Context) {
        match self.themes.select(id, ctx) {
            Ok(()) => {
                self.status = format!("Theme: {}", self.themes.active().name);
                self.theme_save_pending = true;
            }
            Err(error) => self.notify(error.to_string(), true),
        }
    }

    /// Apply a known syntax theme and queue its independent saved selection.
    pub(super) fn select_syntax_theme(&mut self, id: &str, ctx: &egui::Context) {
        match self.themes.select_syntax(id, ctx) {
            Ok(()) => {
                self.status = format!("Syntax theme: {}", self.themes.active_syntax().name);
                self.syntax_save_pending = true;
            }
            Err(error) => self.notify(error.to_string(), true),
        }
    }

    /// Queue only changed appearance keys and request a storage flush.
    /// Unavailable storage is reported while the in-memory theme remains applied.
    pub(super) fn persist_theme_choice(
        &mut self,
        storage: Option<&mut (dyn eframe::Storage + 'static)>,
    ) {
        if !self.theme_save_pending
            && !self.syntax_save_pending
            && !self.background_opacity_save_pending
            && !self.popup_opacity_save_pending
        {
            return;
        }
        let save_ui = std::mem::take(&mut self.theme_save_pending);
        let save_syntax = std::mem::take(&mut self.syntax_save_pending);
        let save_opacity = std::mem::take(&mut self.background_opacity_save_pending);
        let save_popups = std::mem::take(&mut self.popup_opacity_save_pending);
        if let Some(storage) = storage {
            if save_ui {
                storage.set_string(theme::STORAGE_KEY, self.themes.active().id.clone());
            }
            if save_syntax {
                storage.set_string(
                    theme::syntax::STORAGE_KEY,
                    self.themes.active_syntax().id.clone(),
                );
            }
            if save_opacity {
                storage.set_string(
                    theme::OPACITY_STORAGE_KEY,
                    self.themes.active().palette.background_opacity.to_string(),
                );
            }
            if save_popups {
                storage.set_string(
                    theme::POPUP_OPACITY_STORAGE_KEY,
                    self.themes.active().palette.popup_opacity.to_string(),
                );
            }
            storage.flush();
        } else {
            self.notify("Appearance applied, but local preference storage is unavailable. The change could not be saved.", true);
        }
    }
}
