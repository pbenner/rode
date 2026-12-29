//! Static UI commands shared by menus, the palette, activity buttons and shortcuts.
//! Dispatch uses the existing guarded app/domain operations; input guards stay with callers.
use super::super::*;

/// Typed application action shared by menus, keyboard shortcuts and the palette. Labels select
/// presentation, while this enum selects behavior.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum Command {
    Welcome,
    Connections,
    AppSettings,
    KeyboardHints,
    FindControl,
    New,
    NewEditorWindow,
    BookmarkProject,
    NewNotebook,
    NotebookRun,
    NotebookRunAll,
    NotebookRestart,
    NotebookSource,
    Open,
    Folder,
    CloseProject,
    Connect,
    Tunnels,
    Reconnect,
    Disconnect,
    Encrypted,
    LockEncrypted,
    Save,
    SaveAs,
    Terminal,
    CopyTerminal,
    Sidebar,
    Explorer,
    Find,
    Shortcuts,
    WordWrap,
    UiScaleStep(f32),
    UiScaleReset,
    TerminalColors,
    Python,
    Environment,
    Format,
    Check,
    Fix,
    Run,
    AgentSessions,
    DebugStart,
    DebugStop,
    Breakpoint,
    ReloadImage,
    Markdown,
    Html,
    HtmlFullscreen,
    MarpNew,
    MarpSlides,
    LatexBuild,
    LatexPreview,
    LatexPdf,
    LatexOutput,
    LatexStop,
    MarpExport(crate::marp::Format),
    Build,
    ReloadPdf,
    PdfFullscreen,
    PptxReload,
    PptxFullscreen,
    DocxReload,
    DocxFullscreen,
    SpreadsheetReload,
    SpreadsheetFullscreen,
    PersistentTerminal,
    NewTerminal,
    Sessions,
    TemporaryTerminal,
    Extensions,
    Hex,
    Panel(Panel),
    LocalFolder,
    SaveAll,
    Quit,
    DebugPause,
    DebugOver,
    DebugIn,
    DebugOut,
}

/// Presentation metadata for one action: shared icon, menu label and optional distinct palette
/// label.
pub(in crate::app) struct Definition {
    pub label: &'static str,
    pub palette_label: &'static str,
    pub icon: Icon,
}

impl Definition {
    fn new(label: &'static str, icon: Icon) -> Self {
        Self {
            label,
            palette_label: label,
            icon,
        }
    }

    fn palette(mut self, label: &'static str) -> Self {
        self.palette_label = label;
        self
    }
}

impl Command {
    pub(in crate::app) const PALETTE: &'static [Self] = &[
        Self::Welcome,
        Self::Connections,
        Self::AppSettings,
        Self::New,
        Self::NewEditorWindow,
        Self::BookmarkProject,
        Self::Open,
        Self::Folder,
        Self::CloseProject,
        Self::LocalFolder,
        Self::Connect,
        Self::Tunnels,
        Self::Reconnect,
        Self::Disconnect,
        Self::Encrypted,
        Self::LockEncrypted,
        Self::Save,
        Self::SaveAs,
        Self::Sidebar,
        Self::Terminal,
        Self::CopyTerminal,
        Self::Explorer,
        Self::Find,
        Self::Shortcuts,
        Self::WordWrap,
        Self::TerminalColors,
        Self::UiScaleStep(-0.05),
        Self::UiScaleStep(0.05),
        Self::UiScaleReset,
        Self::Panel(Panel::Git),
        Self::Panel(Panel::Monitor),
        Self::Panel(Panel::Transfers),
        Self::Panel(Panel::SharedFolders),
        Self::Panel(Panel::Problems),
        Self::Python,
        Self::Environment,
        Self::Panel(Panel::Tasks),
        Self::Panel(Panel::Settings),
        Self::Format,
        Self::Check,
        Self::Fix,
        Self::Run,
        Self::Panel(Panel::Agent),
        Self::AgentSessions,
        Self::Panel(Panel::Debug),
        Self::DebugStart,
        Self::DebugStop,
        Self::Breakpoint,
        Self::ReloadImage,
        Self::Markdown,
        Self::Html,
        Self::HtmlFullscreen,
        Self::Build,
        Self::ReloadPdf,
        Self::PdfFullscreen,
        Self::PptxReload,
        Self::PptxFullscreen,
        Self::DocxReload,
        Self::DocxFullscreen,
        Self::SpreadsheetReload,
        Self::SpreadsheetFullscreen,
        Self::NewTerminal,
        Self::Panel(Panel::Slurm),
        Self::Panel(Panel::Models),
        Self::Panel(Panel::Collaboration),
        Self::PersistentTerminal,
        Self::Sessions,
        Self::TemporaryTerminal,
        Self::Extensions,
        Self::Hex,
        Self::NewNotebook,
        Self::NotebookRun,
        Self::NotebookRunAll,
        Self::NotebookRestart,
        Self::MarpNew,
        Self::LatexBuild,
        Self::LatexPreview,
        Self::LatexPdf,
        Self::LatexOutput,
        Self::LatexStop,
        Self::MarpSlides,
        Self::MarpExport(crate::marp::Format::Html),
        Self::MarpExport(crate::marp::Format::Pdf),
        Self::MarpExport(crate::marp::Format::Pptx),
        Self::NotebookSource,
        Self::KeyboardHints,
        Self::FindControl,
        Self::SaveAll,
        Self::Quit,
        Self::DebugPause,
        Self::DebugOver,
        Self::DebugIn,
        Self::DebugOut,
    ];
    /// Use the common tool inventory for the workspace menu. Environment remains
    /// a shortcut into the Settings view, rather than a second detachable tool.
    pub(in crate::app) fn panels() -> Vec<Self> {
        ToolTab::ALL
            .into_iter()
            .flat_map(|tab| match tab {
                ToolTab::Panel(Panel::Settings) => {
                    [Some(Self::Environment), Some(Self::Panel(Panel::Settings))]
                }
                ToolTab::Panel(panel) => [Some(Self::Panel(panel)), None],
                _ => [None, None],
            })
            .flatten()
            .chain(std::iter::once(Self::Panel(Panel::Extension)))
            .collect()
    }
    /// Return shared command presentation metadata without executing or enabling the action.
    pub(in crate::app) fn definition(self) -> Definition {
        match self {
            Self::Panel(panel) => panel.definition().command,
            Self::Welcome => {
                Definition::new("Welcome", Icon::Workspace).palette("Application: Show Welcome")
            }
            Self::Connections => {
                Definition::new("Connections", Icon::Remote).palette("Connections: Manage hosts")
            }
            Self::AppSettings => {
                Definition::new("App settings", Icon::Settings).palette("Application: Settings")
            }
            Self::KeyboardHints => Definition::new("Show keyboard hints", Icon::Search),
            Self::FindControl => Definition::new("Find visible control", Icon::Search),
            Self::NewEditorWindow => Definition::new("New editor window", Icon::Files),
            Self::BookmarkProject => Definition::new("Bookmark current project", Icon::Bookmark)
                .palette("Projects: Toggle current project bookmark"),
            Self::New => Definition::new("New file", Icon::NewFile),
            Self::Open => Definition::new("Open file…", Icon::Search).palette("Open file by path"),
            Self::Folder => {
                Definition::new("Open project folder…", Icon::Folder).palette("Open project folder")
            }
            Self::CloseProject => {
                Definition::new("Close project", Icon::Close).palette("Project: Close project")
            }
            Self::Connect => {
                Definition::new("Connect via SSH…", Icon::Remote).palette("Remote: Connect via SSH")
            }
            Self::Tunnels => Definition::new("SSH tunnels…", Icon::Remote)
                .palette("SSH: Manage tunnels on this host"),
            Self::Reconnect => Definition::new("Remote: Reconnect SSH", Icon::Remote),
            Self::Disconnect => Definition::new("Remote: Disconnect SSH", Icon::Remote),
            Self::Encrypted => Definition::new("Open encrypted project…", Icon::Folder)
                .palette("Project: Open encrypted project"),
            Self::LockEncrypted => Definition::new("Project: Lock encrypted project", Icon::Folder),
            Self::Save => Definition::new("Save", Icon::Save).palette("Save file"),
            Self::SaveAs => Definition::new("Save as…", Icon::SaveAs).palette("Save file as"),
            Self::Sidebar => {
                Definition::new("Project tools", Icon::Grid).palette("Toggle tools sidebar")
            }
            Self::Terminal => Definition::new("Toggle terminal", Icon::Terminal),
            Self::CopyTerminal => {
                Definition::new("Copy terminal output", Icon::Copy).palette("Terminal: Copy output")
            }
            Self::Explorer => Definition::new("Explorer", Icon::Files).palette("Toggle explorer"),
            Self::Find => {
                Definition::new("Find / replace", Icon::Search).palette("Find / replace in file")
            }
            Self::Shortcuts => {
                Definition::new("Keyboard shortcuts…", Icon::Settings).palette("Keyboard shortcuts")
            }
            Self::WordWrap => {
                Definition::new("Word wrap", Icon::Format).palette("Editor: Toggle word wrap")
            }
            Self::TerminalColors => Definition::new("Terminal colors…", Icon::Palette)
                .palette("Terminal: Colors and contrast"),
            Self::UiScaleStep(step) if step < 0. => {
                Definition::new("Smaller (5%)", Icon::ChevronLeft).palette("Interface: Zoom out")
            }
            Self::UiScaleStep(_) => {
                Definition::new("Larger (5%)", Icon::ChevronRight).palette("Interface: Zoom in")
            }
            Self::UiScaleReset => Definition::new("Reset to system default", Icon::Refresh)
                .palette("Interface: Reset scale"),
            Self::Python => Definition::new("Python: Select environment", Icon::Environment),
            Self::Environment => Definition::new("Environment", Icon::Environment)
                .palette("Environment: Runtimes and project variables"),
            Self::Format => {
                Definition::new("Format document", Icon::Format).palette("Code: Format document")
            }
            Self::Check => {
                Definition::new("Check document", Icon::Check).palette("Code: Check document")
            }
            Self::Fix => Definition::new("Ruff: apply safe fixes", Icon::Fix)
                .palette("Ruff: Apply safe fixes"),
            Self::Run => Definition::new("Run current file / project", Icon::Play)
                .palette("Code: Run current file / project"),
            Self::AgentSessions => Definition::new("Agent: Running sessions", Icon::Chat),
            Self::DebugStart => {
                Definition::new("Start / continue", Icon::Debug).palette("Debug: Start / continue")
            }
            Self::DebugStop => {
                Definition::new("Stop / detach", Icon::Stop).palette("Debug: Stop / detach")
            }
            Self::Breakpoint => Definition::new("Toggle breakpoint", Icon::Check)
                .palette("Debug: Toggle breakpoint"),
            Self::ReloadImage => Definition::new("Image: Reload preview", Icon::Refresh),
            Self::Html => Definition::new("HTML: Toggle preview", Icon::Files),
            Self::HtmlFullscreen => Definition::new("HTML: Toggle fullscreen", Icon::Files),
            Self::Markdown => {
                Definition::new("Markdown preview", Icon::Files).palette("Markdown: Toggle preview")
            }
            Self::Build => Definition::new("Build current file / project", Icon::Play)
                .palette("Code: Build current file / project"),
            Self::ReloadPdf => Definition::new("PDF: Reload preview", Icon::Refresh),
            Self::PdfFullscreen => Definition::new("PDF: Toggle fullscreen", Icon::Files),
            Self::PptxReload => Definition::new("PPTX: Reload preview", Icon::Refresh),
            Self::PptxFullscreen => Definition::new("PPTX: Toggle fullscreen", Icon::Files),
            Self::DocxReload => Definition::new("Word: Reload preview", Icon::Refresh),
            Self::DocxFullscreen => Definition::new("Word: Toggle fullscreen", Icon::Files),
            Self::SpreadsheetReload => {
                Definition::new("Spreadsheet: Reload preview", Icon::Refresh)
            }
            Self::SpreadsheetFullscreen => {
                Definition::new("Spreadsheet: Toggle fullscreen", Icon::Files)
            }
            Self::NewTerminal => Definition::new("Terminal: New terminal", Icon::Terminal),
            Self::PersistentTerminal => {
                Definition::new("Terminal: New persistent terminal", Icon::Terminal)
            }
            Self::Sessions => Definition::new("Manage terminals", Icon::Terminal)
                .palette("Terminal: Manage terminals"),
            Self::TemporaryTerminal => {
                Definition::new("Terminal: New temporary terminal", Icon::Terminal)
            }
            Self::Extensions => Definition::new("Extensions…", Icon::Extensions)
                .palette("Extensions: Manage installed extensions"),
            Self::Hex => Definition::new("Open binary / hex…", Icon::Files)
                .palette("Hex: Open file / inspect binary"),
            Self::NewNotebook => Definition::new("New Jupyter notebook", Icon::NewFile)
                .palette("Notebook: New Jupyter notebook"),
            Self::NotebookRun => Definition::new("Notebook: Run cell and select next", Icon::Play),
            Self::NotebookRunAll => Definition::new("Notebook: Run all cells", Icon::Play),
            Self::NotebookRestart => Definition::new("Notebook: Restart kernel", Icon::Refresh),
            Self::MarpNew => Definition::new("New Marp presentation", Icon::NewFile)
                .palette("Marp: New presentation"),
            Self::LatexBuild => Definition::new("LaTeX: Build PDF", Icon::Play),
            Self::LatexPreview => Definition::new("LaTeX: Build and preview PDF", Icon::Play),
            Self::LatexPdf => Definition::new("LaTeX: Open compiled PDF", Icon::Files),
            Self::LatexOutput => Definition::new("LaTeX: Show build output", Icon::Files),
            Self::LatexStop => Definition::new("LaTeX: Stop build", Icon::Stop),
            Self::MarpSlides => Definition::new("Marp slide preview", Icon::Play)
                .palette("Marp: Toggle slide preview"),
            Self::MarpExport(crate::marp::Format::Html) => {
                Definition::new("Marp: Export HTML", Icon::Files)
            }
            Self::MarpExport(crate::marp::Format::Pdf) => {
                Definition::new("Marp: Export PDF", Icon::Files)
            }
            Self::MarpExport(crate::marp::Format::Pptx) => {
                Definition::new("Marp: Export PowerPoint", Icon::Files)
            }
            Self::NotebookSource => {
                Definition::new("Notebook: Toggle JSON source view", Icon::Files)
            }
            Self::LocalFolder => Definition::new("Open local folder…", Icon::Folder),
            Self::SaveAll => Definition::new("Save all", Icon::SaveAll),
            Self::Quit => Definition::new("Quit", Icon::Exit),
            Self::DebugPause => Definition::new("Pause", Icon::Pause),
            Self::DebugOver => Definition::new("Step over", Icon::StepOver),
            Self::DebugIn => Definition::new("Step into", Icon::StepIn),
            Self::DebugOut => Definition::new("Step out", Icon::StepOut),
        }
    }

    /// Default application shortcut, when one exists. Editor-style translation and modal admission
    /// still belong to input routing.
    pub(in crate::app) fn shortcut(self) -> Option<egui::KeyboardShortcut> {
        let (modifiers, key) = match self {
            Self::New => (egui::Modifiers::COMMAND, Key::N),
            Self::Open => (egui::Modifiers::COMMAND, Key::P),
            Self::Folder => (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::O),
            Self::Save => (egui::Modifiers::COMMAND, Key::S),
            Self::SaveAs => (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::S),
            Self::Sidebar => (egui::Modifiers::CTRL, Key::Backtick),
            Self::Terminal => (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::T),
            Self::Explorer => (egui::Modifiers::COMMAND, Key::B),
            Self::Find => (egui::Modifiers::COMMAND, Key::F),
            Self::WordWrap => (egui::Modifiers::ALT, Key::Z),
            Self::UiScaleReset => (egui::Modifiers::COMMAND, Key::Num0),
            Self::Panel(Panel::Git) => (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::G),
            Self::Panel(Panel::Problems) => {
                (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::M)
            }
            Self::Format => (egui::Modifiers::SHIFT | egui::Modifiers::ALT, Key::F),
            Self::Panel(Panel::Agent) => {
                (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::A)
            }
            Self::DebugStart => (egui::Modifiers::NONE, Key::F5),
            Self::DebugStop => (egui::Modifiers::SHIFT, Key::F5),
            Self::Breakpoint => (egui::Modifiers::NONE, Key::F9),
            Self::Markdown => (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::R),
            Self::HtmlFullscreen => (egui::Modifiers::NONE, Key::F11),
            Self::PdfFullscreen => (egui::Modifiers::NONE, Key::F11),
            Self::Extensions => (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::X),
            Self::NotebookRun => (egui::Modifiers::SHIFT, Key::Enter),
            Self::DebugPause => (egui::Modifiers::NONE, Key::F6),
            Self::DebugOver => (egui::Modifiers::NONE, Key::F10),
            Self::DebugIn => (egui::Modifiers::NONE, Key::F11),
            Self::DebugOut => (egui::Modifiers::SHIFT, Key::F11),
            _ => return None,
        };
        Some(egui::KeyboardShortcut::new(modifiers, key))
    }

    /// Consume this command’s shortcut from the current native input, including the special
    /// extension-shortcut compatibility path.
    pub(in crate::app) fn consume(self, ctx: &egui::Context) -> bool {
        if self == Self::Extensions {
            return consume_extensions_shortcut(ctx);
        }
        self.shortcut()
            .is_some_and(|shortcut| {
                ctx.input_mut(|input| {
                    if self == Self::WordWrap {
                        // X11 Alt chords may also carry a printable event.
                        // Remove only the text paired with this consumed key;
                        // later typing in the same packet must still reach its widget.
                        let mut events = std::mem::take(&mut input.events).into_iter().peekable();
                        let mut consumed = false;
                        while let Some(event) = events.next() {
                            if matches!(&event, egui::Event::Key { key, modifiers, pressed: true, .. }
                                if *key == shortcut.logical_key && modifiers.matches_exact(shortcut.modifiers))
                            {
                                consumed = true;
                                if matches!(events.peek(), Some(egui::Event::Text(text)) if text.eq_ignore_ascii_case("z")) {
                                    events.next();
                                }
                            } else {
                                input.events.push(event);
                            }
                        }
                        consumed
                    } else if matches!(self, Self::DebugOver | Self::PdfFullscreen | Self::HtmlFullscreen) {
                        // Context menus and debugger stepping own modified function
                        // keys; these commands require exact modifier matching.
                        let mut consumed = false;
                        input.events.retain(|event| {
                            if matches!(event, egui::Event::Key { key, modifiers, pressed: true, .. }
                                if *key == shortcut.logical_key && modifiers.matches_exact(shortcut.modifiers))
                            {
                                consumed = true;
                                false
                            } else {
                                true
                            }
                        });
                        consumed
                    } else {
                        input.consume_shortcut(&shortcut)
                    }
                })
            })
    }
}

impl EditorApp {
    /// Human-readable shortcut after applying the active editor style’s hint conventions.
    pub(in crate::app) fn command_hint(&self, command: Command) -> String {
        let hint = command
            .shortcut()
            .map(|binding| binding.format(&egui::ModifierNames::NAMES, false))
            .unwrap_or_default();
        self.editing_hint(&hint).to_owned()
    }

    /// Effective selected state for an action in the calling viewport; Explorer visibility/zoom is
    /// local to that editor host.
    pub(in crate::app) fn command_selected(&self, command: Command, ctx: &egui::Context) -> bool {
        match command {
            Command::Welcome => self.presentation.area == areas::Area::Welcome,
            Command::Connections => {
                self.connections_visible() || self.tab_detached(ToolTab::Connections)
            }
            Command::AppSettings => {
                self.presentation.area == areas::Area::Settings
                    || self.area_detached(areas::Area::Settings)
            }
            Command::Environment => self.environment_visible(),
            Command::Sidebar => self.tool_surface(),
            Command::Panel(panel) => self.panel_visible(panel),
            Command::Explorer => {
                self.explorer_visible(ctx.viewport_id())
                    && self.pane_visible(navigation::Pane::Explorer, ctx.viewport_id())
            }
            Command::Connect => self.dialog == Dialog::Connect,
            Command::Terminal => self.terminal_any_visible(),
            Command::WordWrap => self.word_wrap,
            Command::HtmlFullscreen
            | Command::PdfFullscreen
            | Command::PptxFullscreen
            | Command::DocxFullscreen
            | Command::SpreadsheetFullscreen => self.editor.pdf_fullscreen.is_some(),
            Command::Extensions => self.dialog == Dialog::Extensions,
            _ => false,
        }
    }

    /// Consume and dispatch one command only when its shortcut is present. Callers retain
    /// responsibility for input/modal admission.
    pub(in crate::app) fn consume_command(
        &mut self,
        command: Command,
        ctx: &egui::Context,
    ) -> bool {
        if command.consume(ctx) {
            self.execute_command(command, ctx);
            true
        } else {
            false
        }
    }

    /// Dispatch a typed UI intent through its domain owner. Structural document creation and
    /// window/tab mutations use the shared input-ordered coordinator.
    pub(in crate::app) fn execute_command(&mut self, command: Command, ctx: &egui::Context) {
        match command {
            Command::Welcome => self.open_area(areas::Area::Welcome, ctx),
            Command::Connections => self.toggle_connections(ctx),
            Command::AppSettings => self.open_area(areas::Area::Settings, ctx),
            Command::KeyboardHints => self.start_keyboard_controls(false, ctx),
            Command::FindControl => self.start_keyboard_controls(true, ctx),
            Command::New => self.submit_editor_operation(
                editor_operations::Operation::Create {
                    viewport: self.command_editor(ctx),
                    template: editor_operations::Template::Source,
                },
                ctx,
            ),
            Command::NewEditorWindow => self.new_editor_window(ctx),
            Command::BookmarkProject => self.toggle_project_bookmark(),
            Command::NewNotebook => self.submit_editor_operation(
                editor_operations::Operation::Create {
                    viewport: self.command_editor(ctx),
                    template: editor_operations::Template::Notebook,
                },
                ctx,
            ),
            Command::NotebookRun => self.run_notebook_next(ctx),
            Command::NotebookRunAll => self.run_notebook(true, ctx),
            Command::NotebookRestart => self.restart_notebook(ctx),
            Command::NotebookSource => self.toggle_notebook_source(ctx),
            Command::Open => self.set_dialog(Dialog::Open),
            Command::Folder => self.set_dialog(Dialog::Folder),
            Command::CloseProject => self.guarded(Action::CloseProject, ctx),
            Command::Connect => self.set_dialog(Dialog::Connect),
            Command::Tunnels => self.set_dialog(Dialog::Tunnels),
            Command::Disconnect => self.disconnect_ssh(ctx),
            Command::Encrypted => self.encrypted_dialog(),
            Command::LockEncrypted => self.guarded(Action::LockEncrypted, ctx),
            Command::Reconnect => self.reconnect_ssh(ctx),
            Command::Save => self.save_editor(self.command_editor(ctx), ctx, false),
            Command::SaveAs => self.save_editor(self.command_editor(ctx), ctx, true),
            Command::Terminal => self.toggle_terminal(ctx),
            Command::CopyTerminal => self.copy_terminal_output(ctx),
            Command::Sidebar => self.toggle_sidebar(ctx),
            Command::Explorer => {
                let viewport = ctx.viewport_id();
                let visible = self.explorer_visible(viewport)
                    && self.pane_visible(navigation::Pane::Explorer, viewport);
                self.set_explorer_visible(viewport, !visible);
            }
            Command::Find => {
                if let Some(view) = self
                    .documents
                    .active_mut()
                    .and_then(|d| d.csv_mut())
                    .filter(|v| v.showing)
                {
                    view.find();
                    return;
                }
                if let Some(view) = self
                    .documents
                    .active_mut()
                    .and_then(|d| d.html_mut())
                    .filter(|v| v.showing)
                {
                    view.find_focus = true;
                    return;
                }
                if let Some(view) = self
                    .documents
                    .active_mut()
                    .and_then(|doc| doc.spreadsheet_mut())
                {
                    view.find();
                    return;
                }
                if let Some(view) = self.documents.active_mut().and_then(|doc| doc.pdf_mut())
                    && view.source.format.supports_text()
                {
                    view.find_text();
                    return;
                }
                self.markdown_source();
                self.editor.show_find = true;
                self.editor.find_focus = true;
            }
            Command::Shortcuts => self.set_dialog(Dialog::Shortcuts),
            Command::Python => self.open_python_environment(ctx),
            Command::Environment => {
                self.reveal_settings(workbench::SettingsSection::Environment, ctx)
            }
            Command::Format => self.format_active(true, false, ctx),
            Command::Check => self.format_active(false, false, ctx),
            Command::Fix => self.format_active(true, true, ctx),
            Command::Run => self.run_active(false, ctx),
            Command::AgentSessions => self.open_background_agents(ctx),
            Command::DebugStart => self.start_debugger(ctx),
            Command::DebugStop => self.stop_debugger(),
            Command::Breakpoint => self.toggle_cursor_breakpoint(),
            Command::ReloadImage => {
                if let Some(doc) = self.documents.active() {
                    self.reload_image(doc.id, ctx);
                }
            }
            Command::Markdown => self.toggle_markdown(ctx),
            Command::Html => self.toggle_html(ctx),
            Command::MarpNew => self.submit_editor_operation(
                editor_operations::Operation::Create {
                    viewport: self.command_editor(ctx),
                    template: editor_operations::Template::Presentation,
                },
                ctx,
            ),
            Command::LatexBuild => self.build_latex(false, ctx),
            Command::LatexPreview => self.build_latex(true, ctx),
            Command::LatexPdf => self.open_latex_pdf(ctx),
            Command::LatexOutput => self.show_latex_output(),
            Command::LatexStop => self.stop_latex(),
            Command::MarpSlides => self.toggle_marp(ctx),
            Command::MarpExport(format) => {
                if let Some(doc) = self.documents.active() {
                    self.marp_export(doc.id, format);
                } else {
                    self.notify("Open a Markdown file to export Marp slides.", false);
                }
            }
            Command::Build => self.run_active(true, ctx),
            Command::PersistentTerminal => self.new_persistent_terminal(ctx),
            Command::NewTerminal => self.new_terminal(ctx),
            Command::Sessions => self.open_sessions(ctx),
            Command::TemporaryTerminal => self.new_temporary_terminal(ctx),
            Command::Extensions => self.set_dialog(Dialog::Extensions),
            Command::Hex => self.set_dialog(Dialog::HexOpen),
            Command::ReloadPdf | Command::PptxReload | Command::DocxReload => {
                if let Some(doc) = self.documents.active() {
                    self.reload_pdf(doc.id, ctx);
                }
            }
            Command::SpreadsheetReload => {
                if let Some(doc) = self.documents.active() {
                    self.reload_spreadsheet(doc.id, ctx);
                }
            }
            Command::HtmlFullscreen
            | Command::PdfFullscreen
            | Command::PptxFullscreen
            | Command::DocxFullscreen
            | Command::SpreadsheetFullscreen => self.toggle_pdf_fullscreen(ctx),
            Command::Panel(panel) => self.toggle_panel(panel, ctx),
            Command::UiScaleStep(step) => self.set_ui_scale(self.ui_scale + step, ctx),
            Command::UiScaleReset => self.set_ui_scale(1., ctx),
            Command::TerminalColors => self.terminal_colors.open = true,
            Command::WordWrap => self.toggle_word_wrap(ctx),
            Command::LocalFolder => self.open_local_folder_dialog(),
            Command::SaveAll => self.save_all(ctx),
            Command::Quit => self.guarded(Action::Quit, ctx),
            Command::DebugPause => self.debug_control("pause"),
            Command::DebugOver => self.debug_control("next"),
            Command::DebugIn => self.debug_control("stepIn"),
            Command::DebugOut => self.debug_control("stepOut"),
        }
    }
}
