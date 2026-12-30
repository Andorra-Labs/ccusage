use std::collections::BTreeMap;

use ccusage_adapter_common::source::{
    EntrySource, LoadContext, ReportPricing, SourceOptions, SummaryKind,
};
use ccusage_core::{
    Color, ColumnKind, Diagnostics, ReportWindow, Result, SimpleTable, Totals,
    USAGE_COMPACT_WIDTH_THRESHOLD, UsageSummary,
    cli::{AgentCommandArgs, AgentReportKind, SharedArgs, WeekDay},
    color, first_column, format_breakdown_model_label, format_currency, format_models_multiline,
    format_number, json_output, print_box_title, progress::UsageLoadAgent,
    should_use_compact_layout, sort_report_rows, summary_period, terminal_style, terminal_width,
    week_start,
};
use serde::Serialize;

use crate::{SOURCE, loader, parser::A1Event};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AndorraOneMetrics {
    pub(crate) calls: u64,
    pub(crate) bypassed_turns: u64,
    pub(crate) saved_input_tokens: u64,
    pub(crate) saved_output_tokens: u64,
    pub(crate) saved_tokens: u64,
}

impl AndorraOneMetrics {
    fn add_event(&mut self, event: &A1Event) {
        self.calls = self.calls.saturating_add(event.calls);
        self.bypassed_turns = self.bypassed_turns.saturating_add(event.bypassed_turns);
        self.saved_input_tokens = self
            .saved_input_tokens
            .saturating_add(event.saved_input_tokens);
        self.saved_output_tokens = self
            .saved_output_tokens
            .saturating_add(event.saved_output_tokens);
        self.saved_tokens = self
            .saved_input_tokens
            .saturating_add(self.saved_output_tokens);
    }

    fn add_metrics(&mut self, other: Self) {
        self.calls = self.calls.saturating_add(other.calls);
        self.bypassed_turns = self.bypassed_turns.saturating_add(other.bypassed_turns);
        self.saved_input_tokens = self
            .saved_input_tokens
            .saturating_add(other.saved_input_tokens);
        self.saved_output_tokens = self
            .saved_output_tokens
            .saturating_add(other.saved_output_tokens);
        self.saved_tokens = self
            .saved_input_tokens
            .saturating_add(self.saved_output_tokens);
    }

    fn is_empty(self) -> bool {
        self.calls == 0 && self.bypassed_turns == 0 && self.saved_tokens == 0
    }
}

fn period_key_for_event(event: &A1Event, kind: AgentReportKind, start_of_week: WeekDay) -> String {
    match kind {
        AgentReportKind::Daily => event.date.to_string(),
        AgentReportKind::Monthly => event.date.to_string().get(..7).unwrap_or("").to_owned(),
        AgentReportKind::Weekly => {
            let date = event.date.to_string();
            week_start(&date, start_of_week).unwrap_or(date)
        }
        AgentReportKind::Session => event.session_id.to_string(),
    }
}

fn aggregate_a1(
    events: &[A1Event],
    window: &ReportWindow,
    kind: AgentReportKind,
    start_of_week: WeekDay,
) -> (BTreeMap<String, AndorraOneMetrics>, AndorraOneMetrics) {
    let mut by_period: BTreeMap<String, AndorraOneMetrics> = BTreeMap::new();
    let mut total = AndorraOneMetrics::default();
    for event in events {
        if !window.is_unbounded() && !window.contains_entry_date(event.date) {
            continue;
        }
        let key = period_key_for_event(event, kind, start_of_week);
        by_period.entry(key).or_default().add_event(event);
        total.add_event(event);
    }
    (by_period, total)
}

fn report_label(kind: AgentReportKind) -> &'static str {
    match kind {
        AgentReportKind::Daily => "Daily",
        AgentReportKind::Monthly => "Monthly",
        AgentReportKind::Weekly => "Weekly",
        AgentReportKind::Session => "Sessions",
    }
}

fn report_rows_key(kind: AgentReportKind) -> &'static str {
    match kind {
        AgentReportKind::Daily => "daily",
        AgentReportKind::Monthly => "monthly",
        AgentReportKind::Weekly => "weekly",
        AgentReportKind::Session => "sessions",
    }
}

pub(crate) fn run_focused(args: AgentCommandArgs) -> Result<()> {
    let descriptor = SOURCE.descriptor();
    let shared = &args.shared;
    let pricing = ReportPricing::for_load(shared, None);
    let window = ReportWindow::from_shared(shared);
    let diagnostics = Diagnostics::new(descriptor.id);
    let cx = LoadContext {
        shared,
        kind: args.kind,
        window: &window,
        pricing,
        options: SourceOptions::default(),
        diagnostics: &diagnostics,
    };
    let mut loaded = ccusage_core::progress::track_usage_load(
        UsageLoadAgent(descriptor.label),
        shared.json,
        || loader::load_all(&cx),
    )?;
    diagnostics.emit(shared.debug);

    if !window.is_unbounded() {
        loaded
            .entries
            .retain(|entry| window.contains_entry_date(entry.date));
    }

    let mut rows = SOURCE.summarize(
        &loaded.entries,
        SummaryKind::for_report(args.kind, args.start_of_week),
    )?;
    sort_report_rows(
        &mut rows,
        args.kind,
        shared.order,
        |row| SOURCE.sort_key(row),
        |row| row.total_cost,
    );

    let (a1_by_period, a1_totals) =
        aggregate_a1(&loaded.a1_events, &window, args.kind, args.start_of_week);

    if let Some(json) = json_output(shared) {
        let mut value =
            serde_json::to_value(json.prepare(SOURCE.report(rows.clone(), args.kind)))?;
        if let Some(items) = value
            .get_mut(report_rows_key(args.kind))
            .and_then(|v| v.as_array_mut())
        {
            for (item, row) in items.iter_mut().zip(&rows) {
                let key = summary_period(row);
                let metrics = a1_by_period.get(key).copied().unwrap_or_default();
                if let Some(obj) = item.as_object_mut() {
                    obj.insert("andorraOne".to_owned(), serde_json::to_value(metrics)?);
                }
            }
        }
        if let Some(totals) = value.get_mut("totals").and_then(|v| v.as_object_mut()) {
            totals.insert("andorraOne".to_owned(), serde_json::to_value(a1_totals)?);
        }
        return json_output(shared)
            .expect("JSON output requested")
            .print(value);
    }

    print_table(&rows, &a1_by_period, a1_totals, args.kind, shared)
}

fn print_table(
    rows: &[UsageSummary],
    a1_by_period: &BTreeMap<String, AndorraOneMetrics>,
    a1_totals: AndorraOneMetrics,
    kind: AgentReportKind,
    shared: &SharedArgs,
) -> Result<()> {
    if rows.is_empty() {
        ccusage_core::errln!("No Andorra Code usage data found.");
        return Ok(());
    }

    let terminal_width = terminal_width();
    let is_tty = ccusage_core::stdout_is_terminal();
    let compact = should_use_compact_layout(
        shared,
        is_tty,
        terminal_width,
        USAGE_COMPACT_WIDTH_THRESHOLD,
    );
    let show_cache_creation = rows.iter().any(|row| row.cache_creation_tokens > 0);

    print_box_title(
        &format!("Andorra Code Token Usage Report - {}", report_label(kind)),
        shared,
    )?;

    let primary = first_column(kind);
    let mut headers = if compact {
        vec![
            primary,
            "Models",
            "Input",
            "Output",
            "A-1 Calls",
            "A-1 Saved",
            "Cost (USD)",
        ]
    } else if show_cache_creation {
        vec![
            primary,
            "Models",
            "Input",
            "Output",
            "Cache Create",
            "Cache Read",
            "Total Tokens",
            "A-1 Calls",
            "A-1 Saved",
            "Cost (USD)",
        ]
    } else {
        vec![
            primary,
            "Models",
            "Input",
            "Output",
            "Cache Read",
            "Total Tokens",
            "A-1 Calls",
            "A-1 Saved",
            "Cost (USD)",
        ]
    };

    let mut columns = vec![ColumnKind::Primary, ColumnKind::Models];
    columns.resize(headers.len(), ColumnKind::Numeric);
    if shared.no_cost {
        headers.pop();
        columns.pop();
    }

    let mut table = SimpleTable::new(headers, columns, terminal_style(shared))
        .with_terminal_width(terminal_width)
        .with_date_compaction(true);

    let mut displayed_a1 = AndorraOneMetrics::default();

    for row in rows {
        let label = summary_period(row);
        let a1 = a1_by_period.get(label).copied().unwrap_or_default();
        displayed_a1.add_metrics(a1);
        let models = format_models_multiline(&row.models_used);

        let mut values = if compact {
            vec![
                label.to_owned(),
                models,
                format_number(row.input_tokens),
                format_number(row.output_tokens),
                format_number(a1.calls),
                format_number(a1.saved_tokens),
                format_currency(row.total_cost),
            ]
        } else if show_cache_creation {
            vec![
                label.to_owned(),
                models,
                format_number(row.input_tokens),
                format_number(row.output_tokens),
                format_number(row.cache_creation_tokens),
                format_number(row.cache_read_tokens),
                format_number(row.total_tokens()),
                format_number(a1.calls),
                format_number(a1.saved_tokens),
                format_currency(row.total_cost),
            ]
        } else {
            vec![
                label.to_owned(),
                models,
                format_number(row.input_tokens),
                format_number(row.output_tokens),
                format_number(row.cache_read_tokens),
                format_number(row.total_tokens()),
                format_number(a1.calls),
                format_number(a1.saved_tokens),
                format_currency(row.total_cost),
            ]
        };
        if shared.no_cost {
            values.pop();
        }
        table.push(values);

        if shared.breakdown {
            for breakdown in &row.model_breakdowns {
                let mut b_values = if compact {
                    vec![
                        String::new(),
                        color(
                            shared,
                            format_breakdown_model_label(&breakdown.model_name),
                            Color::Grey,
                        ),
                        color(shared, format_number(breakdown.input_tokens), Color::Grey),
                        color(shared, format_number(breakdown.output_tokens), Color::Grey),
                        String::new(),
                        String::new(),
                        color(shared, format_currency(breakdown.cost), Color::Grey),
                    ]
                } else if show_cache_creation {
                    vec![
                        String::new(),
                        color(
                            shared,
                            format_breakdown_model_label(&breakdown.model_name),
                            Color::Grey,
                        ),
                        color(shared, format_number(breakdown.input_tokens), Color::Grey),
                        color(shared, format_number(breakdown.output_tokens), Color::Grey),
                        color(
                            shared,
                            format_number(breakdown.cache_creation_tokens),
                            Color::Grey,
                        ),
                        color(
                            shared,
                            format_number(breakdown.cache_read_tokens),
                            Color::Grey,
                        ),
                        color(
                            shared,
                            format_number(breakdown.total_tokens()),
                            Color::Grey,
                        ),
                        String::new(),
                        String::new(),
                        color(shared, format_currency(breakdown.cost), Color::Grey),
                    ]
                } else {
                    vec![
                        String::new(),
                        color(
                            shared,
                            format_breakdown_model_label(&breakdown.model_name),
                            Color::Grey,
                        ),
                        color(shared, format_number(breakdown.input_tokens), Color::Grey),
                        color(shared, format_number(breakdown.output_tokens), Color::Grey),
                        color(
                            shared,
                            format_number(breakdown.cache_read_tokens),
                            Color::Grey,
                        ),
                        color(
                            shared,
                            format_number(breakdown.total_tokens()),
                            Color::Grey,
                        ),
                        String::new(),
                        String::new(),
                        color(shared, format_currency(breakdown.cost), Color::Grey),
                    ]
                };
                if shared.no_cost {
                    b_values.pop();
                }
                table.push(b_values);
            }
        }
    }

    let totals = Totals::from_summaries(rows);
    let total_a1 = if a1_totals.calls >= displayed_a1.calls {
        a1_totals
    } else {
        displayed_a1
    };
    let total = |value: String| color(shared, value, Color::Yellow);

    table.separator();
    let mut total_row = if compact {
        vec![
            total("Total".to_owned()),
            String::new(),
            total(format_number(totals.input_tokens)),
            total(format_number(totals.output_tokens)),
            total(format_number(total_a1.calls)),
            total(format_number(total_a1.saved_tokens)),
            total(format_currency(totals.total_cost)),
        ]
    } else if show_cache_creation {
        vec![
            total("Total".to_owned()),
            String::new(),
            total(format_number(totals.input_tokens)),
            total(format_number(totals.output_tokens)),
            total(format_number(totals.cache_creation_tokens)),
            total(format_number(totals.cache_read_tokens)),
            total(format_number(totals.total_tokens)),
            total(format_number(total_a1.calls)),
            total(format_number(total_a1.saved_tokens)),
            total(format_currency(totals.total_cost)),
        ]
    } else {
        vec![
            total("Total".to_owned()),
            String::new(),
            total(format_number(totals.input_tokens)),
            total(format_number(totals.output_tokens)),
            total(format_number(totals.cache_read_tokens)),
            total(format_number(totals.total_tokens)),
            total(format_number(total_a1.calls)),
            total(format_number(total_a1.saved_tokens)),
            total(format_currency(totals.total_cost)),
        ]
    };
    if shared.no_cost {
        total_row.pop();
    }
    table.push(total_row);
    table.print()?;

    if !total_a1.is_empty() {
        ccusage_core::outln!(
            "Andorra One (A-1): {} calls · {} bypassed turns · {} est. tokens saved ({} input / {} output)",
            format_number(total_a1.calls),
            format_number(total_a1.bypassed_turns),
            format_number(total_a1.saved_tokens),
            format_number(total_a1.saved_input_tokens),
            format_number(total_a1.saved_output_tokens),
        )?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::ANDORRACODE_HOME_ENV;
    use ccusage_core::{PricingMap, cli::ReportTimezone};
    use ccusage_test_support::{Environment, fs_fixture};

    const SAMPLE_TRAJECTORY: &str = concat!(
        r#"{"type":"session.started","time":"2026-12-27T20:59:45.000Z","sessionId":"sess-1","cwd":"/workspace/demo"}"#,
        "\n",
        r#"{"type":"runtime.event","time":"2026-12-27T20:59:46.867Z","sessionId":"sess-1","event":{"type":"decision.completed","data":{"runId":"run-1","nodeId":"engineer","invocationId":"inv-12345678","requestId":"req-a1-1","provider":"andorra"}}}"#,
        "\n",
        r#"{"type":"runtime.event","time":"2026-12-27T20:59:47.000Z","sessionId":"sess-1","event":{"type":"decision.completed","data":{"runId":"run-1","nodeId":"engineer","invocationId":"inv-12345678","requestId":"req-laya-1","provider":"laya"}}}"#,
        "\n",
        r#"{"type":"model.response","time":"2026-12-27T22:11:15.989Z","sessionId":"sess-1","runId":"run-1","nodeId":"engineer","invocationId":"inv-12345678","requestId":"req-m-1","providerId":"anthropic","model":"claude-sonnet-4-5","usage":{"inputTokens":12943,"outputTokens":374,"cacheRead":3456,"reasoningTokens":100}}"#,
        "\n",
        r#"{"type":"runtime.event","time":"2026-12-27T22:11:16.008Z","sessionId":"sess-1","event":{"type":"decision.prompt_reduced","data":{"runId":"run-1","nodeId":"engineer","invocationId":"inv-12345678","estimatedInputTokens":3568,"providerId":"anthropic","model":"claude-sonnet-4-5"}}}"#,
        "\n",
        r#"{"type":"runtime.event","time":"2026-12-27T22:13:30.519Z","sessionId":"sess-1","event":{"type":"decision.turn_bypassed","data":{"runId":"run-1","nodeId":"engineer","invocationId":"inv-12345678","kind":"investigate","estimatedInputTokens":14192,"estimatedOutputTokens":239,"providerId":"anthropic","model":"claude-sonnet-4-5"}}}"#,
        "\n",
        r#"{"type":"model.response","time":"2026-12-27T22:14:00.000Z","sessionId":"sess-1","runId":"run-1","nodeId":"engineer","invocationId":"inv-12345678","requestId":"req-m-2","providerId":"anthropic","model":"claude-sonnet-4-5","usage":{"inputTokens":15000,"outputTokens":200,"cacheRead":10000}}"#,
        "\n",
    );

    const SAMPLE_RUN: &str = concat!(
        r#"{"type":"decision.completed","time":"2026-12-27T20:59:46.867Z","data":{"runId":"run-1","nodeId":"engineer","requestId":"req-a1-1","provider":"andorra"}}"#,
        "\n",
        r#"{"type":"decision.completed","time":"2026-12-27T23:00:00.000Z","data":{"runId":"run-helper","nodeId":"helper","requestId":"req-a1-2","provider":"andorra"}}"#,
        "\n",
    );

    #[test]
    fn loads_tokens_and_andorra_one_metrics_with_dedup_and_carry() {
        ccusage_test_support::install_pricing_snapshots();
        let fixture = fs_fixture!({
            "trajectories/sess-1.jsonl": SAMPLE_TRAJECTORY,
            "runs/run-1.jsonl": SAMPLE_RUN,
        });
        Environment::with_var(ANDORRACODE_HOME_ENV, fixture.root()).run(|| {
            let shared = SharedArgs {
                timezone: Some(ReportTimezone::UTC),
                ..SharedArgs::default()
            };
            let window = ReportWindow::from_shared(&shared);
            let pricing = PricingMap::load_embedded();
            let diagnostics = Diagnostics::new("andorra");
            let cx = LoadContext {
                shared: &shared,
                kind: AgentReportKind::Daily,
                window: &window,
                pricing: ReportPricing::Supplied(&pricing),
                options: SourceOptions::default(),
                diagnostics: &diagnostics,
            };

            let loaded = loader::load_all(&cx).unwrap();
            assert_eq!(loaded.entries.len(), 2);

            // First response: 12943 total input - 3456 cacheRead = 9487 uncached input
            assert_eq!(loaded.entries[0].usage.input_tokens, 9487);
            assert_eq!(loaded.entries[0].usage.cache_read_input_tokens, 3456);
            assert_eq!(loaded.entries[0].usage.output_tokens, 374);
            // Second response: 15000 total input - 10000 cacheRead = 5000 uncached input
            assert_eq!(loaded.entries[1].usage.input_tokens, 5000);
            assert_eq!(loaded.entries[1].usage.cache_read_input_tokens, 10000);
            assert_eq!(loaded.entries[1].usage.output_tokens, 200);

            let (by_day, totals) = aggregate_a1(
                &loaded.a1_events,
                &window,
                AgentReportKind::Daily,
                WeekDay::Monday,
            );
            let day = by_day["2026-12-27"];
            // 2 unique A-1 calls: req-a1-1 (deduped across trajectories & runs) + req-a1-2 (from runs); laya excluded
            assert_eq!(day.calls, 2);
            assert_eq!(day.bypassed_turns, 1);
            // saved_input: 3568 (prompt_reduced) + 14192 (turn_bypassed) + 239 (downstream carry on 2nd model.response) = 17999
            assert_eq!(day.saved_input_tokens, 17_999);
            assert_eq!(day.saved_output_tokens, 239);
            assert_eq!(day.saved_tokens, 18_238);
            assert_eq!(totals, day);
        });
    }
}
