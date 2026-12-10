//! Bounded, aggregate-only scheduler pressure. No other user's job details leave the host.
use super::*;
use std::collections::{BTreeMap, HashSet};

/// Counts of jobs/tasks visible to the invoking user's scheduler credentials.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobCounts {
    /// Jobs currently running.
    pub running: u64,
    /// Queued jobs, counting pending array elements individually.
    pub queued: u64,
    /// Other active states such as configuring, completing and suspended.
    pub other: u64,
}
/// Scheduler reservations and schedulable idle capacity, not hardware utilization.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Configured resources, including unavailable nodes.
    pub total: u64,
    /// Resources reserved by scheduler jobs.
    pub reserved: u64,
    /// Unreserved resources on responsive, undrained nodes in an up partition.
    pub available: u64,
}
/// Deduplicated node capacity; overlapping partitions must not be summed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capacity {
    /// Scheduler CPU slots.
    pub cpus: Usage,
    /// Scheduler GPU GRES slots, potentially including MIG instances.
    pub gpus: Usage,
    /// Nodes with unknown GPU counts; known GPU figures may be incomplete.
    pub unknown_gpu_nodes: u64,
    /// Unique nodes.
    pub nodes: u64,
    /// Fully idle responsive nodes.
    pub idle_nodes: u64,
    /// Down, drained, unresponsive or otherwise unavailable nodes.
    pub unavailable_nodes: u64,
}
/// One partition's aggregate jobs and capacity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Partition {
    /// Scheduler partition name.
    pub name: String,
    /// Missing means job discovery failed, rather than an empty queue.
    pub jobs: Option<JobCounts>,
    /// Missing means capacity discovery failed.
    pub capacity: Option<Capacity>,
}
/// Small host-side summary. Successful partial queries remain useful independently.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overview {
    /// Overall visible job counts, counting multi-partition jobs once.
    pub jobs: Option<JobCounts>,
    /// Overall visible capacity, counting shared nodes once.
    pub capacity: Option<Capacity>,
    /// Alphabetically sorted partition summaries.
    pub partitions: Vec<Partition>,
    /// Nonfatal partial-discovery explanation.
    pub warning: String,
}

fn add(value: &mut u64, n: u64) -> Result<()> {
    *value = value.checked_add(n).context("Scheduler count overflow")?;
    Ok(())
}
fn tasks(text: &str) -> Result<u64> {
    let text = text.trim();
    if matches!(text, "N/A" | "(null)" | "") {
        return Ok(1);
    }
    let text = text
        .trim_matches(['[', ']'])
        .split('%')
        .next()
        .unwrap_or("");
    let mut total = 0;
    for range in text.split(',') {
        let (range, stride) = range
            .split_once(':')
            .map_or((range, 1), |(r, s)| (r, s.parse().unwrap_or(0)));
        ensure!(stride > 0, "Invalid scheduler array stride");
        let (start, end) = range.split_once('-').unwrap_or((range, range));
        let start = start
            .parse::<u64>()
            .context("Invalid scheduler array start")?;
        let end = end.parse::<u64>().context("Invalid scheduler array end")?;
        ensure!(end >= start, "Invalid scheduler array range");
        add(
            &mut total,
            (end - start)
                .checked_div(stride)
                .and_then(|n| n.checked_add(1))
                .context("Scheduler array count overflow")?,
        )?;
    }
    Ok(total)
}
fn count(counts: &mut JobCounts, state: &str, n: u64) -> Result<()> {
    add(
        match state {
            "RUNNING" => &mut counts.running,
            "PENDING" => &mut counts.queued,
            _ => &mut counts.other,
        },
        n,
    )
}
fn jobs(text: &str) -> Result<(JobCounts, BTreeMap<String, JobCounts>)> {
    let mut total = JobCounts::default();
    let mut partitions = BTreeMap::new();
    for (i, line) in text.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        ensure!(i < 200_000, "Queue overview exceeds 200000 records");
        let fields: Vec<_> = line.split('|').map(str::trim).collect();
        ensure!(
            fields.len() == 3 && !fields[0].is_empty() && !fields[1].is_empty(),
            "Unsupported queue overview record"
        );
        let n = tasks(fields[2])?;
        count(&mut total, fields[1], n)?;
        for partition in fields[0]
            .split(',')
            .map(|s| s.trim().trim_end_matches('*'))
            .collect::<HashSet<_>>()
        {
            ensure!(
                !partition.is_empty() && partition.len() <= 256,
                "Invalid scheduler partition name"
            );
            count(
                partitions.entry(partition.to_owned()).or_default(),
                fields[1],
                n,
            )?;
        }
        ensure!(partitions.len() <= 512, "More than 512 visible partitions");
    }
    Ok((total, partitions))
}

// Commas inside (IDX:0,2-3) or topology suffixes are not GRES separators.
fn gpu_gres(text: &str) -> Option<u64> {
    if matches!(text.trim(), "" | "N/A" | "(null)" | "None") {
        return Some(0);
    }
    let mut depth = 0u32;
    let mut start = 0;
    let mut tokens = vec![];
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth = depth.checked_add(1)?,
            ')' => depth = depth.checked_sub(1)?,
            ',' if depth == 0 => {
                tokens.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    tokens.push(&text[start..]);
    let mut generic = None;
    let mut typed = 0u64;
    for token in tokens {
        let token = token.trim().split('(').next()?;
        if !token.starts_with("gpu:") {
            continue;
        }
        let parts: Vec<_> = token.split(':').collect();
        let n = parts.last()?.parse::<u64>().ok()?;
        if parts.len() == 2 {
            generic = Some(n);
        } else if parts.len() == 3 {
            typed = typed.checked_add(n)?;
        } else {
            return None;
        }
    }
    generic.or(Some(typed))
}
fn node(fields: &[&str]) -> Result<Capacity> {
    let cpus: Vec<_> = fields[2]
        .split('/')
        .map(str::parse::<u64>)
        .collect::<std::result::Result<_, _>>()?;
    ensure!(
        cpus.len() == 4
            && cpus[..3]
                .iter()
                .try_fold(0u64, |sum, n| sum.checked_add(*n))
                == Some(cpus[3]),
        "Unsupported scheduler CPU counts"
    );
    let ready = fields[6].eq_ignore_ascii_case("up")
        && ["idle", "mixed", "allocated"]
            .iter()
            .any(|s| fields[3].eq_ignore_ascii_case(s));
    let mut capacity = Capacity {
        cpus: Usage {
            total: cpus[3],
            reserved: cpus[0],
            available: if ready { cpus[1] } else { 0 },
        },
        nodes: 1,
        idle_nodes: u64::from(ready && fields[3].eq_ignore_ascii_case("idle")),
        unavailable_nodes: u64::from(!ready),
        ..Default::default()
    };
    match (gpu_gres(fields[4]), gpu_gres(fields[5])) {
        (Some(total), Some(reserved)) if reserved <= total => {
            capacity.gpus = Usage {
                total,
                reserved,
                available: if ready { total - reserved } else { 0 },
            }
        }
        _ => capacity.unknown_gpu_nodes = 1,
    }
    Ok(capacity)
}
fn merge(total: &mut Capacity, n: &Capacity) -> Result<()> {
    for (total, n) in [(&mut total.cpus, &n.cpus), (&mut total.gpus, &n.gpus)] {
        add(&mut total.total, n.total)?;
        add(&mut total.reserved, n.reserved)?;
        add(&mut total.available, n.available)?;
    }
    add(&mut total.nodes, n.nodes)?;
    add(&mut total.idle_nodes, n.idle_nodes)?;
    add(&mut total.unavailable_nodes, n.unavailable_nodes)?;
    add(&mut total.unknown_gpu_nodes, n.unknown_gpu_nodes)
}
fn nodes(text: &str) -> Result<(Capacity, BTreeMap<String, Capacity>)> {
    let mut total = Capacity::default();
    let mut partitions = BTreeMap::new();
    let mut hosts = BTreeMap::<String, Capacity>::new();
    let mut pairs = HashSet::new();
    for (i, line) in text.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        ensure!(i < 100_000, "Capacity overview exceeds 100000 node records");
        let mut fields: Vec<_> = line.split('|').map(str::trim).collect();
        ensure!(
            fields.len() == 7 && !fields[0].is_empty() && !fields[1].is_empty(),
            "Unsupported partition capacity record"
        );
        ensure!(
            fields[0].len() <= 256 && fields[1].len() <= 256,
            "Invalid partition or node name"
        );
        fields[0] = fields[0].trim_end_matches('*');
        ensure!(!fields[0].is_empty(), "Invalid partition name");
        let capacity = node(&fields)?;
        // A shared node is available globally if any visible partition can use it.
        // Prefer that record, irrespective of the order sinfo returns partitions.
        hosts
            .entry(fields[1].to_owned())
            .and_modify(|previous| {
                if capacity.unavailable_nodes < previous.unavailable_nodes {
                    *previous = capacity.clone();
                }
            })
            .or_insert_with(|| capacity.clone());
        if pairs.insert((fields[0].to_owned(), fields[1].to_owned())) {
            merge(
                partitions.entry(fields[0].to_owned()).or_default(),
                &capacity,
            )?;
        }
        ensure!(partitions.len() <= 512, "More than 512 visible partitions");
    }
    for capacity in hosts.values() {
        merge(&mut total, capacity)?;
    }
    Ok((total, partitions))
}

/// Query anonymous job/task counts and node capacity independently of a user's allocations.
/// Partial permissions or a missing sinfo do not disable allocation controls.
pub fn overview(root: &Path, queue: &str, info: &str) -> Result<Overview> {
    let read = |command| -> Result<String> {
        let bytes = crate::command::run_bounded_limited(
            command,
            vec![],
            Duration::from_secs(10),
            8 * 1024 * 1024,
        )?;
        String::from_utf8(bytes).context("Scheduler overview is not UTF-8")
    };
    let mut queue = super::command(queue, root);
    queue
        .args([
            "--noheader",
            "--local",
            "--states=PENDING,RUNNING,CONFIGURING,COMPLETING,SUSPENDED,RESIZING",
            "--format",
            "%P|%T|%K",
        ])
        .env("SLURM_BITSTR_LEN", "0");
    let queue = read(queue).and_then(|text| jobs(&text));
    let mut info = super::command(info, root);
    info.args([
        "--Node",
        "--noheader",
        "--local",
        "--Format",
        "PartitionName:0|,NodeList:0|,CPUsState:0|,StateLong:0|,Gres:0|,GresUsed:0|,Available:0",
    ]);
    let info = read(info).and_then(|text| nodes(&text));
    let mut result = Overview::default();
    let mut partitions = BTreeMap::<String, Partition>::new();
    match queue {
        Ok((counts, rows)) => {
            result.jobs = Some(counts);
            for (name, counts) in rows {
                partitions.entry(name).or_default().jobs = Some(counts);
            }
        }
        Err(error) => result.warning = format!("Queue counts unavailable: {error:#}"),
    }
    match info {
        Ok((capacity, rows)) => {
            result.capacity = Some(capacity);
            for (name, capacity) in rows {
                partitions.entry(name).or_default().capacity = Some(capacity);
            }
        }
        Err(error) => {
            if !result.warning.is_empty() {
                result.warning.push('\n');
            }
            result
                .warning
                .push_str(&format!("Partition capacity unavailable: {error:#}"));
        }
    }
    ensure!(
        result.jobs.is_some() || result.capacity.is_some(),
        "{}",
        result.warning
    );
    ensure!(partitions.len() <= 512, "More than 512 visible partitions");
    result.partitions = partitions
        .into_iter()
        .map(|(name, mut row)| {
            row.name = name;
            if result.jobs.is_some() && row.jobs.is_none() {
                row.jobs = Some(Default::default());
            }
            row
        })
        .collect();
    Ok(result)
}

#[cfg(test)]
mod tests;
