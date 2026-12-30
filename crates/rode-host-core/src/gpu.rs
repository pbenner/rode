//! Read-only GPU activity and verified Slurm device attribution on one host.
//! Driver identities, scheduler bitmap positions and job-local ordinals are distinct.
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path};

mod accounts;
mod processes;
mod reservations;
pub use processes::collect as processes;
pub use reservations::collect as reservations;

/// A GPU client reported by the driver, enriched only with readable process metadata.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Process {
    /// Driver UUID or normalized PCI identity, never a CUDA ordinal.
    pub gpu: String,
    /// Host PID (not a container-local PID).
    pub pid: u32,
    /// Real user ID from readable /proc status, otherwise the process directory's owner.
    pub uid: Option<u32>,
    /// Account name resolved on this host, or a numeric UID when lookup is unavailable.
    pub user: String,
    /// Whether the available owner UID matches this helper's effective UID.
    pub own: bool,
    /// Slurm job identity from process cgroup membership, when visible.
    pub job: Option<String>,
    /// Driver-reported device memory; None means unavailable.
    pub memory: Option<u64>,
    /// Process name, without command-line arguments or environment variables.
    pub name: String,
}

/// Bounded, current GPU clients on the selected host.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Activity {
    /// Driver-reported compute processes and readable DRM clients.
    pub processes: Vec<Process>,
    /// Driver/permission/truncation limitations, independent of host telemetry.
    pub note: String,
}

/// An owned job's verified device files on this host.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Reservation {
    /// Exact scheduler job identifier.
    pub job: String,
    /// Configured GPU device files in this host's namespace.
    pub devices: Vec<String>,
    /// Driver UUIDs/PCI identities verified against those device files.
    #[serde(default)]
    pub identities: Vec<String>,
}

/// Best-effort mapping; an unavailable map must not be interpreted as no reservation.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Reservations {
    /// Only verified local mappings; other compute nodes are never sampled implicitly.
    pub jobs: Vec<Reservation>,
    /// Why one or more requested jobs could not be mapped.
    pub note: String,
}

/// Normalize both 00000000:03:00.0 and 0000:03:00.0 to one PCI key.
pub fn pci_id(text: &str) -> Option<String> {
    let text = text.trim().trim_matches('"');
    let mut parts = text.split(':');
    let domain = u32::from_str_radix(parts.next()?, 16).ok()?;
    let bus = u8::from_str_radix(parts.next()?, 16).ok()?;
    let (device, function) = parts.next()?.split_once('.')?;
    let device = u8::from_str_radix(device, 16).ok()?;
    let function = u8::from_str_radix(function, 16).ok()?;
    if parts.next().is_some() || domain > u16::MAX as u32 || device > 31 || function > 7 {
        return None;
    }
    Some(format!(
        "pci:{domain:04x}:{bus:02x}:{device:02x}.{function}"
    ))
}

pub(super) fn note(target: &mut String, text: &str) {
    if target.len() < 2048 && !target.contains(text) {
        if !target.is_empty() {
            target.push('\n');
        }
        target.extend(text.chars().take(512));
    }
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(16 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// Small bounded CSV reader for driver records, including quoted names and commas.
pub(crate) fn csv(line: &str) -> Option<Vec<String>> {
    if line.len() > 4096 {
        return None;
    }
    let mut columns = vec![];
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                columns.push(field.trim().to_owned());
                field.clear();
            }
            _ => field.push(c),
        }
    }
    if quoted {
        return None;
    }
    columns.push(field.trim().to_owned());
    Some(columns)
}

#[cfg(test)]
mod tests;
