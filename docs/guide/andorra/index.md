# Andorra Code Data Source

ccusage reads local token usage and Andorra One (`A-1`) decision/savings telemetry from [Andorra Code](https://andorracode.com). It supports the standard daily, weekly, monthly, and session reports.

## Usage

```bash
# Daily, weekly, and monthly usage (includes A-1 Calls and A-1 Saved columns)
ccusage andorra daily
ccusage andorra weekly
ccusage andorra monthly

# Usage grouped by Andorra Code session
ccusage andorra session

# JSON output (includes andorraOne metrics per row and in totals)
ccusage andorra daily --json
```

Use `ccusage daily`, `ccusage weekly`, `ccusage monthly`, or `ccusage session` to include detected Andorra Code data in a unified report.

## Data Locations

By default, ccusage reads JSONL files from:

```text
~/.andorracode/trajectories/*.jsonl
~/.andorracode/runs/*.jsonl
```

- `trajectories/*.jsonl` holds `model.response` token usage records and `runtime.event` Andorra One (`A-1`) decision and token-savings events.
- `runs/*.jsonl` holds standalone helper `decision.completed` records, deduplicated against `trajectories/` by `requestId`.

## Custom Data Roots

Set `ANDORRACODE_HOME` to one or more comma-separated roots. Setting it replaces the default `~/.andorracode` location. Roots that do not exist are skipped.

```bash
ANDORRACODE_HOME="$HOME/.andorracode,/archive/andorracode" ccusage andorra daily
```

## Supported Reports

| Command                   | Description                         | Related Report                          |
| ------------------------- | ----------------------------------- | --------------------------------------- |
| `ccusage andorra daily`   | Group usage by day                  | [Daily Usage](/guide/daily-reports)     |
| `ccusage andorra weekly`  | Group usage by week                 | [Weekly Usage](/guide/weekly-reports)   |
| `ccusage andorra monthly` | Group usage by month                | [Monthly Usage](/guide/monthly-reports) |
| `ccusage andorra session` | Group usage by Andorra Code session | [Session Usage](/guide/session-reports) |

## Token, Cost, and Andorra One (A-1) Data

Andorra Code logs total input tokens (`usage.inputTokens`, inclusive of `usage.cacheRead`), output tokens (`usage.outputTokens`), and optional cache creation and reasoning tokens on `model.response` records. ccusage reports uncached input as `inputTokens - cacheRead` so total tokens match `inputTokens + outputTokens` without double-counting cache reads.

Andorra Code does not store dollar costs in trajectories, so ccusage calculates costs from token counts and model pricing on the logged provider's billing route (`auto` and `calculate` match; `display` shows `$0.00`). Unpriced or estimated models emit the standard pricing warnings.

Focused `ccusage andorra` reports also track **Andorra One (A-1)** metrics:

- **A-1 Calls**: `decision.completed` events (excluding local `laya` calls and deduplicated by `requestId` across `trajectories/` and `runs/`).
- **A-1 Saved**: estimated tokens saved from `decision.prompt_reduced`, `decision.turn_bypassed`, and downstream carried output savings on subsequent requests until context compaction.
- Periods or sessions with standalone helper A-1 activity and no `model.response` rows are preserved in focused reports.

In `--json` output, each period/session row and `totals` includes an `andorraOne` object (`calls`, `bypassedTurns`, `savedInputTokens`, `savedOutputTokens`, `savedTokens`).

## Environment Variables

| Variable           | Description                                                                             |
| ------------------ | --------------------------------------------------------------------------------------- |
| `ANDORRACODE_HOME` | Comma-separated roots containing `trajectories/` and `runs/`; replaces `~/.andorracode` |

## Troubleshooting

::: details No Andorra Code usage data found
Check that `~/.andorracode/trajectories/` (or `~/.andorracode/runs/`) contains `.jsonl` files. If your data lives elsewhere, set `ANDORRACODE_HOME` to the directory containing `trajectories/` and `runs/`.
:::
