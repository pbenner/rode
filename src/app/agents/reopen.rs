//! Automatic reopening remembers opaque identities, never a second transcript.
//! Discovery and restoration keep the existing host, history and ownership checks.
use super::{Agents, Config, agent, controller::Environment};
use eframe::egui;
use rode_agent_core::service::Info;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::Path,
    sync::{Arc, mpsc},
};

const STORAGE_KEY: &str = "agent_last_conversations";
const MAX_BYTES: usize = 256 * 1024;
const MAX_ENTRIES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    conversation: String,
    #[serde(default)]
    native: Option<String>,
}

struct Context {
    key: String,
}

enum Job {
    Discovery {
        saved: Saved,
        reply: mpsc::Receiver<Result<Vec<Info>, String>>,
    },
    History {
        saved: Saved,
        restoring: bool,
    },
    Attaching,
}

#[derive(Default)]
pub(super) struct State {
    records: BTreeMap<String, Saved>,
    // store() acknowledges only the records edited in this window; untouched
    // projects are merged from storage and are not rewritten from a stale map.
    changed: RefCell<BTreeMap<String, Option<Saved>>>,
    context: Option<Context>,
    attempted: bool,
    job: Option<Job>,
}

fn read(storage: Option<&dyn eframe::Storage>) -> BTreeMap<String, Saved> {
    storage
        .and_then(|s| s.get_string(STORAGE_KEY))
        .filter(|data| data.len() <= MAX_BYTES)
        .and_then(|data| serde_json::from_str::<BTreeMap<String, Saved>>(&data).ok())
        .filter(|entries| entries.len() <= MAX_ENTRIES)
        .unwrap_or_default()
        .into_iter()
        .filter(|(key, value)| {
            key.len() == 64
                && key.bytes().all(|c| c.is_ascii_hexdigit())
                && !value.conversation.is_empty()
                && value.conversation.len() <= 1024
                && value.native.as_ref().is_none_or(|id| id.len() <= 256)
        })
        .collect()
}

impl State {
    pub fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        Self {
            records: read(storage),
            ..Default::default()
        }
    }

    pub fn store(&self, storage: &mut dyn eframe::Storage) {
        if self.changed.borrow().is_empty() {
            return;
        }
        let mut records = read(Some(storage));
        for (key, saved) in self.changed.borrow().iter() {
            if let Some(saved) = saved {
                records.insert(key.clone(), saved.clone());
            } else {
                records.remove(key);
            }
        }
        while records.len() > MAX_ENTRIES
            || serde_json::to_vec(&records).is_ok_and(|data| data.len() > MAX_BYTES)
        {
            let key = records
                .keys()
                .find(|key| self.context.as_ref().is_none_or(|c| c.key != **key))
                .cloned()
                .unwrap();
            records.remove(&key);
        }
        if let Ok(data) = serde_json::to_string(&records)
            && data.len() <= MAX_BYTES
        {
            storage.set_string(STORAGE_KEY, data);
            self.changed.borrow_mut().clear();
        }
    }

    /// Return whether an automatic history browser from the old context must close.
    pub fn observe_context(&mut self, environment: &Environment, config: &Config) -> bool {
        let policy = crate::sessions::fingerprint(&environment.plan);
        // Only this provider's executable/store and authority identify its last
        // chat. Editing another provider or changing model/tone must not lose it.
        let program = if config.provider.is_claude() {
            &config.claude_program
        } else if config.provider.is_acp() {
            &config.acp_program
        } else {
            &config.codex
        };
        let arguments = if config.provider.is_acp() {
            config.acp_arguments()
        } else {
            &[]
        };
        let endpoint = if config.provider.is_local() {
            config.local_url.as_str()
        } else {
            ""
        };
        let server = if config.provider.is_local() {
            config.model_server.as_str()
        } else {
            ""
        };
        let data = serde_json::to_vec(&(
            &environment.key,
            policy,
            config.provider,
            program,
            arguments,
            config.access,
            config.approval,
            config.network,
            endpoint,
            server,
        ))
        .unwrap_or_default();
        let key = format!("{:x}", Sha256::digest(data));
        if self.context.as_ref().is_some_and(|c| c.key == key) {
            return false;
        }
        let history = matches!(self.job, Some(Job::History { .. }));
        self.job = None;
        self.attempted = false;
        self.context = Some(Context { key });
        history
    }

    pub fn active(&self) -> bool {
        self.job.is_some()
    }
    pub fn reset_attempt(&mut self) {
        self.attempted = false;
    }
    pub fn finish(&mut self) {
        self.job = None;
        self.attempted = true;
    }

    pub fn forget_current(&mut self) -> bool {
        let Some(context) = &self.context else {
            return false;
        };
        if self.records.remove(&context.key).is_none() {
            return false;
        }
        self.changed.get_mut().insert(context.key.clone(), None);
        true
    }

    fn remember(&mut self, conversation: &str, native: Option<&str>) -> bool {
        let Some(context) = &self.context else {
            return false;
        };
        if conversation.is_empty()
            || conversation.len() > 1024
            || native.is_some_and(|id| id.len() > 256)
        {
            return false;
        }
        let saved = Saved {
            conversation: conversation.into(),
            native: native.map(str::to_owned),
        };
        if self.records.get(&context.key) == Some(&saved) {
            return false;
        }
        self.records.insert(context.key.clone(), saved.clone());
        self.changed
            .get_mut()
            .insert(context.key.clone(), Some(saved));
        while self.records.len() > MAX_ENTRIES {
            let key = self
                .records
                .keys()
                .find(|key| **key != context.key)
                .cloned()
                .unwrap();
            self.records.remove(&key);
        }
        true
    }
}

impl Agents {
    pub(super) fn cancel_reopen(&mut self) {
        if matches!(self.reopen.job, Some(Job::History { .. })) {
            self.browser = None;
            self.history_open = false;
        }
        self.reopen.finish();
    }

    pub(super) fn remember_conversation(&mut self) {
        if self.reopen.active()
            || self.attaching
            || !self.chat.connected()
            || !self.chat.controls_match(&self.config)
        {
            return;
        }
        if let Some(id) = self.chat.conversation_id() {
            self.pending |= self.reopen.remember(id, self.chat.native_id());
        }
    }

    pub(super) fn begin_reopen(&mut self, environment: &Environment, ctx: &egui::Context) {
        if !self.reopen_last_conversation
            || self.reopen.attempted
            || !environment.has_project
            || self.chat.connected()
            || self.chat.conversation_id().is_some()
            || self.chat.busy
            || self.chat.stopping()
            || self.chat.work_pending()
            || self.attaching
            || self.browser.is_some()
            || self.history_open
            || !self.draft.is_empty()
            || !self.chat.messages.is_empty()
            || !self.files.files.is_empty()
            || self.files.pending
            || !self.queue.is_empty()
        {
            return;
        }
        self.reopen.attempted = true;
        let Some(saved) = self
            .reopen
            .context
            .as_ref()
            .and_then(|c| self.reopen.records.get(&c.key))
            .cloned()
        else {
            return;
        };
        let launch = self.launch(environment);
        let (sender, reply) = mpsc::channel();
        self.reopen.job = Some(Job::Discovery { saved, reply });
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let result = agent::background::request(&launch, rode_session::Request::Agents)
                .and_then(|reply| match reply.response {
                    rode_session::Response::Agents(agents) => Ok(agents),
                    response => anyhow::bail!("Unexpected agent discovery response: {response:?}"),
                })
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(result);
            wake.request_repaint();
        });
        ctx.request_repaint();
    }

    pub(super) fn poll_reopen(&mut self, environment: &Environment, ctx: &egui::Context) {
        if !self.reopen.active() {
            return;
        }
        if !self.reopen_last_conversation
            || !self.draft.is_empty()
            || !self.files.files.is_empty()
            || self.files.pending
        {
            self.cancel_reopen();
            return;
        }
        let Some(job) = self.reopen.job.take() else {
            return;
        };
        match job {
            Job::Discovery { saved, reply } => match reply.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    self.reopen.job = Some(Job::Discovery { saved, reply });
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.reopen_failed("Agent discovery ended before replying")
                }
                Ok(Err(error)) => self.reopen_failed(&error),
                Ok(Ok(items)) => {
                    if let Some(info) = items.into_iter().find(|i| {
                        Some(i.id.as_str()) == saved.native.as_deref() && !i.history_browser
                    }) {
                        if info.attached {
                            self.reopen_failed("The last conversation is controlled by another window. Use Running to return to it or explicitly take over.");
                        } else if info.provider != self.config.provider
                            || Path::new(&info.root) != Path::new(&environment.plan.root)
                            || info.policy != crate::sessions::fingerprint(&environment.plan)
                        {
                            self.reopen_failed("The last conversation has a different project or sandbox policy. Use Running to inspect it.");
                        } else {
                            self.attach_running(self.launch(environment), info, false, ctx);
                            self.reopen.job = Some(Job::Attaching);
                        }
                    } else {
                        let context = ctx.clone();
                        match agent::history::Browser::open_service(
                            self.launch(environment),
                            Arc::new(move || context.request_repaint()),
                        ) {
                            Ok(browser) => {
                                self.browser = Some(browser);
                                self.history_open = true;
                                self.reopen.job = Some(Job::History {
                                    saved,
                                    restoring: false,
                                });
                            }
                            Err(error) => self.reopen_failed(&format!("{error:#}")),
                        }
                    }
                }
            },
            Job::History { saved, restoring } => {
                let Some(browser) = self.browser.as_mut() else {
                    self.reopen.finish();
                    return;
                };
                if browser.busy {
                    self.reopen.job = Some(Job::History { saved, restoring });
                } else if restoring {
                    // Acknowledged restorations are adopted by the normal poll path.
                    // A failed resume leaves History available with backend diagnostics.
                    self.reopen.finish();
                } else if !browser.can_resume {
                    let error = browser.status.clone();
                    self.reopen_failed(&error);
                } else if browser
                    .entries
                    .iter()
                    .any(|entry| entry.id == saved.conversation)
                {
                    match browser.resume(&saved.conversation) {
                        Ok(()) => {
                            self.reopen.job = Some(Job::History {
                                saved,
                                restoring: true,
                            })
                        }
                        Err(error) => self.reopen_failed(&format!("{error:#}")),
                    }
                } else if browser.more {
                    match browser.load_more() {
                        Ok(()) => {
                            self.reopen.job = Some(Job::History {
                                saved,
                                restoring: false,
                            })
                        }
                        Err(error) => self.reopen_failed(&format!("{error:#}")),
                    }
                } else {
                    // Listings have backend and browse limits. A missing row
                    // does not prove that the remembered conversation was deleted.
                    self.browser = None;
                    self.history_open = false;
                    self.reopen_failed("The last conversation was not found in the available history. Choose History or start a new chat.");
                }
            }
            Job::Attaching => {
                if self.chat.connected() {
                    self.reopen.finish();
                } else if !self.chat.work_pending() && !self.chat.busy {
                    self.attaching = false;
                    self.reopen.finish();
                } else {
                    self.reopen.job = Some(Job::Attaching);
                }
            }
        }
    }

    fn reopen_failed(&mut self, error: &str) {
        self.reopen.finish();
        self.chat
            .notice(&format!("Cannot reopen the last conversation: {error}"));
    }
}

#[cfg(test)]
mod tests;
