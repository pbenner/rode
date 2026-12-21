//! Runtime admission, registry identity and retained job lifetime.
use super::*;
use serde_json::Value;

#[derive(Default)]
/// Host registry of retained computation; completed persistent state
/// can remain discoverable until an explicit End removes it.
pub(crate) struct Store {
    pub(super) jobs: Arc<Mutex<HashMap<String, Arc<Job>>>>,
}
impl Store {
    /// Keep a shared allocation until its last controller has reaped its
    /// processes. Retained output from completed runtimes is not a consumer.
    pub fn uses_allocation(&self, name: &str) -> bool {
        self.jobs.lock().unwrap().values().any(|job| {
            !job.completed.load(Ordering::Acquire)
                && job
                    .shared
                    .lock()
                    .unwrap()
                    .view
                    .info
                    .target
                    .as_ref()
                    .is_some_and(|target| target.name == name)
        })
    }

    /// Resolve a ready model under its original policy and retain it for one agent.
    pub fn inference(
        &self,
        id: &str,
        policy: &str,
        root: &str,
    ) -> Result<(crate::inference::Endpoint, crate::inference::Lease)> {
        let job = self.find(id, policy)?;
        let shared = job.shared.lock().unwrap();
        ensure!(
            shared.view.info.kind == Kind::Inference
                && shared.view.info.root == root
                && shared.view.info.alive
                && !shared.view.info.busy
                && !job.stop.load(Ordering::Acquire),
            "Model server is not ready; open Slurm and inspect its log"
        );
        let endpoint = shared
            .model_endpoint
            .clone()
            .context("Model server is not ready")?;
        Ok((
            endpoint,
            crate::inference::Lease::new(job.dependents.clone()),
        ))
    }
    fn reap_unattached(&self) {
        self.jobs.lock().unwrap().retain(|_, job| {
            let shared = job.shared.lock().unwrap();
            !(job.completed.load(Ordering::Acquire)
                && !shared.view.info.persistent
                && !shared.view.info.attached
                && (shared.ever_attached || job.created.elapsed() > Duration::from_secs(30)))
        });
    }
    /// Report any retained runtime record, including completed persistent inspection/output state.
    pub fn live(&self) -> bool {
        self.reap_unattached();
        !self.jobs.lock().unwrap().is_empty()
    }
    /// Return retained runtime metadata sorted by creation time without starting a controller.
    pub fn list(&self) -> Vec<Info> {
        self.reap_unattached();
        let mut infos: Vec<_> = self
            .jobs
            .lock()
            .unwrap()
            .values()
            .map(|j| j.shared.lock().unwrap().view.info.clone())
            .collect();
        infos.sort_by_key(|i| i.created);
        infos
    }
    /// Resolve a captured ID only under its original sandbox-policy fingerprint; reject absence or mismatch.
    pub(super) fn find(&self, id: &str, policy: &str) -> Result<Arc<Job>> {
        ensure!(valid_id(id), "Invalid runtime ID");
        let job = self
            .jobs
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .context("Runtime is no longer available; refresh the running list")?;
        ensure!(
            job.shared.lock().unwrap().view.info.policy == policy,
            "Open this runtime's original project and sandbox policy before attaching"
        );
        Ok(job)
    }
    /// Signal termination and discard of retained state; running controller cleanup is
    /// asynchronous, while already completed records can be removed immediately.
    pub fn end(&self, id: &str, policy: &str) -> Result<()> {
        let job = self.find(id, policy)?;
        job.discard.store(true, Ordering::Release);
        job.stop.store(true, Ordering::Release);
        job.changed.notify_all();
        if job.completed.load(Ordering::Acquire) {
            self.jobs.lock().unwrap().remove(id);
        }
        Ok(())
    }
    /// Validate bounded launch metadata and reserve a registry slot before starting its worker.
    /// An existing ID with the same policy returns its current metadata; a different policy
    /// fails. The returned starting record is not proof that subprocess startup succeeded.
    pub fn create(&self, mut spec: Spec) -> Result<Info> {
        rode_host_core::private_tmp::apply(&mut spec.env)?;
        ensure!(
            spec.sources.len() <= 128
                && serde_json::to_vec(&spec.sources)?.len() <= 64 * 1024
                && spec.sources.iter().all(|(path, digest)| path.len() <= 4096
                    && digest.len() == 64
                    && digest.bytes().all(|v| v.is_ascii_hexdigit())),
            "Invalid debugger source digests"
        );
        ensure!(
            spec.python.len() <= 4096 && !spec.python.contains('\0'),
            "Runtime interpreter metadata is invalid or exceeds its limit"
        );
        if let Some(target) = &spec.target {
            target.validate()?;
        }
        ensure!(
            valid_id(&spec.id) && valid_name(&spec.name),
            "Invalid runtime ID/name"
        );
        ensure!(
            Path::new(&spec.root).is_absolute()
                && spec.root.len() <= 4096
                && spec.document.len() <= 4096,
            "Invalid runtime project/document path"
        );
        ensure!(
            spec.policy.len() == 64 && spec.policy.bytes().all(|v| v.is_ascii_hexdigit()),
            "Invalid runtime policy fingerprint"
        );
        spec.validate_command()?;
        ensure!(
            spec.env
                .iter()
                .all(|(k, v)| !k.is_empty() && !k.contains(['=', '\0']) && !v.contains('\0'))
                && spec
                    .env
                    .iter()
                    .map(|(k, v)| k.len() + v.len())
                    .sum::<usize>()
                    <= 128 * 1024,
            "Invalid runtime environment"
        );
        let (kind, configuration) = match &spec.start {
            Start::Inference { profile, .. } => {
                profile.validate()?;
                (Kind::Inference, profile.model_id.clone())
            }
            Start::Notebook { name } => {
                ensure!(
                    !name.is_empty()
                        && name.len() <= 128
                        && name
                            .chars()
                            .all(|v| v.is_ascii_alphanumeric() || "._-".contains(v)),
                    "Invalid kernelspec"
                );
                (Kind::Notebook, name.clone())
            }
            Start::Debugger { settings, launch } => {
                settings.validate()?;
                ensure!(
                    settings.config == launch.config,
                    "Debugger launch/settings mismatch"
                );
                (Kind::Debugger, settings.config.backend.label().into())
            }
        };
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(job) = jobs.get(&spec.id) {
            let shared = job.shared.lock().unwrap();
            ensure!(
                shared.view.info.policy == spec.policy
                    && shared.view.info.root == spec.root
                    && shared.view.info.kind == kind
                    && shared.view.info.target == spec.target
                    && job.model_profile.as_ref()
                        == match &spec.start {
                            Start::Inference { profile, .. } => Some(profile),
                            _ => None,
                        },
                "Runtime ID belongs to another configuration or policy"
            );
            return Ok(shared.view.info.clone());
        }
        if let Start::Inference { profile, .. } = &spec.start {
            ensure!(
                !jobs.values().any(|job| {
                    let shared = job.shared.lock().unwrap();
                    job.model_profile
                        .as_ref()
                        .is_some_and(|p| p.model_id == profile.model_id)
                        && shared.view.info.policy == spec.policy
                        && shared.view.info.target == spec.target
                        && shared.view.info.alive
                        && !job.stop.load(Ordering::Acquire)
                }),
                "This model ID already has a server on the selected execution target; select the existing server in Agent settings"
            );
        }
        ensure!(
            jobs.len() < 32,
            "At most 32 retained runtimes; end an old runtime first"
        );
        let info = Info {
            sources: spec.sources.clone(),
            id: spec.id.clone(),
            name: spec.name.clone(),
            kind,
            root: spec.root.clone(),
            policy: spec.policy.clone(),
            mode: spec.mode.clone(),
            document: spec.document.clone(),
            target: spec.target.clone(),
            python: spec.python.clone(),
            configuration,
            profile_scope: match &spec.start {
                Start::Inference { scope, .. } => *scope,
                _ => None,
            },
            alive: true,
            busy: true,
            status: "Starting…".into(),
            attached: false,
            persistent: spec.persistent,
            created: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        };
        let (input, commands) = mpsc::sync_channel(64);
        let model_profile = if let Start::Inference { profile, .. } = &spec.start {
            Some(profile.clone())
        } else {
            None
        };
        let job = Arc::new(Job {
            _runtime_images: rode_host_core::runtime_cache::retention::retain_all(
                spec.prefix.iter().chain(&spec.argv).map(String::as_str),
            )?,
            _helpers: rode_host_core::temporary::retain_helpers(
                spec.prefix.iter().chain(&spec.argv).map(String::as_str),
            )?,
            model_profile: model_profile.clone(),
            dependents: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            shared: Mutex::new(Shared {
                model_endpoint: None,
                view: View {
                    inference: model_profile.map(|profile| rode_runtime_core::inference::View {
                        profile: Some(profile),
                        ..Default::default()
                    }),
                    output_budget: Default::default(),
                    output_retained_bytes: 0,
                    acknowledgement: String::new(),
                    acknowledgements: vec![],
                    info: info.clone(),
                    runs: vec![],
                    language: Value::Null,
                    python: spec.python.clone(),
                    execution: spec
                        .target
                        .as_ref()
                        .map(|target| format!("Slurm job {}", target.id))
                        .unwrap_or_else(|| "Project host".into()),
                    debugger: None,
                    error: String::new(),
                },
                cells: BTreeMap::new(),
                output_bytes: 0,
                revision: 0,
                terminals: BTreeMap::new(),
                events: VecDeque::new(),
                event_sequence: 0,
                terminal_read_sequence: 0,
                ever_attached: false,
                finished: false,
            }),
            changed: Condvar::new(),
            input,
            stop: AtomicBool::new(false),
            discard: AtomicBool::new(false),
            completed: AtomicBool::new(false),
            created: Instant::now(),
        });
        jobs.insert(spec.id.clone(), job.clone());
        let jobs = Arc::downgrade(&self.jobs);
        std::thread::spawn(move || {
            let id = spec.id.clone();
            execution::run(job.clone(), commands, spec);
            job.completed.store(true, Ordering::Release);
            let shared = job.shared.lock().unwrap();
            let remove = job.discard.load(Ordering::Acquire)
                || (!shared.view.info.persistent
                    && !shared.view.info.attached
                    && shared.ever_attached);
            drop(shared);
            if remove && let Some(jobs) = jobs.upgrade() {
                jobs.lock().unwrap().remove(&id);
            }
        });
        Ok(info)
    }
}
