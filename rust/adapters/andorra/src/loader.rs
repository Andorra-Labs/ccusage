use ccusage_adapter_common::{
    billing::ModelPriceCache, dedupe::dedupe_preferred, flatten_and_sort_entries,
    source::LoadContext, units::read_typed_units_state,
};
use ccusage_core::fast::FxHashSet;

use crate::{LoadedEntry, Result};

use super::{
    parser::{A1Event, ParsedTrajectory, read_run_file, read_trajectory_file},
    paths::{discover_run_files, discover_trajectory_files},
};

pub(crate) struct LoadedAndorra {
    pub(crate) entries: Vec<LoadedEntry>,
    pub(crate) a1_events: Vec<A1Event>,
}

fn trajectory_preferred_over(next: &ParsedTrajectory, old: &ParsedTrajectory) -> bool {
    (next.entries.len(), next.a1_events.len()) > (old.entries.len(), old.a1_events.len())
}

pub(crate) fn load_all(cx: &LoadContext<'_>) -> Result<LoadedAndorra> {
    let mut trajectory_files = discover_trajectory_files(cx.diagnostics)?;
    cx.stale_logs().retain_files(&mut trajectory_files);

    let pricing = cx.pricing.table(cx.shared.mode);
    let tz = cx.window.timezone();

    let loaded_trajectories = read_typed_units_state(
        &trajectory_files,
        cx.shared.single_thread,
        cx.diagnostics,
        |prices: &mut ModelPriceCache, file| {
            Ok::<_, ccusage_adapter_common::UnitError>(read_trajectory_file(
                prices,
                file,
                tz,
                pricing,
                cx.diagnostics,
            ))
        },
    );

    // Deduplicate logical sessions copied across multiple configured ANDORRACODE_HOME roots
    // (e.g., live + archive), keeping the copy with the most recorded responses / A-1 events.
    let deduped_trajectories = dedupe_preferred(
        loaded_trajectories.into_iter().flatten().flatten(),
        |parsed| parsed.session_id.clone(),
        trajectory_preferred_over,
    );

    let mut entry_batches = Vec::with_capacity(deduped_trajectories.len());
    let mut a1_events = Vec::new();
    let mut seen_entry_requests: FxHashSet<String> = FxHashSet::default();
    let mut seen_a1_requests: FxHashSet<String> = FxHashSet::default();

    for parsed in deduped_trajectories {
        let mut unique_entries = Vec::with_capacity(parsed.entries.len());
        for entry in parsed.entries {
            if let Some(ref request_id) = entry.message_id
                && !seen_entry_requests.insert(request_id.clone())
            {
                continue;
            }
            unique_entries.push(entry);
        }
        entry_batches.push(unique_entries);
        for event in parsed.a1_events {
            if let Some(ref request_id) = event.request_id
                && !seen_a1_requests.insert(request_id.clone())
            {
                continue;
            }
            a1_events.push(event);
        }
    }

    let mut run_files = discover_run_files(cx.diagnostics)?;
    cx.stale_logs().retain_files(&mut run_files);
    if !run_files.is_empty() {
        let loaded_runs = read_typed_units_state(
            &run_files,
            cx.shared.single_thread,
            cx.diagnostics,
            |_state: &mut (), file| {
                Ok::<_, ccusage_adapter_common::UnitError>(Some(read_run_file(
                    file,
                    tz,
                    cx.diagnostics,
                )))
            },
        );
        for run_events in loaded_runs.into_iter().flatten().flatten() {
            for event in run_events {
                if let Some(ref request_id) = event.request_id
                    && !seen_a1_requests.insert(request_id.clone())
                {
                    continue;
                }
                a1_events.push(event);
            }
        }
    }

    let entries = flatten_and_sort_entries(entry_batches);
    Ok(LoadedAndorra { entries, a1_events })
}

pub(crate) fn load_entries(cx: &LoadContext<'_>) -> Result<Vec<LoadedEntry>> {
    Ok(load_all(cx)?.entries)
}
