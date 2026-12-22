//! Resolve Slurm bitmap positions through the node's final GRES device-file order.
//! The Index= in slurmd's diagnostic is a file suffix, not the allocation bitmap index.
use super::*;
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    process::Command,
    time::{Duration, Instant},
};

/// Query only explicit job IDs, recheck ownership, and map allocations on this node.
pub fn collect(root: &Path, jobs: &[String]) -> Result<Reservations> {
    ensure!(
        jobs.len() <= 512 && jobs.iter().all(|id| crate::slurm::valid_id(id)),
        "Invalid GPU reservation job identifiers"
    );
    let hostname = read("/proc/sys/kernel/hostname")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mut result = Reservations::default();
    let mut allocations = vec![];
    let started = Instant::now();
    for id in jobs.iter().take(16) {
        if started.elapsed() >= Duration::from_secs(8) {
            note(
                &mut result.note,
                "Some GPU reservations could not be inspected within the scheduler query budget.",
            );
            break;
        }
        let mut command = Command::new("scontrol");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("SCONTROL_") || key == "SLURM_CLUSTERS" {
                command.env_remove(key);
            }
        }
        command.current_dir(root).env("LC_ALL", "C").args([
            "--local",
            "--details",
            "show",
            "job",
            id,
        ]);
        match crate::project::run(command, vec![], Duration::from_secs(2)) {
            Ok(output) if output.success() => {
                match local_indices(&output.stdout, &hostname, unsafe { libc::geteuid() }) {
                    Ok(indices) if !indices.is_empty() => allocations.push((id.clone(), indices)),
                    Ok(_) => {}
                    Err(_) => note(
                        &mut result.note,
                        "Some local GPU reservations could not be verified from Slurm job details.",
                    ),
                }
            }
            _ => note(
                &mut result.note,
                "GPU reservation details are unavailable from scontrol on this host.",
            ),
        }
    }
    if jobs.len() > 16 {
        note(
            &mut result.note,
            "GPU device mapping is limited to 16 allocations per refresh.",
        );
    }
    if allocations.is_empty() {
        return Ok(result);
    }
    let slurmd = if std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|path| path.join("slurmd").is_file())
    {
        Path::new("slurmd")
    } else {
        Path::new("/usr/sbin/slurmd")
    };
    let mut command = Command::new(slurmd);
    command.current_dir(root).env("LC_ALL", "C").args(["-G"]);
    // slurmd -G prints the merged node configuration and exits; it starts no daemon or job.
    let mapping = crate::project::run(command, vec![], Duration::from_secs(3)).and_then(|output| {
        ensure!(output.success(), "GRES inspection unavailable");
        device_order(&(output.stdout + "\n" + &output.stderr))
    });
    match mapping {
        Ok(mapping) => {
            let identities = if mapping.iter().any(|file| file.starts_with("/dev/nvidia")) {
                let mut command = Command::new("nvidia-smi");
                command.current_dir(root).args(["-q", "-x"]);
                match crate::project::run(command, vec![], Duration::from_secs(3)).and_then(
                    |output| {
                        ensure!(output.success(), "Driver identity query unavailable");
                        nvidia_devices(&output.stdout)
                    },
                ) {
                    Ok(devices) => devices,
                    Err(_) => {
                        note(
                            &mut result.note,
                            "NVIDIA reservation identities are unavailable; device numbers are not assumed to be driver indices.",
                        );
                        Default::default()
                    }
                }
            } else {
                Default::default()
            };
            for (job, indices) in allocations {
                let devices: Option<Vec<_>> = indices
                    .iter()
                    .map(|index| mapping.get(*index).cloned())
                    .collect();
                match devices {
                    Some(devices) => {
                        let identities = devices
                            .iter()
                            .filter_map(|file| identities.get(file))
                            .flatten()
                            .cloned()
                            .collect();
                        result.jobs.push(Reservation {
                            job,
                            devices,
                            identities,
                        });
                    }
                    None => note(
                        &mut result.note,
                        "Slurm GPU positions could not be matched to local device files.",
                    ),
                }
            }
        }
        Err(_) => note(
            &mut result.note,
            "GPU reservations are known, but their device mapping is unavailable. slurmd -G must expose this node's GRES device files; no GPU index is guessed.",
        ),
    }
    Ok(result)
}

/// NVSMI exposes minor numbers in its XML identity report, not its CSV query fields.
pub(super) fn nvidia_devices(text: &str) -> Result<BTreeMap<String, Vec<String>>> {
    let document = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            nodes_limit: 100_000,
            ..Default::default()
        },
    )?;
    let mut devices = BTreeMap::new();
    let mut unique = BTreeSet::new();
    for gpu in document
        .descendants()
        .filter(|n| n.has_tag_name("gpu"))
        .take(256)
    {
        let value = |tag: &str| {
            gpu.children()
                .find(|n| n.has_tag_name(tag))
                .and_then(|n| n.text())
                .map(str::trim)
        };
        let Some(uuid) = value("uuid").filter(|id| id.starts_with("GPU-") && id.len() < 128) else {
            continue;
        };
        let Some(minor) = value("minor_number").and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let mut ids = vec![uuid.to_owned()];
        if let Some(pci) = gpu.attribute("id").and_then(pci_id) {
            ids.push(pci);
        }
        ensure!(
            unique.insert(uuid.to_owned())
                && devices.insert(format!("/dev/nvidia{minor}"), ids).is_none(),
            "Ambiguous NVIDIA device identity"
        );
    }
    ensure!(!devices.is_empty(), "No readable NVIDIA device identities");
    Ok(devices)
}

/// Match a node range without assigning another compute node's GPUs to this host.
fn node_matches(nodes: &str, host: &str) -> bool {
    let (nodes, host) = if !nodes.contains('.') || !host.contains('.') {
        (
            nodes.split('.').next().unwrap_or(nodes),
            host.split('.').next().unwrap_or(host),
        )
    } else {
        (nodes, host)
    };
    if nodes == host {
        return true;
    }
    let Some((prefix, rest)) = nodes.split_once('[') else {
        return false;
    };
    let Some((range, suffix)) = rest.split_once(']') else {
        return false;
    };
    let Some(number) = host
        .strip_prefix(prefix)
        .and_then(|s| s.strip_suffix(suffix))
    else {
        return false;
    };
    let Ok(value) = number.parse::<u32>() else {
        return false;
    };
    range.split(',').any(|range| {
        let (first, last) = range.split_once('-').unwrap_or((range, range));
        first
            .parse::<u32>()
            .ok()
            .zip(last.parse::<u32>().ok())
            .is_some_and(|(a, b)| {
                value >= a && value <= b && (first.len() == 1 || first.len() == number.len())
            })
    })
}

pub(super) fn local_indices(text: &str, host: &str, uid: u32) -> Result<BTreeSet<usize>> {
    let fields: BTreeMap<_, _> = text
        .split_whitespace()
        .filter_map(|s| s.split_once('='))
        .collect();
    let owner = fields
        .get("UserId")
        .and_then(|s| s.rsplit_once('('))
        .and_then(|(_, n)| n.strip_suffix(')'))
        .and_then(|n| n.parse::<u32>().ok());
    ensure!(owner == Some(uid), "Allocation ownership changed");
    if !matches!(
        fields.get("JobState").copied(),
        Some("RUNNING" | "CONFIGURING" | "SUSPENDED" | "COMPLETING")
    ) {
        return Ok(Default::default());
    }
    let mut result = BTreeSet::new();
    let mut found = false;
    for line in text.lines() {
        let fields: BTreeMap<_, _> = line
            .split_whitespace()
            .filter_map(|s| s.split_once('='))
            .collect();
        if let (Some(nodes), Some(gres)) = (fields.get("Nodes"), fields.get("GRES"))
            && node_matches(nodes, host)
        {
            result.extend(indices(gres)?);
            found = true;
        }
    }
    if !found
        && fields
            .get("NodeList")
            .is_some_and(|nodes| node_matches(nodes, host) && !nodes.contains(['[', ',']))
        && let Some(gres) = fields.get("GresDetail")
    {
        result.extend(indices(gres)?);
    }
    Ok(result)
}

fn indices(gres: &str) -> Result<BTreeSet<usize>> {
    let mut result = BTreeSet::new();
    let mut remaining = gres;
    while let Some(pos) = remaining.find("(IDX:") {
        let resource = remaining[..pos].rsplit([',', ';']).next().unwrap_or("");
        let tail = &remaining[pos + 5..];
        let Some((list, rest)) = tail.split_once(')') else {
            anyhow::bail!("Malformed GPU index list");
        };
        if resource.starts_with("gpu:") || resource == "gpu" {
            for range in list.split(',') {
                let (a, b) = range.split_once('-').unwrap_or((range, range));
                let a: usize = a.parse()?;
                let b: usize = b.parse()?;
                ensure!(
                    a <= b && b < 256,
                    "GPU index list exceeds supported device count"
                );
                result.extend(a..=b);
            }
        }
        remaining = rest;
    }
    Ok(result)
}

pub(super) fn device_order(text: &str) -> Result<Vec<String>> {
    let mut result = vec![];
    let mut unique = BTreeSet::new();
    for line in text.lines() {
        let Some(line) = line.split_once("Gres Name=gpu ").map(|(_, tail)| tail) else {
            continue;
        };
        let fields: BTreeMap<_, _> = line
            .split_whitespace()
            .filter_map(|s| s.split_once('='))
            .collect();
        let file = fields
            .get("File")
            .ok_or_else(|| anyhow::anyhow!("GRES record has no device file"))?;
        let count = fields
            .get("Count")
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(0);
        let files = expand_files(file)?;
        ensure!(
            count == files.len() && count > 0 && result.len() + count <= 256,
            "Ambiguous or shared GRES device mapping"
        );
        for file in files {
            ensure!(unique.insert(file.clone()), "Duplicate GPU device file");
            result.push(file);
        }
    }
    ensure!(!result.is_empty(), "No complete GRES device mapping");
    Ok(result)
}

fn expand_files(file: &str) -> Result<Vec<String>> {
    let valid = |file: &str| {
        file.strip_prefix("/dev/nvidia")
            .or_else(|| file.strip_prefix("/dev/dri/renderD"))
            .or_else(|| file.strip_prefix("/dev/dri/card"))
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    if valid(file) {
        return Ok(vec![file.into()]);
    }
    let (prefix, range) = file
        .split_once('[')
        .ok_or_else(|| anyhow::anyhow!("Unsupported GRES device file"))?;
    let range = range
        .strip_suffix(']')
        .ok_or_else(|| anyhow::anyhow!("Unsupported GRES device range"))?;
    let mut files = vec![];
    for range in range.split(',') {
        let (a, b) = range.split_once('-').unwrap_or((range, range));
        let a: usize = a.parse()?;
        let b: usize = b.parse()?;
        ensure!(
            a <= b && b < 4096 && files.len() + b - a < 256,
            "GRES device range too large"
        );
        for n in a..=b {
            let file = format!("{prefix}{n}");
            ensure!(valid(&file), "Not a GPU device file");
            files.push(file);
        }
    }
    Ok(files)
}
