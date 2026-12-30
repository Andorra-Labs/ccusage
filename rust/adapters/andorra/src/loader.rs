use ccusage_adapter_common::{
    billing::ModelPriceCache, flatten_and_sort_entries, source::LoadContext,
    units::read_typed_units_state,
};
use ccusage_core::fast::FxHashSet;

use crate::{LoadedEntry, Result};

use super::{
    parser::{A1Event, read_run_file, read_trajectory_file},
    paths::{discover_run_files, discover_trajectory_files},
};

pub(crate) struct LoadedAndorra {
    pub(crate) entries: Vec<LoadedEntry>,
    pub(crate) a1_events: Vec<A1Event>,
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

    let mut entry_batches = Vec::with_capacity(loaded_trajectories.len());
    let mut a1_events = Vec::new();
    let mut seen_requests: FxHashSet<String> = FxHashSet::default();

    for parsed in loaded_trajectories.into_iter().flatten().flatten() {
        entry_batches.push(parsed.entries);
        for event in parsed.a1_events {
            if let Some(ref request_id) = event.request_id
                && !seen_requests.insert(request_id.clone())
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
                    && !seen_requests.insert(request_id.clone())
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
