//! Host-bound profile presets; execution authority always comes from the current project.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const KEY: &str = "model_host_profiles";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Scope {
    #[default]
    Project,
    Host,
}
impl Scope {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Project => "This project",
            Self::Host => "This host",
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Saved {
    host: ssh::Host,
    profile: Profile,
}

#[derive(Default)]
pub(super) struct Library {
    entries: BTreeMap<String, Saved>,
    pending: bool,
    pub(super) error: Option<String>,
}

fn key(host: &ssh::Host, name: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(host, name)).expect("serializable profile identity"))
    )
}

/// Decode the same schema for startup and shared-preference merge validation.
pub(crate) fn decode(text: &str) -> anyhow::Result<BTreeMap<String, Saved>> {
    let entries: BTreeMap<String, Saved> = serde_json::from_str(text)?;
    for (id, saved) in &entries {
        saved.host.validate()?;
        saved.profile.validate()?;
        anyhow::ensure!(
            *id == key(&saved.host, &saved.profile.name),
            "Invalid saved model profile identity"
        );
    }
    Ok(entries)
}

impl Library {
    fn load(storage: Option<&dyn eframe::Storage>, warnings: &mut Vec<String>) -> Self {
        let Some(text) = storage.and_then(|s| s.get_string(KEY)) else {
            return Self::default();
        };
        match decode(&text) {
            Ok(entries) => Self {
                entries,
                ..Default::default()
            },
            Err(error) => {
                let message = format!(
                    "Host model profiles could not be loaded; existing data is preserved: {error:#}"
                );
                warnings.push(message.clone());
                Self {
                    error: Some(message),
                    ..Default::default()
                }
            }
        }
    }

    fn profiles(&self, host: &ssh::Host) -> Vec<Profile> {
        let mut profiles: Vec<_> = self
            .entries
            .values()
            .filter(|s| &s.host == host)
            .map(|s| s.profile.clone())
            .collect();
        profiles.sort_by(|a, b| a.name.cmp(&b.name));
        profiles
    }

    fn save(&mut self, host: ssh::Host, profile: Profile) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.error.is_none(),
            "Repair saved host model profiles before changing them"
        );
        host.validate()?;
        profile.validate()?;
        let id = key(&host, &profile.name);
        let saved = Saved { host, profile };
        if self.entries.get(&id) != Some(&saved) {
            self.entries.insert(id, saved);
            self.pending = true;
        }
        Ok(())
    }

    fn remove(&mut self, host: &ssh::Host, name: &str) {
        if self.error.is_none() && self.entries.remove(&key(host, name)).is_some() {
            self.pending = true;
        }
    }

    fn store(&mut self, storage: &mut dyn eframe::Storage) {
        if self.pending {
            storage.set_string(
                KEY,
                serde_json::to_string(&self.entries).expect("serializable profiles"),
            );
            self.pending = false;
        }
    }
}

impl State {
    pub(in crate::app) fn load(
        storage: Option<&dyn eframe::Storage>,
        warnings: &mut Vec<String>,
    ) -> Self {
        Self {
            library: Library::load(storage, warnings),
            ..Default::default()
        }
    }
    pub(in crate::app) fn store(&mut self, storage: &mut dyn eframe::Storage) {
        self.library.store(storage);
    }
}

impl EditorApp {
    pub(super) fn model_profile_host(&self) -> ssh::Host {
        ssh::Host::for_profile(
            self.workspace
                .as_ref()
                .and_then(|w| w.remote.as_ref())
                .map(|r| &r.profile),
        )
    }

    pub(super) fn saved_model_profiles(&self) -> Vec<(Scope, Profile)> {
        self.workbench
            .model_profiles()
            .iter()
            .cloned()
            .map(|p| (Scope::Project, p))
            .chain(
                self.models
                    .library
                    .profiles(&self.model_profile_host())
                    .into_iter()
                    .map(|p| (Scope::Host, p)),
            )
            .collect()
    }

    pub(super) fn save_model_profile(&mut self) -> anyhow::Result<()> {
        match self.models.scope {
            Scope::Project => self.workbench.save_model_profile(self.models.draft.clone()),
            Scope::Host => self
                .models
                .library
                .save(self.model_profile_host(), self.models.draft.clone()),
        }
    }

    pub(super) fn delete_model_profile(&mut self, scope: Scope, name: &str) {
        match scope {
            Scope::Project => self.workbench.delete_model_profile(name),
            Scope::Host => self.models.library.remove(&self.model_profile_host(), name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Storage(std::collections::HashMap<String, String>);
    impl eframe::Storage for Storage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.into(), value);
        }
        fn flush(&mut self) {}
    }
    fn profile() -> Profile {
        Profile {
            name: "Shared model".into(),
            model: "/models/shared".into(),
            ..Default::default()
        }
    }

    #[test]
    fn host_profiles_roundtrip_without_crossing_accounts_or_ssh_configurations() {
        let remote = ssh::Profile {
            host: "researcher@compute".into(),
            ..Default::default()
        };
        let host = ssh::Host::for_profile(Some(&remote));
        let mut library = Library::default();
        library.save(host.clone(), profile()).unwrap();
        let mut storage = Storage::default();
        library.store(&mut storage);
        let mut warnings = vec![];
        let mut loaded = Library::load(Some(&storage), &mut warnings);
        assert!(warnings.is_empty());
        assert_eq!(loaded.profiles(&host), vec![profile()]);
        // An equivalent explicit login and another transport still identify this host.
        let mut equivalent = remote.clone();
        equivalent.host = "compute".into();
        equivalent.user = "researcher".into();
        equivalent.backend = ssh::Backend::OpenSsh;
        assert_eq!(
            loaded.profiles(&ssh::Host::for_profile(Some(&equivalent))),
            vec![profile()]
        );
        for field in ["user", "host", "port", "config"] {
            let mut other = equivalent.clone();
            match field {
                "user" => other.user = "another".into(),
                "host" => other.host = "other".into(),
                "port" => other.port = "2222".into(),
                _ => other.config = "/another/ssh-config".into(),
            }
            assert!(
                loaded
                    .profiles(&ssh::Host::for_profile(Some(&other)))
                    .is_empty()
            );
        }
        assert!(loaded.profiles(&ssh::Host::for_profile(None)).is_empty());
        loaded.remove(&host, &profile().name);
        loaded.store(&mut storage);
        assert!(
            Library::load(Some(&storage), &mut warnings)
                .profiles(&host)
                .is_empty()
        );
    }

    #[test]
    fn project_and_host_profiles_are_independent_and_never_grant_sandbox_access() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = EditorApp::new(&cc, Startup::default());
        app.workspace.set_fixture(Some(Workspace {
            root: "/project".into(),
            remote: None,
            connected: true,
            ready: true,
            plan: sandbox::Plan {
                root: "/project".into(),
                active: true,
                requested: true,
                ..Default::default()
            },
            sandbox_options: Default::default(),
        }));
        let before = crate::sessions::fingerprint(&app.session_plan());
        app.models.draft = profile();
        app.models.scope = Scope::Host;
        app.save_model_profile().unwrap();
        assert!(app.workbench.model_profiles().is_empty());
        app.models.scope = Scope::Project;
        app.save_model_profile().unwrap();
        assert_eq!(app.saved_model_profiles().len(), 2);
        app.delete_model_profile(Scope::Host, &profile().name);
        assert_eq!(app.workbench.model_profiles(), &[profile()]);
        assert_eq!(app.models.draft, profile());
        app.models.scope = Scope::Host;
        app.save_model_profile().unwrap();
        app.delete_model_profile(Scope::Project, &profile().name);
        app.reset_project_services();
        app.open_model_server(None);
        assert!(app.models.scope == Scope::Host);
        assert_eq!(app.models.draft, profile());
        assert_eq!(before, crate::sessions::fingerprint(&app.session_plan()));
        assert!(
            app.models.owners.is_empty(),
            "Saving/selecting presets never launches a server"
        );
    }

    #[test]
    fn damaged_host_profiles_are_preserved_while_project_profiles_remain_usable() {
        for damaged in [
            "malformed",
            r#"{"bad":{"host":{"kind":"local","hostname":"host"},"profile":{}}}"#,
        ] {
            let mut storage = Storage(std::collections::HashMap::from([(
                KEY.into(),
                damaged.into(),
            )]));
            let mut warnings = vec![];
            let mut state = State::load(Some(&storage), &mut warnings);
            assert_eq!(warnings.len(), 1);
            assert!(
                state
                    .library
                    .save(ssh::Host::for_profile(None), profile())
                    .is_err()
            );
            state
                .library
                .remove(&ssh::Host::for_profile(None), &profile().name);
            state.store(&mut storage);
            assert_eq!(storage.0[KEY], damaged);
            let ctx = egui::Context::default();
            let cc = eframe::CreationContext::_new_kittest(ctx);
            let mut app = EditorApp::new(&cc, Startup::default());
            app.models = state;
            app.models.scope = Scope::Project;
            app.models.draft = profile();
            app.save_model_profile().unwrap();
            assert_eq!(app.workbench.model_profiles(), &[profile()]);
            app.models.store(&mut storage);
            assert_eq!(storage.0[KEY], damaged);
        }
    }
}
