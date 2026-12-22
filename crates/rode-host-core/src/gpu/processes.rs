//! NVIDIA compute clients and standard DRM fdinfo; no shell, sampling sleep or process control.
use super::*;
use std::{
    collections::{BTreeMap, HashSet},
    process::Command,
    time::Duration,
};

const LIMIT: usize = 512;

/// Read process activity from installed driver tools and readable Linux DRM metadata.
pub fn collect(root: &Path) -> Activity {
    let mut result = Activity::default();
    let mut command = Command::new("nvidia-smi");
    command.current_dir(root).args([
        "--query-compute-apps=gpu_uuid,pid,process_name,used_gpu_memory",
        "--format=csv,noheader,nounits",
    ]);
    let nvidia = match crate::project::run(command, vec![], Duration::from_secs(3)) {
        Ok(output) if output.success() => {
            result.processes = parse_nvidia(&output.stdout, &mut result.note);
            true
        }
        Ok(_) => {
            note(
                &mut result.note,
                "NVIDIA process data is unavailable from the driver.",
            );
            false
        }
        Err(_) => false,
    };
    let accounts = accounts();
    for process in &mut result.processes {
        enrich(process, Path::new("/proc"), &accounts);
    }
    let drm_available = fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .take(256)
        .any(|entry| {
            read(entry.path().join("device/vendor")).is_some_and(|vendor| vendor.trim() != "0x10de")
        });
    if drm_available {
        drm(Path::new("/proc"), &accounts, &mut result, 8192);
    }
    if !nvidia && result.processes.is_empty() {
        note(
            &mut result.note,
            "No readable GPU process data. Driver support and host process permissions determine visibility.",
        );
    }
    result.processes.sort_by_key(|p| {
        (
            !p.own,
            std::cmp::Reverse(p.memory.unwrap_or(0)),
            p.pid,
            p.gpu.clone(),
        )
    });
    result
}

pub(super) fn parse_nvidia(text: &str, notes: &mut String) -> Vec<Process> {
    let mut rows = vec![];
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Some(fields) = csv(line).filter(|v| v.len() == 4) else {
            note(notes, "Some NVIDIA process records could not be read.");
            continue;
        };
        let Ok(pid) = fields[1].parse::<u32>() else {
            continue;
        };
        if pid == 0 || !(fields[0].starts_with("GPU-") || fields[0].starts_with("MIG-")) {
            continue;
        }
        if rows.len() == LIMIT {
            note(notes, "GPU process list truncated at 512 records.");
            break;
        }
        rows.push(Process {
            gpu: fields[0].clone(),
            pid,
            name: fields[2].chars().take(256).collect(),
            memory: fields[3]
                .parse::<u64>()
                .ok()
                .and_then(|n| n.checked_mul(1024 * 1024)),
            ..Default::default()
        });
    }
    rows
}

fn accounts() -> BTreeMap<u32, String> {
    read("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split(':').collect();
            Some((
                fields.get(2)?.parse().ok()?,
                fields.first()?.chars().take(64).collect(),
            ))
        })
        .collect()
}

pub(super) fn job(cgroup: &str) -> Option<String> {
    cgroup
        .lines()
        .flat_map(|line| line.split('/'))
        .find_map(|part| {
            let rest = part.strip_prefix("job_")?;
            let id: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            (!id.is_empty()
                && id.len() <= 20
                && rest[id.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| c == '.' || c == '-'))
            .then_some(id)
        })
}

fn enrich(process: &mut Process, proc: &Path, accounts: &BTreeMap<u32, String>) {
    let path = proc.join(process.pid.to_string());
    let status = read(path.join("status")).unwrap_or_default();
    process.uid = status.lines().find_map(|line| {
        line.strip_prefix("Uid:")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    });
    process.own = process.uid == Some(unsafe { libc::geteuid() });
    process.user = process
        .uid
        .map(|uid| {
            accounts
                .get(&uid)
                .cloned()
                .unwrap_or_else(|| uid.to_string())
        })
        .unwrap_or_else(|| "Unknown".into());
    process.job = read(path.join("cgroup")).and_then(|text| job(&text));
    process.name = read(path.join("comm"))
        .map(|name| name.trim().chars().take(256).collect())
        .unwrap_or_else(|| {
            process
                .name
                .split_whitespace()
                .next()
                .unwrap_or("Unknown")
                .chars()
                .take(256)
                .collect()
        });
}

pub(super) fn drm(
    proc: &Path,
    accounts: &BTreeMap<u32, String>,
    result: &mut Activity,
    file_budget: usize,
) {
    let Ok(dirs) = fs::read_dir(proc) else {
        return;
    };
    let mut inspected = 0;
    let mut files = 0;
    for path in dirs.flatten() {
        let Ok(pid) = path.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        inspected += 1;
        if inspected > 8192 {
            note(
                &mut result.note,
                "DRM process scan is limited to 8192 processes.",
            );
            break;
        }
        let Ok(fds) = fs::read_dir(path.path().join("fdinfo")) else {
            continue;
        };
        let mut clients = HashSet::new();
        let mut devices: BTreeMap<String, Option<u64>> = BTreeMap::new();
        let mut exhausted = false;
        for (index, fd) in fds.flatten().enumerate() {
            if index == 256 {
                note(
                    &mut result.note,
                    "DRM process visibility is incomplete: some processes have more than 256 open files.",
                );
                break;
            }
            if files == file_budget {
                note(
                    &mut result.note,
                    "DRM process visibility is incomplete: the bounded scan budget was reached.",
                );
                exhausted = true;
                break;
            }
            files += 1;
            let Some(text) = read(fd.path()) else {
                continue;
            };
            let Some((gpu, client, memory)) = parse_drm(&text) else {
                continue;
            };
            if !clients.insert((gpu.clone(), client)) {
                continue;
            }
            devices
                .entry(gpu)
                .and_modify(|sum| *sum = sum.zip(memory).and_then(|(a, b)| a.checked_add(b)))
                .or_insert(memory);
        }
        for (gpu, memory) in devices {
            if result.processes.len() == LIMIT {
                note(
                    &mut result.note,
                    "GPU process list truncated at 512 records.",
                );
                return;
            }
            let mut process = Process {
                gpu,
                pid,
                memory,
                ..Default::default()
            };
            enrich(&mut process, proc, accounts);
            result.processes.push(process);
        }
        if exhausted {
            return;
        }
    }
}

pub(super) fn parse_drm(text: &str) -> Option<(String, String, Option<u64>)> {
    let fields: BTreeMap<_, _> = text
        .lines()
        .filter_map(|line| line.split_once(':').map(|(k, v)| (k.trim(), v.trim())))
        .collect();
    if fields.get("drm-driver")?.contains("nvidia") {
        return None;
    }
    let gpu = pci_id(fields.get("drm-pdev")?)?;
    let client = fields
        .get("drm-client-id")?
        .parse::<u64>()
        .ok()?
        .to_string();
    let memory = ["drm-resident-vram", "drm-memory-vram", "drm-total-vram"]
        .into_iter()
        .find_map(|key| {
            let mut parts = fields.get(key)?.split_whitespace();
            let count = parts.next()?.parse::<u64>().ok()?;
            let unit = match parts.next().unwrap_or("B") {
                "B" => 1,
                "KiB" | "kB" => 1024,
                "MiB" => 1024 * 1024,
                _ => return None,
            };
            count.checked_mul(unit)
        });
    Some((gpu, client, memory))
}
