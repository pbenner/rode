//! Project-host history discovery and resumable agent-owned transcripts.
//!
//! # Design decisions
//!
//! A short-lived, separately supervised connection leaves the current chat intact
//! while listing or attempting a restore. Only an explicit History action starts
//! it. No model prompt is sent and no second transcript database is created.
//! All operations use the captured host and current outer sandbox. A successful
//! restore transfers the initialized process to Chat; errors/cancellation drop
//! only this browser's process. Metadata is filtered again on the client, and
//! restored Codex permissions are overridden before any later turn can run.
//! Pages, messages, bytes, replay time and cursors are bounded. History transport
//! uses the live 32 MiB response budget even after restoration; the retained view
//! keeps Chat's 128-message/512-KiB cap.

use super::{
    Access, Event, Launch, Provider, Session, controls,
    protocol::{Message, Role, ToolState, clip},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
mod deletion;

/// Explicit metadata discovery scope; filesystem permissions and chat context stay unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// List only the captured project's conversations.
    #[default]
    Project,
    /// Ask the selected backend for every project visible in its current host/store.
    AllProjects,
}
impl Scope {
    /// Text used by the history selector.
    pub fn label(self) -> &'static str {
        match self {
            Self::Project => "Current project",
            Self::AllProjects => "All projects on this host",
        }
    }
}

/// Observed ownership of a saved conversation; absence means ownership is unverified.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// A RODE controller has an attached window.
    Attached,
    /// A RODE controller continues without a window.
    Detached,
    /// The backend rejected restoration because another process owns the chat.
    OtherProcess,
}

/// Saved conversation metadata returned by the captured host/backend.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    /// Opaque backend session/thread identity.
    pub id: String,
    /// Human-readable title, bounded and safe for native text widgets.
    pub title: String,
    /// Short saved-message preview when supplied by the agent.
    pub preview: String,
    /// Backend-reported project path; empty means the backend did not provide one.
    pub cwd: String,
    /// Relative recency or backend-supplied metadata.
    pub updated: String,
    /// Whether the backend reports an already-active turn.
    pub active: bool,
}

/// A fully acknowledged restored session, transferred exactly once into Chat.
pub struct Restored {
    pub(crate) session: Session,
    pub(crate) launch: Launch,
    pub(crate) id: String,
    pub(crate) messages: VecDeque<Message>,
    pub(crate) input_history: super::input_history::History,
    pub(crate) controls: Vec<controls::Control>,
    pub(crate) skills: crate::skills::List,
    pub(crate) attachment_limits: super::attachment::Advertised,
    pub(crate) account: crate::account::Status,
    pub(crate) auth_status_supported: bool,
    pub(crate) next_id: u64,
    pub(crate) limited: bool,
}

enum Call {
    Initialize,
    CodexInstructions(Value),
    List,
    Read,
    Resume,
    Turns,
    Load,
    DeleteList,
    DeleteRead,
    DeleteProtect,
    Delete,
}

/// An explicit, bounded history-browser connection. Drop cancels owned work.
pub struct Browser {
    /// Saved conversations in the selected metadata scope; never persisted by RODE.
    pub entries: Vec<Entry>,
    /// Selected metadata scope, always project-only at startup.
    pub scope: Scope,
    /// Whether initialization confirmed that listing is supported.
    pub can_list: bool,
    /// Human-readable load/support/error status.
    pub status: String,
    /// Whether startup, listing or restoring is pending.
    pub busy: bool,
    /// Whether this agent can replay/resume listed sessions.
    pub can_resume: bool,
    /// Whether the backend supports deleting saved conversations.
    pub can_delete: bool,
    /// Whether another metadata page can be requested.
    pub more: bool,
    launch: Launch,
    session: Option<Session>,
    next_id: u64,
    pending: Option<(u64, Call)>,
    cursor: Option<String>,
    cursors: BTreeSet<String>,
    selected: String,
    pages: Vec<Vec<Message>>,
    turn_pages: usize,
    replay: VecDeque<Message>,
    input_history: super::input_history::History,
    replay_controls: Vec<controls::Control>,
    replay_skills: crate::skills::List,
    attachment_limits: super::attachment::Advertised,
    account: crate::account::Status,
    auth_status_supported: bool,
    replay_serial: u64,
    limited: bool,
    deadline: Instant,
    stderr: String,
    owners: BTreeMap<String, Owner>,
    restored: Option<Restored>,
    deletion: Option<deletion::Deletion>,
    deletion_result: Option<String>,
    list_limited: bool,
}

impl Browser {
    /// Copy bounded listing state for a disposable desktop view.
    pub fn view(&self) -> crate::service::HistoryView {
        crate::service::HistoryView {
            scope: self.scope,
            can_list: self.can_list,
            entries: self.entries.clone(),
            owners: self.owners.clone(),
            backend_output: self.stderr.trim().into(),
            status: self.status.clone(),
            busy: self.busy,
            can_resume: self.can_resume,
            can_delete: self.can_delete && self.scope == Scope::Project,
            deleting: self.deletion.is_some(),
            more: self.more,
        }
    }
    /// Start only protocol initialization on the selected host; no thread/turn is created.
    pub fn open(launch: Launch, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        let session = Session::history(launch.clone(), wake)?;
        Ok(Self {
            entries: vec![],
            scope: Scope::Project,
            can_list: false,
            status: "Loading saved conversations…".into(),
            busy: true,
            can_resume: false,
            can_delete: false,
            more: false,
            launch,
            session: Some(session),
            next_id: 1000,
            pending: None,
            cursor: None,
            cursors: BTreeSet::new(),
            selected: String::new(),
            pages: vec![],
            turn_pages: 0,
            replay: VecDeque::new(),
            input_history: Default::default(),
            replay_controls: vec![],
            replay_skills: Default::default(),
            attachment_limits: Default::default(),
            account: Default::default(),
            auth_status_supported: false,
            replay_serial: 0,
            limited: false,
            deadline: Instant::now() + Duration::from_secs(420),
            stderr: String::new(),
            owners: BTreeMap::new(),
            restored: None,
            deletion: None,
            deletion_result: None,
            list_limited: false,
        })
    }
    /// Restart bounded metadata discovery without changing the current chat or sandbox.
    pub fn set_scope(&mut self, scope: Scope) -> Result<()> {
        ensure!(
            !self.busy && self.can_list,
            "Wait for history listing to finish or refresh it before changing scope"
        );
        if self.scope == scope {
            return Ok(());
        }
        self.scope = scope;
        self.entries.clear();
        self.cursor = None;
        self.cursors.clear();
        self.selected.clear();
        self.list_limited = false;
        self.deletion_result = None;
        if let Err(error) = self.list() {
            self.fail(&error.to_string());
            return Err(error);
        }
        Ok(())
    }
    /// Request another bounded metadata page without polling in the background.
    pub fn load_more(&mut self) -> Result<()> {
        ensure!(
            !self.busy && self.more,
            "No further history page is available"
        );
        if let Err(error) = self.list() {
            self.fail(&error.to_string());
            return Err(error);
        }
        Ok(())
    }
    /// Restore only a listed conversation, retaining the current chat until success.
    pub fn resume(&mut self, id: &str) -> Result<()> {
        ensure!(
            !self.busy && self.can_resume,
            "This agent cannot resume history right now"
        );
        ensure!(
            self.entries.iter().any(|e| e.id == id
                && !e.active
                && Path::new(&e.cwd) == Path::new(&self.launch.plan.root)),
            "Select an idle conversation from this project"
        );
        ensure!(
            !self.owners.contains_key(id),
            "This chat is open in another process; use Running or refresh after ending its session"
        );
        self.selected = id.into();
        self.pages.clear();
        self.turn_pages = 0;
        self.replay.clear();
        self.input_history = Default::default();
        self.replay_controls.clear();
        self.replay_skills = Default::default();
        self.replay_serial = 0;
        self.limited = false;
        self.cursors.clear();
        self.busy = true;
        self.deadline = Instant::now() + Duration::from_secs(60);
        self.status = "Restoring conversation…".into();
        let result = if self.launch.config.provider.is_acp() {
            self.call(
                "session/load",
                crate::initialization::acp_session(
                    &self.launch.config,
                    &self.launch.plan.root,
                    Some(id),
                ),
                Call::Load,
            )
        } else {
            self.call(
                "thread/read",
                json!({"threadId":id,"includeTurns":false}),
                Call::Read,
            )
        };
        if let Err(error) = result {
            self.fail(&error.to_string());
            return Err(error);
        }
        Ok(())
    }
    /// Drain available process events with a per-frame budget and a total operation deadline.
    pub fn poll(&mut self) {
        for _ in 0..64 {
            let Some(event) = self.session.as_ref().and_then(Session::poll) else {
                break;
            };
            let result = match event {
                Event::Started => self.call(
                    "initialize",
                    crate::initialization::parameters(
                        self.launch.config.provider,
                        crate::initialization::Role::History,
                    ),
                    Call::Initialize,
                ),
                Event::Message(value) => self.receive(value),
                Event::Stderr(text) => {
                    super::io::append_diagnostic(&mut self.stderr, &text);
                    Ok(())
                }
                Event::Error(error) => Err(anyhow::anyhow!(error)),
                Event::Exited(code) => Err(anyhow::anyhow!(
                    "History agent exited ({code:?}); refresh history to reconnect"
                )),
            };
            if let Err(error) = result {
                self.fail(&format!("{error:#}"));
                break;
            }
            if self.restored.is_some() {
                break;
            }
        }
        if self.busy && Instant::now() >= self.deadline {
            self.fail("History operation timed out. Retry or check the host connection.");
        }
    }
    /// Transfer the resumed process and bounded replay after the backend acknowledges it.
    pub fn take_restored(&mut self) -> Option<Restored> {
        self.restored.take()
    }

    /// Check the captured project-host interpreter before adopting a loaded process.
    /// Selecting a different environment invalidates pending history work.
    pub fn uses_interpreter(&self, interpreter: &str) -> bool {
        self.launch.python == interpreter
    }

    fn call(&mut self, method: &str, params: Value, call: Call) -> Result<()> {
        ensure!(
            self.pending.is_none(),
            "A history request is already pending"
        );
        self.next_id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.next_id,"method":method,"params":params}))?;
        self.pending = Some((self.next_id, call));
        Ok(())
    }
    fn send(&self, value: Value) -> Result<()> {
        self.session
            .as_ref()
            .context("History connection is closed; refresh it")?
            .send(&value)
    }
    fn list(&mut self) -> Result<()> {
        self.busy = true;
        self.deadline = Instant::now() + Duration::from_secs(60);
        self.status = "Loading saved conversations…".into();
        let acp = self.launch.config.provider.is_acp();
        let params = self.list_params(self.cursor.clone());
        self.call(
            if acp { "session/list" } else { "thread/list" },
            params,
            Call::List,
        )
    }
    fn list_params(&self, cursor: Option<String>) -> Value {
        let acp = self.launch.config.provider.is_acp();
        let mut params = json!({});
        if self.scope == Scope::Project {
            params["cwd"] = self.launch.plan.root.clone().into();
        }
        if let Some(cursor) = cursor {
            params["cursor"] = cursor.into();
        }
        if !acp {
            params["limit"] = 32.into();
            params["sortKey"] = "updated_at".into();
            params["sourceKinds"] = json!(["cli", "vscode", "appServer", "exec", "unknown"]);
            params["modelProviders"] = if self.launch.config.provider == Provider::Local {
                json!(["rode_local"])
            } else {
                json!([])
            };
        }
        params
    }
    fn receive(&mut self, value: Value) -> Result<()> {
        if let Some(method) = value["method"].as_str() {
            if method == "auth/status_update" && self.auth_status_supported {
                self.account = crate::account::Status::acp(&value["params"]);
                return Ok(());
            }
            if method == "thread/deleted" {
                self.deleted_notification(&value["params"]);
            }
            if let Some(id) = value.get("id") {
                // Browsing/replay never grants tool access or answers questions.
                let result = match method {
                    "session/request_permission" => {
                        Some(json!({"outcome":{"outcome":"cancelled"}}))
                    }
                    "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                        Some(json!({"decision":"cancel"}))
                    }
                    "item/permissions/requestApproval" => {
                        Some(json!({"permissions":{},"scope":"turn"}))
                    }
                    "item/tool/requestUserInput" => Some(json!({"answers":{}})),
                    "mcpServer/elicitation/request" => Some(json!({"action":"cancel"})),
                    _ => None,
                };
                return self.send(if let Some(result)=result {json!({"jsonrpc":"2.0","id":id,"result":result})} else {json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"History browsing does not provide executable client tools"}})});
            }
            if method == "session/update"
                && !self.selected.is_empty()
                && value["params"]["sessionId"] == self.selected
            {
                let update = &value["params"]["update"];
                if update["sessionUpdate"] == "config_option_update" {
                    self.replay_controls = controls::acp(update);
                } else if update["sessionUpdate"] == "available_commands_update" {
                    if let Some(skills) = crate::skills::List::acp(update) {
                        self.replay_skills = skills;
                    }
                } else {
                    self.limited |= acp_message(&mut self.replay, update, &mut self.replay_serial);
                    if update["sessionUpdate"] == "user_message_chunk"
                        && let Some(message) = self.replay.back().filter(|m| m.role == Role::User)
                    {
                        self.input_history.remember(&message.id, &message.text);
                    }
                }
            }
            return Ok(());
        }
        let Some((id, _)) = self.pending.as_ref() else {
            return Ok(());
        };
        if value["id"].as_u64() != Some(*id) {
            return Ok(());
        }
        let (_, call) = self.pending.take().unwrap();
        if self.deleted_response(&call)? {
            return Ok(());
        }
        if let Some(error) = value.get("error") {
            if self.delete_error(&call, error)? {
                return Ok(());
            }
            let message = error["message"].as_str().unwrap_or("request failed");
            if matches!(call, Call::Read | Call::Resume | Call::Load)
                && message.contains("already has an active writer")
            {
                // A rejected resume has acquired no writer. Keep the metadata
                // connection usable for other chats, and mark only this row.
                self.owners
                    .insert(self.selected.clone(), Owner::OtherProcess);
                self.status = clip(&format!("Agent history: {message}"), 16384);
                self.busy = false;
                self.selected.clear();
                self.pages.clear();
                self.replay.clear();
                return Ok(());
            }
            bail!("Agent history: {}", message);
        }
        let result = &value["result"];
        match call {
            Call::Initialize => {
                if self.launch.config.provider.is_acp() {
                    ensure!(
                        result["protocolVersion"] == 1,
                        "Agent does not support ACP v1"
                    );
                    self.can_resume = result["agentCapabilities"]["loadSession"] == true;
                    self.auth_status_supported = crate::account::acp_supported(result);
                    self.attachment_limits = super::attachment::Advertised::acp_initialize(result);
                    self.can_delete =
                        result["agentCapabilities"]["sessionCapabilities"]["delete"].is_object();
                    if !result["agentCapabilities"]["sessionCapabilities"]["list"].is_object() {
                        self.busy = false;
                        self.status = "This ACP agent does not support a history list.".into();
                        self.session = None;
                        return Ok(());
                    }
                } else {
                    self.can_resume = !self.launch.config.native_tools();
                    self.can_delete = !self.launch.config.native_tools();
                    self.send(json!({"method":"initialized","params":{}}))?;
                }
                self.can_list = true;
                self.list()?;
            }
            Call::List => {
                let acp = self.launch.config.provider.is_acp();
                let list = if acp {
                    &result["sessions"]
                } else {
                    &result["data"]
                };
                let mut bytes = self.entries.iter().try_fold(
                    0_usize,
                    |bytes, entry| -> serde_json::Result<usize> {
                        Ok(bytes + serde_json::to_vec(entry)?.len())
                    },
                )?;
                for row in list.as_array().into_iter().flatten().take(128) {
                    if self.entries.len() >= 256 {
                        break;
                    }
                    let matches = match self.scope {
                        Scope::Project => in_project(row, &self.launch, acp),
                        Scope::AllProjects => in_provider(row, &self.launch, acp),
                    };
                    if !matches {
                        continue;
                    }
                    let Some(id) = row[if acp { "sessionId" } else { "id" }]
                        .as_str()
                        .filter(|s| controls::identifier(s, false))
                    else {
                        continue;
                    };
                    if self.entries.iter().any(|e| e.id == id) {
                        continue;
                    }
                    let preview = clip(
                        super::personality::preview_text(
                            row["preview"].as_str().unwrap_or_default(),
                        ),
                        512,
                    );
                    let title = clip(
                        super::personality::preview_text(
                            row[if acp { "title" } else { "name" }]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .unwrap_or(if preview.is_empty() {
                                    "Untitled conversation"
                                } else {
                                    &preview
                                }),
                        ),
                        256,
                    );
                    let entry = Entry {
                        id: id.into(),
                        title,
                        preview,
                        cwd: row["cwd"]
                            .as_str()
                            .filter(|path| path.len() <= 4096 && !path.contains('\0'))
                            .unwrap_or_default()
                            .into(),
                        updated: if let Some(date) = row["updatedAt"].as_str() {
                            clip(date, 64)
                        } else {
                            recency(row["updatedAt"].as_u64())
                        },
                        active: row["status"]["type"] == "active",
                    };
                    let size = serde_json::to_vec(&entry)?.len();
                    if bytes + size > 1024 * 1024 {
                        self.list_limited = true;
                        break;
                    }
                    bytes += size;
                    self.entries.push(entry);
                }
                let next = cursor(result);
                self.more = !self.list_limited
                    && self.entries.len() < 256
                    && self.cursors.len() < 32
                    && next.as_ref().is_some_and(|s| !self.cursors.contains(s));
                if let Some(next) = &next {
                    self.cursors.insert(next.clone());
                }
                self.cursor = next;
                self.busy = false;
                self.status = if self.launch.config.native_tools() {
                    "Native-tool modes can browse saved chats. Start a new chat for confined tools, or reattach a live chat through Running.".into()
                } else if !self.can_resume {
                    "This agent lists history but does not support replay/resume.".into()
                } else if self.entries.is_empty() {
                    if self.scope == Scope::Project {
                        "No saved conversations for this project."
                    } else {
                        "No saved conversations available from this backend on this host."
                    }
                    .into()
                } else {
                    format!("{} saved conversations", self.entries.len())
                };
                if self.list_limited
                    || self.cursor.is_some()
                        && (self.entries.len() >= 256 || self.cursors.len() >= 32)
                {
                    self.status.push_str(" · browse limit reached");
                }
                if let Some(summary) = self.deletion_result.take() {
                    self.status = format!("{summary} · {}", self.status);
                }
            }
            Call::Read => {
                let thread = &result["thread"];
                ensure!(
                    thread["id"] == self.selected && in_project(thread, &self.launch, false),
                    "Saved conversation does not belong to this project/provider"
                );
                ensure!(
                    thread["status"]["type"] != "active",
                    "This conversation has an active turn; finish it before resuming"
                );
                let access = if self.launch.plan.project_read_only {
                    Access::ReadOnly
                } else {
                    self.launch.config.access
                };
                let mut params = json!({"threadId":self.selected,"cwd":self.launch.plan.root,"excludeTurns":true,"sandbox":access.codex(),"approvalPolicy":if access == Access::ReadOnly {"never"} else {self.launch.config.approval.codex()}});
                if !self.launch.config.model().is_empty() {
                    params["model"] = self.launch.config.model().into();
                }
                if self.launch.config.provider == Provider::Local {
                    params["modelProvider"] = "rode_local".into();
                }
                self.call(
                    "config/read",
                    json!({"cwd":self.launch.plan.root,"includeLayers":false}),
                    Call::CodexInstructions(params),
                )?;
            }
            Call::CodexInstructions(mut params) => {
                self.launch.config.personality.configure_codex(
                    &mut params,
                    &result["config"],
                    true,
                )?;
                self.call("thread/resume", params, Call::Resume)?;
            }
            Call::Resume => {
                ensure!(
                    result["thread"]["id"] == self.selected
                        && in_project(&result["thread"], &self.launch, false),
                    "Agent resumed a different project or conversation"
                );
                self.cursors.clear();
                self.turns(None)?;
            }
            Call::Turns => {
                let mut page = vec![];
                for turn in result["data"].as_array().into_iter().flatten().take(1) {
                    page.extend(codex_messages(turn));
                }
                self.turn_pages += 1;
                let mut recall_full = false;
                for message in page.iter().rev().filter(|m| m.role == Role::User) {
                    recall_full |= !self.input_history.prepend(&message.id, &message.text);
                }
                // Keep only recent display rows, but continue loading older
                // prompts under their separate budget. Large tool replay must
                // not decide where input-history navigation stops.
                if self.pages.iter().map(Vec::len).sum::<usize>() < 128
                    && self
                        .pages
                        .iter()
                        .flatten()
                        .map(|m| m.text.len())
                        .sum::<usize>()
                        < 512 * 1024
                {
                    self.pages.push(page);
                } else {
                    self.limited = true;
                }
                let next = cursor(result);
                if let Some(next) = next.filter(|s| !self.cursors.contains(s)) {
                    if self.turn_pages < 128 && !recall_full {
                        self.cursors.insert(next.clone());
                        self.turns(Some(next))?;
                    } else {
                        self.limited = true;
                        self.finish(vec![])?;
                    }
                } else {
                    self.finish(vec![])?;
                }
            }
            Call::Load => {
                ensure!(
                    result
                        .get("sessionId")
                        .is_none_or(|id| id == &self.selected),
                    "Agent loaded a different conversation"
                );
                self.finish(controls::acp(result))?;
            }
            Call::DeleteList => self.deleted_list(result)?,
            Call::DeleteRead => self.delete_read(result)?,
            Call::DeleteProtect => self.delete_protect(result)?,
            Call::Delete => self.deleted()?,
        }
        Ok(())
    }
    fn turns(&mut self, cursor: Option<String>) -> Result<()> {
        self.status = format!("Loading recent history… {} turns", self.turn_pages);
        let mut params = json!({"threadId":self.selected,"limit":1,"sortDirection":"desc","itemsView":"summary"});
        if let Some(cursor) = cursor {
            params["cursor"] = cursor.into();
        }
        self.call("thread/turns/list", params, Call::Turns)
    }
    fn finish(&mut self, mut controls: Vec<controls::Control>) -> Result<()> {
        if !self.launch.config.provider.is_acp() {
            for page in std::mem::take(&mut self.pages).into_iter().rev() {
                self.replay.extend(page);
            }
        } else if controls.is_empty() {
            controls = std::mem::take(&mut self.replay_controls);
        }
        super::personality::clean_history(&mut self.replay);
        self.limited |= trim(&mut self.replay);
        self.restored = Some(Restored {
            session: self.session.take().context("History connection closed")?,
            launch: self.launch.clone(),
            id: self.selected.clone(),
            messages: std::mem::take(&mut self.replay),
            input_history: std::mem::take(&mut self.input_history),
            controls,
            skills: std::mem::take(&mut self.replay_skills),
            attachment_limits: self.attachment_limits,
            account: self.account,
            auth_status_supported: self.auth_status_supported,
            next_id: self.next_id,
            limited: self.limited,
        });
        self.busy = false;
        self.status = "Conversation restored".into();
        Ok(())
    }
    fn fail(&mut self, error: &str) {
        let progress = self
            .deletion
            .take()
            .map(|d| {
                format!(
                    "Deleted {} chats before this operation stopped. ",
                    d.deleted
                )
            })
            .or_else(|| {
                self.deletion_result
                    .take()
                    .map(|summary| format!("{summary}. Refresh failed. "))
            })
            .unwrap_or_default();
        let error = super::network::explain_error(
            self.launch.config.provider,
            self.launch
                .plan
                .controller_network_disabled(self.launch.config.network),
            error,
            16384_usize.saturating_sub(progress.len()),
        );
        self.status = clip(&format!("{progress}{error}"), 16384);
        self.busy = false;
        self.more = false;
        self.can_resume = false;
        self.can_list = false;
        self.can_delete = false;
        self.pending = None;
        self.session = None;
        self.pages.clear();
        self.replay.clear();
    }
}

/// Require the exact captured project path and provider before accepting a history row.
/// Missing or incompatible metadata does not match the current conversation scope.
pub(crate) fn in_project(row: &Value, launch: &Launch, acp: bool) -> bool {
    row["cwd"]
        .as_str()
        .is_some_and(|s| Path::new(s) == Path::new(&launch.plan.root))
        && in_provider(row, launch, acp)
}
fn in_provider(row: &Value, launch: &Launch, acp: bool) -> bool {
    acp || if launch.config.provider == Provider::Local {
        row["modelProvider"] == "rode_local"
    } else {
        row["modelProvider"] != "rode_local"
    }
}
fn cursor(value: &Value) -> Option<String> {
    value["nextCursor"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .map(str::to_owned)
}
fn recency(updated: Option<u64>) -> String {
    let Some(updated) = updated else {
        return String::new();
    };
    let age = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .saturating_sub(updated);
    if age < 60 {
        "just now".into()
    } else if age < 3600 {
        format!("{}m ago", age / 60)
    } else if age < 86400 {
        format!("{}h ago", age / 3600)
    } else {
        format!("{}d ago", age / 86400)
    }
}
/// Build a bounded saved item. History replay is not live execution, so tools
/// default to completed; protocol-specific parsing restores explicit failures.
fn message(id: String, role: Role, title: &str, text: &str) -> Message {
    Message {
        id: clip(&id, 512),
        role,
        title: clip(title, 256),
        text: clip(text, if role == Role::Tool { 16384 } else { 65536 }),
        tool_state: (role == Role::Tool).then_some(ToolState::Completed),
    }
}
/// Project supported saved Codex items into display rows, preserving command
/// exit outcomes so failed tools remain inspectable after a later submission.
fn codex_messages(turn: &Value) -> Vec<Message> {
    turn["items"]
        .as_array()
        .into_iter()
        .flatten()
        .take(128)
        .enumerate()
        .filter_map(|(n, item)| {
            let id = format!(
                "history:{}:{}:{n}",
                turn["id"].as_str().unwrap_or("turn"),
                item["id"].as_str().unwrap_or("item")
            );
            let mut result = match item["type"].as_str()? {
                "userMessage" => {
                    let text = item["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .take(32)
                        .filter_map(|c| c["text"].as_str())
                        .map(super::personality::visible_text)
                        .filter(|text| !text.is_empty())
                        .map(|s| clip(s, 65536))
                        .collect::<Vec<_>>()
                        .join("\n");
                    Some(message(id, Role::User, "You", &text))
                }
                "agentMessage" => Some(message(
                    id,
                    Role::Assistant,
                    "Agent",
                    item["text"].as_str().unwrap_or_default(),
                )),
                "commandExecution" => Some(message(
                    id,
                    Role::Tool,
                    item["command"].as_str().unwrap_or("Command"),
                    item["aggregatedOutput"].as_str().unwrap_or("Saved command"),
                )),
                "fileChange" => Some(message(
                    id,
                    Role::Tool,
                    "File changes",
                    &clip(&item["changes"].to_string(), 16384),
                )),
                _ => None,
            }?;
            if result.role == Role::Tool {
                result.tool_state = Some(ToolState::codex_completed(item));
            }
            Some(result)
        })
        .collect()
}
/// Merge an ACP history notification; report budget hits while appending to an
/// existing row or evicting retained rows. Historical pending/in-progress records
/// do not represent active work. Omitted status preserves the terminal outcome.
fn acp_message(messages: &mut VecDeque<Message>, update: &Value, serial: &mut u64) -> bool {
    let role = match update["sessionUpdate"].as_str().unwrap_or_default() {
        "user_message_chunk" => Role::User,
        "agent_message_chunk" => Role::Assistant,
        "tool_call" | "tool_call_update" => Role::Tool,
        _ => return false,
    };
    let text = if role == Role::Tool {
        clip(
            update["status"].as_str().unwrap_or("Saved tool call"),
            16384,
        )
    } else {
        clip(
            update["content"]["text"].as_str().unwrap_or_default(),
            65536,
        )
    };
    if text.is_empty() {
        return false;
    }
    let limit = if role == Role::Tool { 16384 } else { 65536 };
    let mut limited = false;
    let id = update["messageId"]
        .as_str()
        .or_else(|| update["toolCallId"].as_str())
        .filter(|id| controls::identifier(id, false));
    if let Some(last) = messages
        .back_mut()
        .filter(|m| m.role == role && id.is_none_or(|id| m.id == format!("history:{id}")))
    {
        limited = last.text.len() + text.len() > limit;
        last.text = clip(&format!("{}{text}", last.text), limit);
    } else {
        *serial += 1;
        messages.push_back(message(
            id.map(|id| format!("history:{id}"))
                .unwrap_or_else(|| format!("history:replay:{serial}")),
            role,
            if role == Role::User {
                "You"
            } else if role == Role::Assistant {
                "Agent"
            } else {
                "Tool"
            },
            &text,
        ));
    }
    if role == Role::Tool
        && let Some(state) = update["status"].as_str().and_then(ToolState::acp)
        && let Some(message) = messages.back_mut()
    {
        message.tool_state = Some(if state == ToolState::Running {
            ToolState::Completed
        } else {
            state
        });
    }
    trim(messages) || limited
}
fn trim(messages: &mut VecDeque<Message>) -> bool {
    let before = messages.len();
    while messages.len() > 128
        || messages
            .iter()
            .map(|m| m.text.len() + m.title.len() + m.id.len())
            .sum::<usize>()
            > 512 * 1024
    {
        messages.pop_front();
    }
    messages.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_tools_keep_completion_and_failure_states_when_the_next_turn_starts() {
        let messages = codex_messages(&json!({"id":"saved", "items":[
            {"id":"ok", "type":"commandExecution", "status":"completed", "exitCode":0},
            {"id":"bad", "type":"commandExecution", "status":"completed", "exitCode":2}
        ]}));
        assert_eq!(messages[0].tool_state, Some(ToolState::Completed));
        assert_eq!(messages[1].tool_state, Some(ToolState::Failed));
        let mut replay = VecDeque::new();
        let mut serial = 0;
        for status in ["pending", "failed"] {
            acp_message(
                &mut replay,
                &json!({
                    "sessionUpdate":"tool_call_update", "toolCallId":"saved-tool", "status":status
                }),
                &mut serial,
            );
        }
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].tool_state, Some(ToolState::Failed));
        // A later content/title-only update must not turn a failed tool into a
        // successful one merely because it omitted the optional status field.
        acp_message(
            &mut replay,
            &json!({
                "sessionUpdate":"tool_call_update", "toolCallId":"saved-tool", "title":"Final details"
            }),
            &mut serial,
        );
        assert_eq!(replay[0].tool_state, Some(ToolState::Failed));
    }

    #[test]
    fn long_replayed_prompts_hide_styles_before_or_after_transport_clipping() {
        for length in [65000, 65500] {
            let task = "x".repeat(length);
            let hint = include_str!("personality/lamb.txt");
            let source = format!("{task}\n\n{hint}");
            let codex = codex_messages(&json!({"id":"turn","items":[{
                "id":"user", "type":"userMessage", "content":[{"text":source}]
            }]}));
            assert_eq!(codex[0].text.len(), task.len());
            assert!(codex[0].text == task);

            let mut acp = VecDeque::new();
            let mut serial = 0;
            acp_message(
                &mut acp,
                &json!({
                    "sessionUpdate":"user_message_chunk", "messageId":"user",
                    "content":{"text":source}
                }),
                &mut serial,
            );
            super::super::personality::clean_history(&mut acp);
            assert_eq!(acp[0].text.len(), task.len());
            assert!(acp[0].text == task);
        }
    }

    #[test]
    fn replay_omits_hidden_reasoning_and_bounds_multibyte_messages() {
        let text = "🦀".repeat(100_000);
        let messages = codex_messages(&json!({"id":"turn","items":[
            {"type":"reasoning","summary":[{"text":"private reasoning"}]},
            {"type":"agentMessage","text":text}
        ]}));
        assert_eq!(messages.len(), 1);
        assert!(messages[0].text.len() <= 65536);
        let mut replay = VecDeque::new();
        let mut limited = false;
        let mut serial = 0;
        for n in 0..200 {
            limited |= acp_message(
                &mut replay,
                &json!({
                    "sessionUpdate":"agent_message_chunk","messageId":n.to_string(),
                    "content":{"type":"text","text":text}
                }),
                &mut serial,
            );
        }
        assert!(limited);
        assert!(replay.len() <= 128);
        assert!(
            replay
                .iter()
                .map(|m| m.text.len() + m.id.len() + m.title.len())
                .sum::<usize>()
                <= 512 * 1024
        );

        // ACP may omit message IDs. Evicting old rows must not reuse widget IDs.
        replay.clear();
        for n in 0..200 {
            acp_message(
                &mut replay,
                &json!({
                    "sessionUpdate":if n % 2 == 0 {"user_message_chunk"} else {"agent_message_chunk"},
                    "content":{"type":"text","text":"small message"}
                }),
                &mut serial,
            );
        }
        assert_eq!(replay.len(), 128);
        assert_eq!(
            replay.iter().map(|m| &m.id).collect::<BTreeSet<_>>().len(),
            128
        );
    }
}
