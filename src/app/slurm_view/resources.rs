//! Shared scheduler resource summaries for allocation controls and read-only monitoring.
use super::*;

pub(in crate::app) fn total(
    ui: &mut egui::Ui,
    resource: &str,
    counts: impl Iterator<Item = Option<u64>>,
) {
    let (total, unknown) = counts.fold((0u64, 0usize), |(total, unknown), count| match count {
        Some(count) => (total.saturating_add(count), unknown),
        None => (total, unknown + 1),
    });
    let units = if total == 1 {
        resource.into()
    } else {
        format!("{resource}s")
    };
    ui.strong(if unknown > 0 && total == 0 {
        format!("Allocated {resource} counts unavailable")
    } else if unknown > 0 {
        format!("{total} {units} confirmed allocated · {unknown} {resource} allocation counts unavailable")
    } else {
        format!("{total} {units} allocated")
    });
}

/// Matching resource labels keep request/allocated semantics independent: a
/// cluster may report allocated CPUs while omitting its allocated GPU counters.
pub(in crate::app) fn job(ui: &mut egui::Ui, job: &slurm::Job, probe: &str) {
    let gpu_confirmed = job.allocated() && job.gpus.is_some();
    let gpu_count = if gpu_confirmed {
        job.gpus
    } else {
        job.requested_gpus
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 20.;
        for (resource, field, count, allocated) in [
            ("CPU", "cpus", job.cpus(), job.allocated()),
            ("GPU", "gpus", gpu_count, gpu_confirmed),
        ] {
            let text = format!(
                "{} {}{} {}",
                count.map(|n| n.to_string()).unwrap_or_else(|| "?".into()),
                resource,
                if count == Some(1) { "" } else { "s" },
                if allocated { "allocated" } else { "requested" }
            );
            let label = ui.add(egui::Label::new(RichText::new(&text).strong()).extend());
            ui_probe::value(ui, &format!("{probe}-{field}:{}", job.id), &label, &text);
            if resource == "GPU" && job.allocated() && !gpu_confirmed {
                label.on_hover_text(
                    "Slurm's allocated GPU count is unavailable; showing its GPU request.",
                );
            }
        }
    });
}
