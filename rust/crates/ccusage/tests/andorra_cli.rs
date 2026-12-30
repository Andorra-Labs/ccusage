use std::process::Command;

use ccusage_test_support::fs_fixture;

const SAMPLE_TRAJECTORY: &str = concat!(
    r#"{"type":"session.started","time":"2026-12-27T20:59:45.000Z","sessionId":"sess-1","cwd":"/workspace/demo"}"#,
    "\n",
    r#"{"type":"runtime.event","time":"2026-12-27T20:59:46.867Z","sessionId":"sess-1","event":{"type":"decision.completed","data":{"runId":"run-1","nodeId":"engineer","invocationId":"inv-12345678","requestId":"req-a1-1","provider":"andorra"}}}"#,
    "\n",
    r#"{"type":"model.response","time":"2026-12-27T22:11:15.989Z","sessionId":"sess-1","runId":"run-1","nodeId":"engineer","invocationId":"inv-12345678","requestId":"req-m-1","providerId":"anthropic","model":"claude-sonnet-4-5","usage":{"inputTokens":12943,"outputTokens":374,"cacheRead":3456}}"#,
    "\n",
    r#"{"type":"runtime.event","time":"2026-12-27T22:11:16.008Z","sessionId":"sess-1","event":{"type":"decision.prompt_reduced","data":{"runId":"run-1","nodeId":"engineer","invocationId":"inv-12345678","estimatedInputTokens":3568,"providerId":"anthropic","model":"claude-sonnet-4-5"}}}"#,
    "\n",
    r#"{"type":"runtime.event","time":"2026-12-27T22:13:30.519Z","sessionId":"sess-1","event":{"type":"decision.turn_bypassed","data":{"runId":"run-1","nodeId":"engineer","invocationId":"inv-12345678","kind":"investigate","estimatedInputTokens":14192,"estimatedOutputTokens":239,"providerId":"anthropic","model":"claude-sonnet-4-5"}}}"#,
    "\n",
    r#"{"type":"model.response","time":"2026-12-27T22:14:00.000Z","sessionId":"sess-1","runId":"run-1","nodeId":"engineer","invocationId":"inv-12345678","requestId":"req-m-2","providerId":"andorra","model":"unpriced-local-model","usage":{"inputTokens":5000,"outputTokens":200,"cacheRead":1000}}"#,
    "\n",
);

const SAMPLE_RUN: &str = concat!(
    r#"{"type":"decision.completed","time":"2026-12-27T20:59:46.867Z","data":{"runId":"run-1","nodeId":"engineer","requestId":"req-a1-1","provider":"andorra"}}"#,
    "\n",
    r#"{"type":"decision.completed","time":"2026-12-28T03:00:00.000Z","data":{"runId":"run-helper","nodeId":"helper","requestId":"req-a1-2","provider":"andorra"}}"#,
    "\n",
);

fn run_ccusage(home: &std::path::Path, andorra_home: &std::path::Path, args: &[&str]) -> (String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_ccusage"))
        .args(args)
        .env_remove("HOMEDRIVE")
        .env_remove("HOMEPATH")
        .env_remove("HERMES_HOME")
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("APPDATA", home)
        .env("LOCALAPPDATA", home)
        .env("XDG_CONFIG_HOME", home)
        .env("XDG_DATA_HOME", home)
        .env("ANDORRACODE_HOME", andorra_home)
        .env("CCUSAGE_TELEMETRY_DISABLED", "1")
        .env("NO_COLOR", "1")
        .env("COLUMNS", "140")
        .output()
        .expect("run ccusage binary");
    assert!(
        output.status.success(),
        "ccusage {:?} failed:\nstdout:\n{}\nstderr:\n{}",
        args,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (
        String::from_utf8(output.stdout).expect("utf8 stdout"),
        String::from_utf8(output.stderr).expect("utf8 stderr"),
    )
}

#[test]
fn cli_andorra_daily_table_and_warnings_snapshot() {
    let empty_home = fs_fixture!({});
    let andorra = fs_fixture!({
        "trajectories/sess-1.jsonl": SAMPLE_TRAJECTORY,
        "runs/run-1.jsonl": SAMPLE_RUN,
    });
    let (stdout, stderr) = run_ccusage(
        empty_home.root(),
        andorra.root(),
        &["andorra", "daily", "--offline", "--timezone", "UTC", "--no-color"],
    );
    insta::assert_snapshot!("andorra_cli_daily_table", stdout);
    assert!(
        stderr.contains("unpriced-local-model"),
        "expected missing pricing warning for unpriced-local-model in stderr, got:\n{stderr}"
    );
}

#[test]
fn cli_andorra_daily_weekly_monthly_session_json_and_unified_daily() {
    let empty_home = fs_fixture!({});
    let andorra = fs_fixture!({
        "trajectories/sess-1.jsonl": SAMPLE_TRAJECTORY,
        "runs/run-1.jsonl": SAMPLE_RUN,
    });

    for (subcommand, snap) in [
        ("daily", "andorra_cli_daily_json"),
        ("weekly", "andorra_cli_weekly_json"),
        ("monthly", "andorra_cli_monthly_json"),
        ("session", "andorra_cli_session_json"),
    ] {
        let (stdout, _) = run_ccusage(
            empty_home.root(),
            andorra.root(),
            &["andorra", subcommand, "--json", "--offline", "--timezone", "UTC"],
        );
        let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
        insta::assert_json_snapshot!(snap, parsed);
    }

    // Unified `ccusage daily --json` must detect and report `andorra`
    let (stdout, _) = run_ccusage(
        empty_home.root(),
        andorra.root(),
        &[
            "daily",
            "--json",
            "--offline",
            "--timezone",
            "UTC",
            "--since",
            "20261227",
            "--until",
            "20261227",
        ],
    );
    let unified: serde_json::Value = serde_json::from_str(&stdout).expect("valid unified JSON");
    assert_eq!(unified["daily"][0]["metadata"]["agents"], serde_json::json!(["andorra"]));
    assert_eq!(unified["daily"][0]["inputTokens"], 13_487);
    assert_eq!(unified["daily"][0]["cacheReadTokens"], 4_456);
    assert_eq!(unified["daily"][0]["outputTokens"], 574);
}
