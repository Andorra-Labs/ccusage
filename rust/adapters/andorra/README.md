# Andorra Code Adapter (`ccusage-adapter-andorra`)

Reads local token usage and Andorra One (`A-1`) decision/savings telemetry from Andorra Code (`~/.andorracode` or `ANDORRACODE_HOME`).

## Data sources

- `${ANDORRACODE_HOME:-~/.andorracode}/trajectories/*.jsonl` — `model.response` usage records and `runtime.event` Andorra One decision/savings events (`decision.completed`, `decision.prompt_reduced`, `decision.turn_bypassed`, `agent.context.compacted`).
- `${ANDORRACODE_HOME:-~/.andorracode}/runs/*.jsonl` — standalone helper `decision.completed` records (deduplicated by `requestId`).

## Commands

```sh
ccusage andorra daily
ccusage andorra weekly
ccusage andorra monthly
ccusage andorra session
ccusage andorra daily --json
```

Focused `ccusage andorra` reports include `A-1 Calls` and `A-1 Saved` columns (and an `andorraOne` object on each row and `totals` in `--json` output) showing Andorra One call counts, bypassed turns, and estimated input/output token savings.
