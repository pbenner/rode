//! Local, bounded theme definitions. No watchers or per-frame disk access.
//!
//! # Design decisions
//!
//! Palette packages are bounded color and component data, allowing customization
//! without executing theme code or adding another runtime. Startup loading and explicit
//! selection keep idle rendering free of filesystem polling; changes to a file
//! consequently take effect on the next load rather than through a watcher.
//! Independent syntax selection allows detailed token styling while retaining
//! interface/terminal colors. Selection invalidates cached highlighting instead
//! of reparsing unchanged source during every frame.
//!
//! # Module boundaries
//!
//! `palette` owns color roles and defaults; `definition` resolves bounded preset
//! data and inheritance. `interface` validates metrics, `install` applies egui styling, `components`
//! builds reusable controls/frames, `surfaces` draws optional decoration, and
//! `artwork` places embedded illustrations in unused interface space.
//! `syntax` owns independent code palettes and cached highlighting. This module
//! coordinates selection and startup loading; views consume roles, not preset IDs.
use anyhow::{Context, Result};
use eframe::egui::{self, Color32};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
};
use syntect::highlighting::Theme as SyntaxTheme;
mod artwork;
mod components;
mod definition;
mod glow;
mod install;
mod interface;
mod palette;
pub(crate) mod source;
mod surfaces;
pub mod syntax;
mod typography;
pub use artwork::Artwork;
pub(crate) use components::{PANEL_MARGIN, button_focus, control_height_for_style, text_input};
pub use components::{card_frame, compact_control_height, control_height, dialog_frame, frame};
use definition::{MAX_CUSTOM_THEMES, MAX_THEME_BYTES};
pub use install::install;
pub use interface::{BodyFont, HeadingFont, IconStyle, InterfaceStyle};
pub use palette::{Palette, parse_color};
pub use surfaces::Chrome;

/// Shared preference key for the interface palette, separate from syntax selection.
pub const STORAGE_KEY: &str = "color_theme";

/// Saved desktop background opacity, independent of the selected theme.
pub const OPACITY_STORAGE_KEY: &str = "background_opacity";

/// Saved opacity of menus and floating UI, independent of native windows.
pub const POPUP_OPACITY_STORAGE_KEY: &str = "popup_opacity";

/// Initial appearance and missing-preset fallback. Saved/CLI selections still
/// take precedence; this does not change the base of existing custom themes.
pub const DEFAULT_THEME_ID: &str = "monokai-vibrant";

/// Initial window and menu opacity when no valid preference has been saved.
pub const DEFAULT_OPACITY: f32 = 0.7;

/// Named interface palette with its private syntax fallback data.
#[derive(Clone)]
pub struct Theme {
    /// Stable built-in/custom identifier used in preferences.
    pub id: String,
    /// Human-readable interface-theme name.
    pub name: String,
    /// Interface and terminal colors.
    pub palette: Palette,
    syntax: BTreeMap<String, Color32>,
    syntax_base: Option<SyntaxTheme>,
    syntax_glow: bool,
}

impl Theme {
    /// Construct the embedded Phosphor theme with coordinated semantic syntax.
    pub fn phosphor() -> Self {
        let base = Self {
            id: "phosphor".into(),
            name: "Phosphor".into(),
            palette: Palette::default(),
            syntax: BTreeMap::new(),
            syntax_base: None,
            syntax_glow: false,
        };
        definition::phosphor(&base)
    }

    /// Construct the screenshot-inspired embedded Carbon theme.
    pub fn carbon() -> Self {
        Self::builtin("carbon").expect("embedded Carbon theme exists")
    }

    /// Resolve a built-in theme by its stable identifier, independently of menu order.
    pub fn builtin(id: &str) -> Option<Self> {
        definition::builtin(id)
    }

    /// Return all embedded interface themes.
    pub fn builtins() -> Vec<Self> {
        definition::builtins()
    }

    /// Parse bounded custom palette JSON using a built-in base; rejects unknown
    /// color keys, invalid values and definitions larger than 64 KiB.
    pub fn from_json(id: &str, json: &str) -> Result<Self> {
        definition::from_json(id, json)
    }
}

/// Loaded interface/syntax choices and reusable highlighting state. Theme selection invalidates
/// cached highlighting without touching documents or terminals.
pub struct Themes {
    /// Bounded built-in and custom interface themes in alphabetical menu order.
    pub entries: Vec<Theme>,
    selected: usize,
    /// Independent syntax themes, with Follow UI first and named palettes alphabetically.
    pub syntax_entries: Vec<syntax::SyntaxPalette>,
    selected_syntax: usize,
    syntax_generation: u64,
    syntax: syntax::Engine,
    original_syntax: SyntaxTheme,
    code_glow: bool,
}

impl Themes {
    /// Load bounded custom palettes once, returning warnings instead of aborting startup for
    /// invalid files.
    pub fn load(directory: &Path, requested: &str) -> (Self, Vec<String>) {
        let mut entries = Theme::builtins();
        let mut warnings = Vec::new();
        if directory.exists() {
            match std::fs::read_dir(directory) {
                Err(error) => warnings.push(format!("Cannot load themes: {error}")),
                Ok(files) => {
                    let mut paths = Vec::new();
                    for file in files.take(1025) {
                        match file {
                            Ok(file) if file.path().extension().is_some_and(|s| s == "json") => {
                                paths.push(file.path())
                            }
                            Err(error) => {
                                warnings.push(format!("Cannot read theme entry: {error}"))
                            }
                            _ => {}
                        }
                    }
                    paths.sort();
                    if paths.len() > MAX_CUSTOM_THEMES {
                        warnings.push(format!(
                            "Only the first {MAX_CUSTOM_THEMES} custom themes are loaded"
                        ));
                    }
                    for path in paths.into_iter().take(MAX_CUSTOM_THEMES) {
                        let result = (|| -> Result<Theme> {
                            let metadata = std::fs::metadata(&path)?;
                            anyhow::ensure!(metadata.is_file(), "Theme must be a regular file");
                            anyhow::ensure!(
                                metadata.len() <= MAX_THEME_BYTES,
                                "Theme exceeds 64 KiB"
                            );
                            let file = crate::persistence::open_regular(&path, false)?;
                            anyhow::ensure!(
                                file.metadata()?.is_file(),
                                "Theme must be a regular file"
                            );
                            let mut bytes = Vec::new();
                            file.take(MAX_THEME_BYTES + 1).read_to_end(&mut bytes)?;
                            anyhow::ensure!(
                                bytes.len() as u64 <= MAX_THEME_BYTES,
                                "Theme exceeds 64 KiB"
                            );
                            let id = format!(
                                "custom:{}",
                                path.file_stem()
                                    .context("Missing theme filename")?
                                    .to_str()
                                    .context("Theme filename must be UTF-8")?
                            );
                            Theme::from_json(&id, std::str::from_utf8(&bytes)?)
                        })();
                        match result {
                            Ok(theme) => entries.push(theme),
                            Err(error) => warnings.push(format!("{}: {error:#}", path.display())),
                        }
                    }
                }
            }
        }
        entries.sort_by_cached_key(|theme| theme.name.to_lowercase());
        let fallback = entries
            .iter()
            .position(|theme| theme.id == DEFAULT_THEME_ID)
            .unwrap_or(0);
        let selected = entries
            .iter()
            .position(|t| t.id == requested)
            .unwrap_or_else(|| {
                if !requested.is_empty() {
                    warnings.push(format!(
                        "Theme '{requested}' is unavailable; using {}",
                        entries[fallback].name
                    ));
                }
                fallback
            });
        let original_syntax = syntect::highlighting::ThemeSet::load_defaults()
            .themes
            .remove("base16-mocha.dark")
            .unwrap();
        let syntax = syntax::Engine {
            ps: std::sync::Arc::new(two_face::syntax::extra_newlines()),
            theme: std::sync::Arc::new(entries[selected].syntax_theme(&original_syntax)),
        };
        let (mut syntax_entries, syntax_warnings) =
            syntax::load(&directory.with_file_name("syntax-themes"));
        syntax_entries[1..].sort_by_cached_key(|theme| theme.name.to_lowercase());
        warnings.extend(syntax_warnings);
        let code_glow = entries[selected].syntax_glow;
        (
            Self {
                entries,
                selected,
                syntax_entries,
                selected_syntax: 0,
                syntax_generation: syntax::generation(),
                syntax,
                original_syntax,
                code_glow,
            },
            warnings,
        )
    }

    /// Borrow the active interface theme.
    pub fn active(&self) -> &Theme {
        &self.entries[self.selected]
    }

    /// Apply one desktop opacity to all loaded themes without altering their
    /// colors or syntax caches. Clamp finite values to 0–1; non-finite values
    /// restore the opaque default.
    pub fn set_background_opacity(&mut self, opacity: f32, ctx: &egui::Context) {
        self.set_opacity(opacity, ctx, |palette, opacity| {
            palette.background_opacity = opacity
        });
    }

    /// Apply menu/dialog opacity without fading text or changing desktop surfaces.
    pub fn set_popup_opacity(&mut self, opacity: f32, ctx: &egui::Context) {
        self.set_opacity(opacity, ctx, |palette, opacity| {
            palette.popup_opacity = opacity
        });
    }

    fn set_opacity(
        &mut self,
        opacity: f32,
        ctx: &egui::Context,
        apply: impl Fn(&mut Palette, f32),
    ) {
        let opacity = if opacity.is_finite() {
            (opacity.clamp(0., 1.) * 100.).round() / 100.
        } else {
            1.
        };
        for theme in &mut self.entries {
            apply(&mut theme.palette, opacity);
        }
        install(ctx, self.active().palette);
    }

    /// Select/install interface colors and rebuild the syntax fallback cache; the caller
    /// persists only the changed preference key.
    pub fn select(&mut self, id: &str, ctx: &egui::Context) -> Result<()> {
        let selected = self
            .entries
            .iter()
            .position(|t| t.id == id)
            .context("Theme is unavailable")?;
        if selected != self.selected {
            self.selected = selected;
            self.rebuild_syntax();
            // Release computed layouts when the palette changes.
            ctx.memory_mut(|m| m.caches = Default::default());
        }
        install(ctx, self.active().palette);
        ctx.request_repaint();
        Ok(())
    }

    /// Borrow the active independent syntax choice.
    pub fn active_syntax(&self) -> &syntax::SyntaxPalette {
        &self.syntax_entries[self.selected_syntax]
    }

    fn rebuild_syntax(&mut self) {
        self.code_glow = if self.active_syntax().theme.is_some() {
            self.active_syntax().glow
        } else {
            self.active().syntax_glow
        };
        let theme = self
            .active_syntax()
            .theme
            .clone()
            .unwrap_or_else(|| self.active().syntax_theme(&self.original_syntax));
        self.syntax.theme = std::sync::Arc::new(theme);
        self.syntax_generation = syntax::generation();
    }

    /// Select syntax styling without changing interface/terminal colors; invalidate cached
    /// layouts.
    pub fn select_syntax(&mut self, id: &str, ctx: &egui::Context) -> Result<()> {
        let selected = self
            .syntax_entries
            .iter()
            .position(|theme| theme.id == id)
            .context("Syntax theme is unavailable")?;
        if selected != self.selected_syntax {
            self.selected_syntax = selected;
            self.rebuild_syntax();
            ctx.memory_mut(|memory| memory.caches = Default::default());
            ctx.request_repaint();
        }
        Ok(())
    }

    /// Immutable grammar/palette snapshot for a source view's parser worker.
    pub(crate) fn source_settings(&self) -> source::Settings {
        source::Settings {
            engine: self.syntax.clone(),
            generation: self.syntax_generation,
            glow: self.code_glow,
        }
    }

    /// Build or reuse cached highlighted text for the active syntax choice and UI font size.
    pub fn highlight(
        &self,
        ui: &egui::Ui,
        code: &str,
        language: &str,
        font_size: f32,
    ) -> egui::text::LayoutJob {
        self.highlight_with_style(ui.ctx(), ui.style(), code, language, font_size)
    }

    /// Build or reuse a highlighted layout from an explicit egui context/style, without reading
    /// files.
    pub fn highlight_with_style(
        &self,
        ctx: &egui::Context,
        style: &egui::Style,
        code: &str,
        language: &str,
        font_size: f32,
    ) -> egui::text::LayoutJob {
        let _ = style;
        syntax::highlight(
            ctx,
            code,
            language,
            font_size,
            &self.syntax,
            self.syntax_generation,
            self.code_glow,
        )
    }

    /// Reserve the halo layer before TextEdit paints selection, text and caret.
    pub(crate) fn glow_layer(&self, ui: &egui::Ui) -> Option<egui::layers::ShapeIdx> {
        self.code_glow.then(|| ui.painter().add(egui::Shape::Noop))
    }

    /// Paint bounded visible glyph halos without changing editing geometry or input.
    pub(crate) fn paint_glow(
        &self,
        ui: &egui::Ui,
        layer: Option<egui::layers::ShapeIdx>,
        galley: &egui::Galley,
        position: egui::Pos2,
    ) {
        if let Some(layer) = layer {
            ui.painter().set(layer, glow::shape(ui, galley, position));
        }
    }
}

/// Resolve the desktop's custom interface-theme directory.
pub fn directory() -> PathBuf {
    crate::ssh::config_path()
        .parent()
        .expect("config path has a parent")
        .join("themes")
}
