//! Persistent project-host collaboration with generation and source-revision admission.
use super::*;
use rode_extension_api::collaboration as protocol;
use serde_json::{Value, json};
mod client;
#[cfg(test)]
mod tests;
pub(super) use client::State;
use client::{Binding, Configuration, Pending};

fn eligible(document: &Document, root: &str) -> bool {
    !document.is_preview()
        && !document.is_recovery()
        && document.notebook().is_none()
        && document.hex().is_none()
        && document.csv().is_none()
        && !document.saving
        && document.text.len() <= protocol::TEXT_LIMIT
        && document
            .path
            .as_deref()
            .is_some_and(|path| std::path::Path::new(path).starts_with(root))
}

impl EditorApp {
    fn collaboration_configuration(&self) -> Option<Configuration> {
        if !self.project_ready() {
            return None;
        }
        let registry = &self.extensions.registry;
        let providers: Vec<_> = registry
            .entries
            .iter()
            .filter(|entry| registry.enabled(&entry.id))
            .filter_map(|entry| {
                entry
                    .manifest
                    .as_ref()
                    .filter(|manifest| manifest.collaboration().is_some())
            })
            .collect();
        let manifest = providers
            .iter()
            .copied()
            .find(|manifest| manifest.id == self.collaboration.provider)
            .or_else(|| providers.first().copied())?;
        let id = &manifest.id;
        let tool = manifest.collaboration()?;
        Some(Configuration {
            provider: id.clone(),
            generation: self.workers.generation(),
            root: self.root(),
            policy: crate::sessions::fingerprint(&self.workspace.as_ref()?.plan),
            program: tool.program.clone(),
            args: tool.args.clone(),
            settings: registry
                .preferences
                .get(id)
                .map(|p| p.settings.clone())
                .unwrap_or_default(),
        })
    }
    fn connect_collaboration(&mut self, ctx: &egui::Context) -> anyhow::Result<()> {
        let configuration = self
            .collaboration_configuration()
            .ok_or_else(|| anyhow::anyhow!("Enable Teamtype and open a project first"))?;
        anyhow::ensure!(
            !self
                .documents
                .iter()
                .any(|doc| eligible(doc, &configuration.root) && doc.dirty()),
            "Save or close unsaved text files before connecting to Teamtype"
        );
        self.collaboration.disconnect();
        let workspace = self
            .workspace
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Open a project first"))?;
        let mut argv = vec![if workspace.remote.is_none()
            && configuration.program == "rode-teamtype"
        {
            crate::extensions::included_program(&configuration.program)
        } else {
            configuration.program.clone()
        }];
        argv.extend(configuration.args.clone());
        let context = ctx.clone();
        self.collaboration.session = Some(crate::process::Session::start(
            crate::process::Launch {
                argv,
                plan: workspace.plan.clone(),
                remote: workspace.remote.clone(),
                python: String::new(),
                python_program: false,
                line_limit: protocol::MESSAGE_LIMIT,
                native_debug: false,
            },
            Arc::new(move || context.request_repaint()),
        )?);
        self.collaboration.provider = configuration.provider.clone();
        self.collaboration.configuration = Some(configuration.clone());
        self.collaboration.status = "Connecting editor…".into();
        self.collaboration.diagnostics.clear();
        self.collaboration.request(
            "initialize",
            json!({"settings":configuration.settings}),
            Pending::Initialize,
        )?;
        Ok(())
    }
    fn collaboration_failed(&mut self, error: impl Into<String>) {
        self.collaboration.fail(error);
        self.notify(self.collaboration.status.clone(), true);
    }
    /// Sync local mutations before consuming remote notifications so unsent edits cannot be overwritten.
    pub(super) fn poll_collaboration(&mut self, ctx: &egui::Context) {
        if self.collaboration.session.is_none() {
            return;
        }
        if self.collaboration.configuration != self.collaboration_configuration() {
            self.collaboration.disconnect();
            return;
        }
        self.collaboration.retry = false;
        if let Err(error) = self.sync_collaboration() {
            self.collaboration_failed(error.to_string());
            return;
        }
        let mut changed = false;
        for _ in 0..64 {
            let Some(event) = self
                .collaboration
                .session
                .as_ref()
                .and_then(|session| session.poll())
            else {
                break;
            };
            changed = true;
            let result = match event {
                crate::process::Event::Message(message) => self.collaboration_message(message, ctx),
                crate::process::Event::Stderr(text) => {
                    self.collaboration.diagnostic(&text);
                    Ok(())
                }
                crate::process::Event::Error(error) => Err(anyhow::anyhow!(error)),
                crate::process::Event::Exited(code) => Err(anyhow::anyhow!(
                    "Collaboration provider exited ({code:?}); shared files and sharing terminals remain on the host"
                )),
                _ => Ok(()),
            };
            if let Err(error) = result {
                self.collaboration_failed(error.to_string());
                break;
            }
        }
        if self.collaboration.session.is_some() {
            if changed {
                ctx.request_repaint();
            }
            if self.collaboration.retry {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
            if let Some(deadline) = self.collaboration.deadlines.values().min().copied() {
                if deadline <= Instant::now() {
                    self.collaboration_failed("Collaboration provider stopped acknowledging requests; reconnect the editor");
                } else {
                    ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
                }
            }
        }
    }
    fn sync_collaboration(&mut self) -> anyhow::Result<()> {
        if !self.collaboration.ready {
            return Ok(());
        }
        self.collaboration
            .failed
            .retain(|id| self.documents.by_id(*id).is_some());
        let root = self
            .collaboration
            .configuration
            .as_ref()
            .unwrap()
            .root
            .clone();
        let closed: Vec<_> = self
            .collaboration
            .bindings
            .iter()
            .filter(|(id, binding)| {
                !self.documents.by_id(**id).is_some_and(|document| {
                    eligible(document, &root) && document.path.as_deref() == Some(&binding.path)
                })
            })
            .map(|(id, _)| *id)
            .collect();
        for id in closed {
            let uri = self.collaboration.bindings[&id].uri.clone();
            if self
                .collaboration
                .request("close", json!({"uri":uri}), Pending::Close(uri))?
            {
                self.collaboration.retire_binding(id);
            }
        }
        let ids: Vec<_> = self
            .documents
            .iter()
            .filter(|doc| eligible(doc, &root) && !self.collaboration.failed.contains(&doc.id))
            .map(|doc| doc.id)
            .collect();
        for id in ids {
            let doc = self.documents.by_id(id).unwrap();
            if !self.collaboration.bindings.contains_key(&id) {
                if self.collaboration.bindings.len() >= 32 {
                    continue;
                }
                // Opening with a divergent unsaved snapshot lets the daemon replace it.
                // Newly created/edited unbound files must be saved before joining.
                if doc.dirty() {
                    continue;
                }
                let path = doc.path.clone().unwrap();
                let uri = url::Url::from_file_path(&path)
                    .map_err(|_| anyhow::anyhow!("Invalid collaborative file path"))?
                    .to_string();
                if self.collaboration.closing(&uri) {
                    continue;
                }
                let text = doc.text.clone();
                let version = doc.version();
                if self.collaboration.request(
                    "open",
                    json!({"uri":uri,"content":text}),
                    Pending::Open(id),
                )? {
                    self.collaboration.bindings.insert(
                        id,
                        Binding {
                            path,
                            uri,
                            text,
                            version,
                            editor_revision: 0,
                            daemon_revision: 0,
                            opened: false,
                            checkpoint: false,
                            checkpoint_pending: false,
                            cursor: None,
                            cursor_pending: false,
                        },
                    );
                }
                continue;
            }
            let binding = &self.collaboration.bindings[&id];
            if !binding.opened {
                continue;
            }
            if binding.version != doc.version() {
                let version = doc.version();
                let text = doc.text.clone();
                let delta = protocol::difference(&binding.text, &text);
                if delta.is_empty() {
                    self.collaboration.bindings.get_mut(&id).unwrap().version = version;
                } else if self.collaboration.request(
                    "edit",
                    json!({"uri":binding.uri,"revision":binding.daemon_revision,"delta":delta}),
                    Pending::Edit(id),
                )? {
                    let binding = self.collaboration.bindings.get_mut(&id).unwrap();
                    binding.text = text;
                    binding.version = version;
                    binding.editor_revision = binding
                        .editor_revision
                        .checked_add(1)
                        .ok_or_else(|| anyhow::anyhow!("Collaboration revision exhausted"))?;
                }
            }
            let binding = &self.collaboration.bindings[&id];
            if binding.checkpoint
                && !binding.checkpoint_pending
                && self.collaboration.request(
                    "checkpoint",
                    json!({"uri":binding.uri}),
                    Pending::Checkpoint(id),
                )?
            {
                let binding = self.collaboration.bindings.get_mut(&id).unwrap();
                binding.checkpoint = false;
                binding.checkpoint_pending = true;
            }
            let binding = &mut self.collaboration.bindings.get_mut(&id).unwrap();
            if binding.cursor_pending
                && let Some(ranges) = &binding.cursor
            {
                let value = json!({"jsonrpc":"2.0","method":"cursor","params":{"uri":binding.uri,"ranges":ranges}});
                if self
                    .collaboration
                    .session
                    .as_ref()
                    .unwrap()
                    .writer()
                    .try_send(&value)?
                {
                    binding.cursor_pending = false;
                } else {
                    self.collaboration.retry = true;
                }
            }
        }
        Ok(())
    }
    fn collaboration_message(&mut self, message: Value, ctx: &egui::Context) -> anyhow::Result<()> {
        anyhow::ensure!(
            message["jsonrpc"] == "2.0",
            "Invalid collaboration provider envelope"
        );
        if let Some(id) = message["id"].as_u64() {
            self.collaboration.deadlines.remove(&id);
            let Some(pending) = self.collaboration.pending.remove(&id) else {
                return Ok(());
            };
            if let Some(error) = message.get("error") {
                let error = error["message"]
                    .as_str()
                    .unwrap_or("Collaboration request failed");
                match pending {
                    Pending::Open(id) => {
                        self.collaboration.retire_binding(id);
                        self.collaboration.failed.insert(id);
                        self.collaboration.diagnostic(error);
                    }
                    Pending::Checkpoint(id) => {
                        if let Some(binding) = self.collaboration.bindings.get_mut(&id) {
                            binding.checkpoint_pending = false;
                        }
                        self.collaboration.diagnostic(error);
                    }
                    Pending::Close(_) => {
                        anyhow::bail!("Cannot release collaborative file: {error}")
                    }
                    _ => anyhow::bail!("{error}"),
                }
                return Ok(());
            }
            match pending {
                Pending::Initialize => {
                    anyhow::ensure!(
                        message["result"]["auto_save"] == true,
                        "Provider must acknowledge collaborative autosaving"
                    );
                    self.collaboration.ready = true;
                    self.collaboration.status =
                        "Editor connected · Changes synchronise to disk automatically".into();
                }
                Pending::Open(id) => {
                    if let Some(binding) = self.collaboration.bindings.get_mut(&id) {
                        binding.opened = true;
                        binding.checkpoint = true;
                    }
                }
                Pending::Edit(id) => {
                    if let Some(binding) = self.collaboration.bindings.get_mut(&id) {
                        binding.checkpoint = true;
                    }
                }
                Pending::Checkpoint(id) => {
                    if let Some(binding) = self.collaboration.bindings.get_mut(&id) {
                        binding.checkpoint_pending = false;
                    }
                    if let Some(doc) = self.documents.by_id_mut(id)
                        && let Some(binding) = self.collaboration.bindings.get(&id)
                        && message["result"]["uri"].as_str() == Some(&binding.uri)
                        && message["result"]["content"].as_str() == Some(&doc.text)
                        && doc.path.as_deref() == Some(&binding.path)
                        && !doc.saving
                    {
                        use sha2::Digest;
                        let revision = format!("{:x}", sha2::Sha256::digest(doc.text.as_bytes()));
                        anyhow::ensure!(
                            message["result"]["revision"] == revision,
                            "Invalid collaboration checkpoint digest"
                        );
                        doc.acknowledge_save(binding.path.clone(), doc.text.clone(), revision);
                    }
                }
                Pending::Close(_) => {}
            }
            return Ok(());
        }
        match message["method"].as_str() {
            Some("edit") => {
                let change: protocol::Change = serde_json::from_value(message["params"].clone())?;
                let Some((&id, binding)) = self
                    .collaboration
                    .bindings
                    .iter()
                    .find(|(_, b)| b.uri == change.uri)
                else {
                    return Ok(());
                };
                let Some(doc) = self.documents.by_id_mut(id) else {
                    return Ok(());
                };
                if change.revision != binding.editor_revision || doc.version() != binding.version {
                    return Ok(());
                }
                let text = protocol::apply(&doc.text, &change.delta)?;
                apply_remote(doc, text, &change.delta, ctx);
                let binding = self.collaboration.bindings.get_mut(&id).unwrap();
                binding.text = doc.text.clone();
                binding.version = doc.version();
                binding.daemon_revision = binding
                    .daemon_revision
                    .checked_add(1)
                    .ok_or_else(|| anyhow::anyhow!("Collaboration revision exhausted"))?;
                binding.checkpoint = true;
            }
            Some("cursor") => {
                let mut cursor: protocol::Cursor =
                    serde_json::from_value(message["params"].clone())?;
                anyhow::ensure!(
                    cursor.userid.len() <= 256
                        && cursor.ranges.len() <= 16
                        && cursor.uri.len() <= 16 * 1024,
                    "Collaboration cursor exceeds its limit"
                );
                if cursor.ranges.is_empty() {
                    self.collaboration.cursors.remove(&cursor.userid);
                    return Ok(());
                }
                if !self.collaboration.cursors.contains_key(&cursor.userid)
                    && self.collaboration.cursors.len() >= 64
                {
                    return Ok(());
                }
                cursor.name = cursor
                    .name
                    .map(|name| name.chars().filter(|c| !c.is_control()).take(80).collect());
                self.collaboration
                    .cursors
                    .insert(cursor.userid.clone(), cursor);
            }
            Some("provider.error") => anyhow::bail!(
                "{}",
                message["params"]["message"]
                    .as_str()
                    .unwrap_or("Collaboration provider disconnected")
            ),
            _ => anyhow::bail!("Unknown collaboration notification"),
        }
        Ok(())
    }
}

impl EditorApp {
    /// Ctrl+S asks for an exact host checkpoint instead of racing Teamtype's writer.
    pub(super) fn collaboration_save(&mut self, id: u64, ctx: &egui::Context) -> bool {
        if let Some(binding) = self.collaboration.bindings.get_mut(&id) {
            binding.checkpoint = true;
            ctx.request_repaint();
            return true;
        }
        false
    }
    pub(super) fn collaboration_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        let providers: Vec<_> = self
            .extensions
            .registry
            .entries
            .iter()
            .filter(|entry| {
                self.extensions.registry.enabled(&entry.id)
                    && entry
                        .manifest
                        .as_ref()
                        .is_some_and(|manifest| manifest.collaboration().is_some())
            })
            .map(|entry| (entry.id.clone(), entry.name.clone()))
            .collect();
        if providers.len() > 1 {
            let mut selected = self
                .collaboration_configuration()
                .map(|configuration| configuration.provider)
                .unwrap_or_default();
            let before = selected.clone();
            egui::ComboBox::from_id_salt("collaboration-provider")
                .selected_text(
                    providers
                        .iter()
                        .find(|(id, _)| id == &selected)
                        .map(|(_, name)| name.as_str())
                        .unwrap_or("Provider"),
                )
                .show_ui(ui, |ui| {
                    for (id, name) in &providers {
                        ui.selectable_value(&mut selected, id.clone(), name);
                    }
                });
            if selected != before {
                self.collaboration.disconnect();
                self.collaboration.provider = selected;
            }
        }
        let configuration = self.collaboration_configuration();
        let commands = configuration
            .as_ref()
            .and_then(|configuration| {
                self.extensions
                    .registry
                    .entries
                    .iter()
                    .find(|entry| entry.id == configuration.provider)
            })
            .and_then(|entry| entry.manifest.as_ref())
            .and_then(|manifest| manifest.project_tool())
            .map(|tool| &tool.commands);
        let has_command = |id: &str| {
            commands.is_some_and(|commands| commands.iter().any(|command| command.id == id))
        };
        let can_check = has_command("teamtype.check");
        let can_share = has_command("teamtype.share");
        let can_join = has_command("teamtype.join");
        layout::heading(
            ui,
            "Collaboration",
            "Shared text files on the project host",
            palette,
        );
        ui.label("Shared files synchronise to disk automatically. Save existing edits before connecting. Remote edits establish a new undo boundary.");
        ui.add_space(8.);
        let active = self.collaboration.session.is_some();
        let mut connect = false;
        let mut disconnect = false;
        let mut share = false;
        let mut join = false;
        let mut check = false;
        ui.horizontal_wrapped(|ui| {
            let response = ui.add_enabled(!active, crate::keyboard::Button::new("Connect editor"));
            ui_probe::button(ui, "collaboration-connect", &response);
            connect = response.clicked();
            let response =
                ui.add_enabled(active, crate::keyboard::Button::new("Disconnect editor"));
            ui_probe::button(ui, "collaboration-disconnect", &response);
            disconnect = response.clicked();
            if can_check {
                let response = crate::keyboard::button(ui, "Check installation");
                ui_probe::button(ui, "collaboration-check", &response);
                check = response.clicked();
            }
        });
        let response = ui.colored_label(
            if self.collaboration.ready {
                palette.accent
            } else {
                palette.muted
            },
            if self.collaboration.status.is_empty() {
                "Editor disconnected"
            } else {
                &self.collaboration.status
            },
        );
        ui_probe::button(
            ui,
            if self.collaboration.ready {
                "collaboration-ready"
            } else {
                "collaboration-offline"
            },
            &response,
        );
        if can_share || can_join {
            ui.separator();
            ui.label("Share or join in a terminal, then Connect editor. Disconnecting the editor keeps that terminal running; stop the terminal session to end sharing.");
            ui.horizontal_wrapped(|ui| {
                if can_share {
                    let response =
                        ui.add_enabled(!active, crate::keyboard::Button::new("Share project…"));
                    ui_probe::button(ui, "collaboration-share", &response);
                    share = response.clicked();
                }
                if can_join {
                    let response = ui.add(crate::keyboard::named(
                        "Teamtype join code",
                        crate::text_edit::TextEdit::singleline(&mut self.collaboration.join_code)
                            .password(true)
                            .char_limit(256)
                            .hint_text("Join code")
                            .desired_width(200.),
                    ));
                    ui_probe::button(ui, "collaboration-join-code", &response);
                    let response = ui.add_enabled(
                        !active && !self.collaboration.join_code.is_empty(),
                        crate::keyboard::Button::new("Join project…"),
                    );
                    ui_probe::button(ui, "collaboration-join", &response);
                    join = response.clicked();
                }
            });
            ui.small("Join into a dedicated project folder. Files on participating hosts are synchronised; terminals, kernels and execution environments are independent.");
        }
        ui.add_space(8.);
        ui.label(format!(
            "Shared open files: {} · Peers: {}",
            self.collaboration.bindings.len(),
            self.collaboration.cursors.len()
        ));
        egui::ScrollArea::vertical()
            .id_salt("collaboration-files")
            .max_height(240.)
            .show(ui, |ui| {
                for binding in self.collaboration.bindings.values() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(if binding.opened {
                            "Connected"
                        } else {
                            "Opening…"
                        });
                        ui.label(
                            binding
                                .path
                                .strip_prefix(&self.root())
                                .unwrap_or(&binding.path)
                                .trim_start_matches('/'),
                        );
                    });
                }
            });
        if !self.collaboration.diagnostics.is_empty() {
            ui.collapsing("Connection log", |ui| {
                egui::ScrollArea::vertical()
                    .max_height(180.)
                    .show(ui, |ui| {
                        ui.add(
                            crate::text_edit::TextEdit::multiline(
                                &mut self.collaboration.diagnostics.as_str(),
                            )
                            .desired_width(f32::INFINITY)
                            .code_editor(),
                        );
                    });
            });
        }
        if disconnect {
            self.collaboration.disconnect();
        }
        if connect && let Err(error) = self.connect_collaboration(ctx) {
            self.collaboration_failed(error.to_string());
        }
        let Some(configuration) = configuration else {
            return;
        };
        let id = &configuration.provider;
        if share {
            self.extension_command(id, "teamtype.share", ctx);
        }
        if check {
            self.extension_command(id, "teamtype.check", ctx);
        }
        if join {
            let code = std::mem::take(&mut self.collaboration.join_code);
            self.extension_command_values(
                id,
                "teamtype.join",
                std::collections::BTreeMap::from([("join_code".into(), Value::String(code))]),
                ctx,
            );
        }
    }
}
/// A remote edit establishes an undo boundary; native undo must never revert peer edits.
fn apply_remote(doc: &mut Document, text: String, delta: &[protocol::Edit], ctx: &egui::Context) {
    if doc.text == text {
        return;
    }
    let id = egui::Id::new(("document", doc.id));
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let old = doc.text.clone();
    let mut edits: Vec<_> = delta
        .iter()
        .map(|edit| {
            (
                protocol::offset(&old, edit.range.start).unwrap(),
                protocol::offset(&old, edit.range.end).unwrap(),
                edit.replacement.len(),
            )
        })
        .collect();
    edits.sort_unstable();
    let remap = |index: usize| {
        let byte = old
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(old.len()))
            .nth(index)
            .unwrap_or(old.len());
        let mut shift = 0isize;
        let mut mapped = None;
        for &(start, end, added) in &edits {
            if byte < start {
                break;
            }
            if byte <= end {
                mapped = Some((start as isize + shift) as usize + added);
                break;
            }
            shift += added as isize - (end - start) as isize;
        }
        let mapped = mapped.unwrap_or((byte as isize + shift) as usize);
        text[..mapped].chars().count()
    };
    if let Some(range) = state.cursor.char_range() {
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(remap(range.secondary.index)),
                egui::text::CCursor::new(remap(range.primary.index)),
            )));
    }
    state.clear_undoer();
    state.store(ctx, id);
    doc.set_source(text);
    doc.last_cursor = usize::MAX;
}
