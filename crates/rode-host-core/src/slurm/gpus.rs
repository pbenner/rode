//! GPU accounting and request constraints share syntax but retain distinct totals.
use std::collections::BTreeMap;

fn unset(text: &str) -> bool {
    matches!(text.trim(), "" | "N/A" | "(null)" | "None")
}

/// Decode the same GPU keys from both accounting (`=`) and request (`:`) TRES.
/// Empty names denote the generic total; other names are GPU types.
fn resources(text: &str) -> Option<Vec<(&str, u64)>> {
    let mut resources = vec![];
    for token in text.split(',').map(str::trim) {
        let token = token
            .strip_prefix("gres/")
            .or_else(|| token.strip_prefix("gres:"))
            .unwrap_or(token);
        let Some((key, value)) = token.split_once('=').or_else(|| token.rsplit_once(':')) else {
            if token == "gpu" {
                return None;
            }
            continue;
        };
        let name = if key == "gpu" {
            ""
        } else if let Some(name) = key.strip_prefix("gpu:") {
            if name.is_empty() {
                return None;
            }
            name
        } else {
            continue;
        };
        resources.push((name, value.parse().ok()?));
    }
    Some(resources)
}

/// Read GPU counts from accounting or request TRES, preferring the generic total
/// over typed subtotals to avoid double counting.
pub fn count(text: &str) -> Option<u64> {
    if unset(text) {
        return None;
    }
    let mut typed = 0u64;
    let mut generic = None;
    for (name, count) in resources(text)? {
        if name.is_empty() {
            generic = Some(count);
        } else {
            typed = typed.checked_add(count)?;
        }
    }
    generic.or(Some(typed))
}

/// Combine per-job/node/task/socket constraints on the same GPUs. Match each GPU
/// type across scopes before adding distinct types; generic totals can overlap
/// typed subtotals. Unknown multiplicities and arithmetic overflow stay unknown.
pub(super) fn requested(scopes: [&str; 4], nodes: &str, tasks: &str, sockets: &str) -> Option<u64> {
    let number = |value: &str| value.parse::<u64>().ok().filter(|n| *n > 0);
    let nodes = number(nodes);
    let factors = [
        Some(1),
        nodes,
        number(tasks),
        nodes.and_then(|n| n.checked_mul(number(sockets)?)),
    ];
    let mut totals = BTreeMap::<&str, u64>::new();
    for (scope, factor) in scopes.into_iter().zip(factors) {
        // N/A in these explicit fields means the scope was not requested.
        if unset(scope) {
            continue;
        }
        for (name, count) in resources(scope)? {
            let count = if count == 0 {
                0
            } else {
                count.checked_mul(factor?)?
            };
            let total = totals.entry(name).or_default();
            *total = (*total).max(count);
        }
    }
    let generic = totals.remove("").unwrap_or(0);
    let typed = totals
        .values()
        .try_fold(0u64, |total, n| total.checked_add(*n))?;
    Some(generic.max(typed))
}
