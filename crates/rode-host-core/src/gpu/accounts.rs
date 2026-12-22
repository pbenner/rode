//! Host-local account names, including NSS directory accounts absent from /etc/passwd.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    process::Command,
    sync::{Mutex, OnceLock, atomic::AtomicBool},
    time::{Duration, Instant},
};

const FOUND_TTL: Duration = Duration::from_secs(300);
const MISSING_TTL: Duration = Duration::from_secs(30);

struct Entry {
    name: Option<String>,
    checked: Instant,
}

#[derive(Default)]
struct Cache {
    entries: BTreeMap<u32, Entry>,
}

fn local() -> BTreeMap<u32, String> {
    passwd(&read("/etc/passwd").unwrap_or_default())
}

pub(super) fn resolve(processes: &mut [Process], root: &Path) {
    // Each cache lives in the process doing the lookup: the desktop for local
    // monitoring, or that SSH host's gateway. Names cannot cross host boundaries.
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let local = local();
    let Ok(mut cache) = CACHE.get_or_init(Mutex::default).try_lock() else {
        assign(processes, &local, None);
        return;
    };
    cache.resolve(processes, &local, Instant::now(), |uids| {
        // Use the host's libc/NSS tool, including from the static musl helper,
        // rather than blocking a Rust thread inside an unbounded LDAP lookup.
        let mut command = Command::new("getent");
        command.current_dir(root);
        lookup(command, uids)
    });
}

impl Cache {
    fn resolve(
        &mut self,
        processes: &mut [Process],
        local: &BTreeMap<u32, String>,
        now: Instant,
        lookup: impl FnOnce(&[u32]) -> BTreeMap<u32, String>,
    ) {
        let uids: BTreeSet<_> = processes
            .iter()
            .filter_map(|process| process.uid)
            .filter(|uid| !local.contains_key(uid))
            .collect();
        // At most the bounded process list's owners are retained in RAM.
        self.entries.retain(|uid, _| uids.contains(uid));
        let missing: Vec<_> = uids
            .into_iter()
            .filter(|uid| {
                self.entries.get(uid).is_none_or(|entry| {
                    now.saturating_duration_since(entry.checked)
                        >= if entry.name.is_some() {
                            FOUND_TTL
                        } else {
                            MISSING_TTL
                        }
                })
            })
            .collect();
        if !missing.is_empty() {
            let names = lookup(&missing);
            for uid in missing {
                self.entries.insert(
                    uid,
                    Entry {
                        name: names.get(&uid).cloned(),
                        checked: now,
                    },
                );
            }
        }
        assign(processes, local, Some(&self.entries));
    }
}

fn assign(
    processes: &mut [Process],
    local: &BTreeMap<u32, String>,
    cached: Option<&BTreeMap<u32, Entry>>,
) {
    for process in processes {
        process.user = process
            .uid
            .map(|uid| {
                local
                    .get(&uid)
                    .or_else(|| cached?.get(&uid)?.name.as_ref())
                    .cloned()
                    .unwrap_or_else(|| uid.to_string())
            })
            .unwrap_or_else(|| "Unknown".into());
    }
}

fn passwd(text: &str) -> BTreeMap<u32, String> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            fields.next()?;
            let uid = fields.next()?.parse().ok()?;
            (!name.is_empty() && name.len() <= 256 && !name.chars().any(char::is_control))
                .then(|| (uid, name.to_owned()))
        })
        .collect()
}

fn lookup(mut command: Command, uids: &[u32]) -> BTreeMap<u32, String> {
    if uids.is_empty() {
        return Default::default(); // Never enumerate the directory.
    }
    command.arg("passwd").args(uids.iter().map(u32::to_string));
    let Ok(output) = crate::command::capture_bounded(
        command,
        std::io::empty(),
        Duration::from_secs(2),
        &AtomicBool::new(false),
        128 * 1024,
    ) else {
        return Default::default();
    };
    // getent exits with 2 when some keys are unknown; retain the successful rows.
    if !matches!(output.status.code(), Some(0 | 2)) {
        return Default::default();
    }
    passwd(&String::from_utf8_lossy(&output.stdout))
        .into_iter()
        .filter(|(uid, _)| uids.contains(uid))
        .collect()
}

#[cfg(test)]
mod tests;
