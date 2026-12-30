use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
    sync::Arc,
};

use ccusage_adapter_common::billing::{ModelPriceCache, billing_route, host_provider};
use ccusage_core::{
    cli::IsoDate,
    cost::PriceTable,
    fast::FxHashMap,
    pricing::MatchKind,
};
use jiff::tz::TimeZone as JiffTimeZone;
use serde::Deserialize;

use crate::{Diagnostics, LoadedEntry, Skip, SkipKind, TimestampMs, TokenUsageRaw, date_at, parse_ts_timestamp};

const UNKNOWN_MODEL: &str = "unknown";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct A1Event {
    pub(crate) date: IsoDate,
    pub(crate) timestamp: TimestampMs,
    pub(crate) session_id: Arc<str>,
    pub(crate) request_id: Option<String>,
    pub(crate) calls: u64,
    pub(crate) bypassed_turns: u64,
    pub(crate) saved_input_tokens: u64,
    pub(crate) saved_output_tokens: u64,
}

#[derive(Default)]
pub(crate) struct ParsedTrajectory {
    pub(crate) session_id: String,
    pub(crate) entries: Vec<LoadedEntry>,
    pub(crate) a1_events: Vec<A1Event>,
}

#[derive(Deserialize)]
struct RawTrajectoryLine {
    #[serde(default)]
    r#type: Option<String>,
    #[serde(default)]
    time: Option<String>,
    #[serde(rename = "sessionId", default)]
    session_id: Option<String>,
    #[serde(rename = "runId", default)]
    run_id: Option<String>,
    #[serde(rename = "nodeId", default)]
    node_id: Option<String>,
    #[serde(rename = "invocationId", default)]
    invocation_id: Option<String>,
    #[serde(rename = "requestId", default)]
    request_id: Option<String>,
    #[serde(rename = "providerId", default)]
    provider_id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    usage: Option<RawUsage>,
    #[serde(default)]
    event: Option<RawRuntimeEvent>,
    #[serde(default)]
    data: Option<RawDecisionData>,
}

#[derive(Deserialize)]
struct RawUsage {
    #[serde(rename = "inputTokens", default)]
    input_tokens: Option<u64>,
    #[serde(rename = "outputTokens", default)]
    output_tokens: Option<u64>,
    #[serde(rename = "cacheRead", default)]
    cache_read: Option<u64>,
    #[serde(rename = "cacheCreation", default)]
    cache_creation: Option<u64>,
    #[serde(rename = "reasoningTokens", default)]
    reasoning_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct RawRuntimeEvent {
    #[serde(default)]
    r#type: Option<String>,
    #[serde(default)]
    data: Option<RawDecisionData>,
}

#[derive(Deserialize)]
struct RawDecisionData {
    #[serde(rename = "runId", default)]
    run_id: Option<String>,
    #[serde(rename = "nodeId", default)]
    node_id: Option<String>,
    #[serde(rename = "invocationId", default)]
    invocation_id: Option<String>,
    #[serde(rename = "requestId", default)]
    request_id: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(rename = "removedExchanges", default)]
    removed_exchanges: Option<u64>,
    #[serde(rename = "estimatedInputTokens", default)]
    estimated_input_tokens: Option<u64>,
    #[serde(rename = "estimatedOutputTokens", default)]
    estimated_output_tokens: Option<u64>,
}

#[derive(Clone, Copy, Default)]
struct OutputHistory {
    tokens: u64,
    calls: u64,
}

fn invocation_key(
    run_id: Option<&str>,
    node_id: Option<&str>,
    invocation_id: Option<&str>,
) -> Option<(String, String, String)> {
    let run_id = run_id?.to_owned();
    let node_id = node_id?.to_owned();
    let inv = invocation_id
        .map(|value| value.chars().take(8).collect::<String>())
        .unwrap_or_default();
    Some((run_id, node_id, inv))
}

fn file_stem_id(path: &Path) -> Arc<str> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .map(Arc::<str>::from)
        .unwrap_or_else(|| Arc::from("unknown"))
}

fn project_name(project_path: &str) -> Arc<str> {
    Path::new(project_path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(Arc::<str>::from)
        .unwrap_or_else(|| Arc::from("andorra"))
}

fn price_model_response(
    prices: &mut ModelPriceCache,
    provider_id: Option<&str>,
    model: &str,
    usage: TokenUsageRaw,
    reasoning_tokens: u64,
    timestamp: TimestampMs,
    pricing: PriceTable<'_>,
) -> (f64, Option<String>, bool) {
    let normalized_provider = provider_id
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("unknown"))
        .map(|value| host_provider(value).unwrap_or(value));
    let route = billing_route(normalized_provider);
    let candidate = normalized_provider.and_then(|provider| {
        let already_prefixed = model
            .split_once('/')
            .is_some_and(|(prefix, _)| prefix.eq_ignore_ascii_case(provider));
        if already_prefixed || provider.eq_ignore_ascii_case("andorra") {
            None
        } else {
            Some(format!("{provider}/{model}"))
        }
    });
    let mut resolve = |map: &ccusage_core::PricingMap| {
        let mut candidates: Vec<(&str, MatchKind)> = Vec::with_capacity(2);
        if let Some(ref qualified) = candidate {
            candidates.push((qualified.as_str(), MatchKind::Exact));
        }
        candidates.push((model, MatchKind::Fuzzy));
        match route {
            Some(route) => map.resolve_handle_on_route(Some(model), &candidates, route),
            None => map.resolve_handle(Some(model), &candidates),
        }
        .map(|(_, handle)| handle)
    };
    prices.price_request(
        (model, normalized_provider, None),
        usage,
        reasoning_tokens,
        timestamp,
        pricing,
        &mut resolve,
    )
}

pub(crate) fn read_trajectory_file(
    prices: &mut ModelPriceCache,
    path: &Path,
    tz: &JiffTimeZone,
    pricing: PriceTable<'_>,
    diagnostics: &Diagnostics,
) -> Option<ParsedTrajectory> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) => {
            diagnostics.record(Skip::unit(path, SkipKind::Unreadable, error));
            return None;
        }
    };
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut line_number = 0u32;
    let mut session_id = file_stem_id(path);
    let mut project_path: Arc<str> = Arc::from("");
    let mut project: Arc<str> = Arc::from("andorra");

    let mut baselines: FxHashMap<(String, String), u64> = FxHashMap::default();
    let mut outputs: FxHashMap<(String, String), OutputHistory> = FxHashMap::default();
    let mut carried: FxHashMap<(String, String, String), u64> = FxHashMap::default();
    let mut parsed = ParsedTrajectory::default();

    loop {
        line.clear();
        line_number = line_number.saturating_add(1);
        let bytes = match reader.read_line(&mut line) {
            Ok(bytes) => bytes,
            Err(error) => {
                diagnostics.record(Skip::unit(path, SkipKind::ReadInterrupted, error));
                break;
            }
        };
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let has_interesting_type = trimmed.contains("\"model.response\"")
            || trimmed.contains("\"decision.")
            || trimmed.contains("\"agent.context.compaction")
            || trimmed.contains("\"agent.context.compacted\"")
            || trimmed.contains("\"session.started\"");
        if !has_interesting_type {
            continue;
        }
        let record: RawTrajectoryLine = match serde_json::from_str(trimmed) {
            Ok(record) => record,
            Err(_) => {
                diagnostics.record(Skip::record(
                    path,
                    line_number,
                    SkipKind::UndecodedUsage,
                    "malformed trajectory JSON line",
                ));
                continue;
            }
        };
        if let Some(id) = record.session_id.as_deref().filter(|id| !id.is_empty()) {
            session_id = Arc::from(id);
        }
        match record.r#type.as_deref() {
            Some("session.started") => {
                if let Some(cwd) = record
                    .cwd
                    .as_deref()
                    .or(record.workspace.as_deref())
                    .filter(|value| !value.is_empty())
                {
                    project_path = Arc::from(cwd);
                    project = project_name(cwd);
                }
            }
            Some("model.response") => {
                let Some(usage) = record.usage else {
                    continue;
                };
                let (Some(input_total), Some(output_tokens)) =
                    (usage.input_tokens, usage.output_tokens)
                else {
                    continue;
                };
                let Some(timestamp) = record.time.as_deref().and_then(parse_ts_timestamp) else {
                    continue;
                };
                let date = date_at(timestamp, tz);
                let cache_read = usage.cache_read.unwrap_or(0).min(input_total);
                let cache_creation = usage.cache_creation.unwrap_or(0);
                let uncached_input = input_total.saturating_sub(cache_read);
                let reasoning_tokens = usage.reasoning_tokens.unwrap_or(0);
                let model = record
                    .model
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or(UNKNOWN_MODEL);

                if let (Some(run_id), Some(node_id)) =
                    (record.run_id.as_deref(), record.node_id.as_deref())
                {
                    let identity = (run_id.to_owned(), node_id.to_owned());
                    baselines.insert(identity.clone(), input_total);
                    let history = outputs.entry(identity).or_default();
                    history.tokens = history.tokens.saturating_add(output_tokens);
                    history.calls = history.calls.saturating_add(1);
                }

                if input_total > 0
                    && let Some(inv_key) = invocation_key(
                        record.run_id.as_deref(),
                        record.node_id.as_deref(),
                        record.invocation_id.as_deref(),
                    )
                    && let Some(&carry) = carried.get(&inv_key)
                    && carry > 0
                {
                    parsed.a1_events.push(A1Event {
                        date,
                        timestamp,
                        session_id: Arc::clone(&session_id),
                        request_id: None,
                        calls: 0,
                        bypassed_turns: 0,
                        saved_input_tokens: carry,
                        saved_output_tokens: 0,
                    });
                }

                let token_usage = TokenUsageRaw {
                    input_tokens: uncached_input,
                    output_tokens,
                    cache_creation_input_tokens: cache_creation,
                    cache_read_input_tokens: cache_read,
                    speed: None,
                    cache_creation: None,
                };
                let (cost, missing_pricing_model, estimated_pricing) = price_model_response(
                    prices,
                    record.provider_id.as_deref(),
                    model,
                    token_usage,
                    reasoning_tokens,
                    timestamp,
                    pricing,
                );

                parsed.entries.push(LoadedEntry {
                    usage: token_usage,
                    message_id: record.request_id,
                    version: None,
                    recorded_cost: None,
                    timestamp,
                    date,
                    project: Arc::clone(&project),
                    session_id: Arc::clone(&session_id),
                    project_path: Arc::clone(&project_path),
                    cost,
                    extra_total_tokens: 0,
                    credits: None,
                    message_count: None,
                    model: Some(model.to_owned()),
                    usage_limit_reset_time: None,
                    missing_pricing_model,
                    stored_cost: None,
                    estimated_pricing,
                });
            }
            Some("runtime.event") => {
                let Some(event) = record.event else {
                    continue;
                };
                let Some(event_type) = event.r#type.as_deref() else {
                    continue;
                };
                let Some(data) = event.data else {
                    continue;
                };
                match event_type {
                    "agent.context.compacted" | "agent.context.compaction.started" => {
                        if data.removed_exchanges != Some(0)
                            && let Some(inv_key) = invocation_key(
                                data.run_id.as_deref(),
                                data.node_id.as_deref(),
                                data.invocation_id.as_deref(),
                            )
                        {
                            carried.remove(&inv_key);
                        }
                    }
                    "decision.completed" => {
                        if data.provider.as_deref() == Some("laya") {
                            continue;
                        }
                        let Some(timestamp) =
                            record.time.as_deref().and_then(parse_ts_timestamp)
                        else {
                            continue;
                        };
                        parsed.a1_events.push(A1Event {
                            date: date_at(timestamp, tz),
                            timestamp,
                            session_id: Arc::clone(&session_id),
                            request_id: data.request_id.filter(|id| !id.is_empty()),
                            calls: 1,
                            bypassed_turns: 0,
                            saved_input_tokens: 0,
                            saved_output_tokens: 0,
                        });
                    }
                    "decision.prompt_reduced" => {
                        let Some(saved_input) = data.estimated_input_tokens.filter(|&v| v > 0)
                        else {
                            continue;
                        };
                        let Some(timestamp) =
                            record.time.as_deref().and_then(parse_ts_timestamp)
                        else {
                            continue;
                        };
                        parsed.a1_events.push(A1Event {
                            date: date_at(timestamp, tz),
                            timestamp,
                            session_id: Arc::clone(&session_id),
                            request_id: None,
                            calls: 0,
                            bypassed_turns: 0,
                            saved_input_tokens: saved_input,
                            saved_output_tokens: 0,
                        });
                    }
                    "decision.turn_bypassed" => {
                        let identity = data
                            .run_id
                            .as_deref()
                            .zip(data.node_id.as_deref())
                            .map(|(r, n)| (r.to_owned(), n.to_owned()));
                        let baseline_input =
                            identity.as_ref().and_then(|id| baselines.get(id).copied());
                        let avg_output = identity
                            .as_ref()
                            .and_then(|id| outputs.get(id))
                            .filter(|history| history.calls > 0)
                            .map(|history| {
                                ((history.tokens as f64) / (history.calls as f64)).round() as u64
                            })
                            .unwrap_or(0);
                        let saved_output = data.estimated_output_tokens.unwrap_or(avg_output);
                        if data.kind.as_deref() != Some("complete")
                            && saved_output > 0
                            && let Some(inv_key) = invocation_key(
                                data.run_id.as_deref(),
                                data.node_id.as_deref(),
                                data.invocation_id.as_deref(),
                            )
                        {
                            let slot = carried.entry(inv_key).or_insert(0);
                            *slot = slot.saturating_add(saved_output);
                        }
                        let Some(timestamp) =
                            record.time.as_deref().and_then(parse_ts_timestamp)
                        else {
                            continue;
                        };
                        let saved_input = data
                            .estimated_input_tokens
                            .filter(|&v| v > 0)
                            .or(baseline_input)
                            .unwrap_or(0);
                        parsed.a1_events.push(A1Event {
                            date: date_at(timestamp, tz),
                            timestamp,
                            session_id: Arc::clone(&session_id),
                            request_id: None,
                            calls: 0,
                            bypassed_turns: 1,
                            saved_input_tokens: saved_input,
                            saved_output_tokens: if saved_input > 0 { saved_output } else { 0 },
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    parsed.session_id = session_id.to_string();
    Some(parsed)
}

pub(crate) fn read_run_file(
    path: &Path,
    tz: &JiffTimeZone,
    diagnostics: &Diagnostics,
) -> Vec<A1Event> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) => {
            diagnostics.record(Skip::unit(path, SkipKind::Unreadable, error));
            return Vec::new();
        }
    };
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let fallback_session = file_stem_id(path);
    let mut events = Vec::new();

    loop {
        line.clear();
        let bytes = match reader.read_line(&mut line) {
            Ok(bytes) => bytes,
            Err(error) => {
                diagnostics.record(Skip::unit(path, SkipKind::ReadInterrupted, error));
                break;
            }
        };
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.contains("\"decision.completed\"") {
            continue;
        }
        let Ok(record) = serde_json::from_str::<RawTrajectoryLine>(trimmed) else {
            continue;
        };
        if record.r#type.as_deref() != Some("decision.completed") {
            continue;
        }
        let Some(data) = record.data else {
            continue;
        };
        if data.provider.as_deref() == Some("laya") {
            continue;
        }
        let Some(request_id) = data.request_id.filter(|id| !id.is_empty()) else {
            continue;
        };
        let Some(timestamp) = record.time.as_deref().and_then(parse_ts_timestamp) else {
            continue;
        };
        events.push(A1Event {
            date: date_at(timestamp, tz),
            timestamp,
            session_id: Arc::clone(&fallback_session),
            request_id: Some(request_id),
            calls: 1,
            bypassed_turns: 0,
            saved_input_tokens: 0,
            saved_output_tokens: 0,
        });
    }

    events
}
