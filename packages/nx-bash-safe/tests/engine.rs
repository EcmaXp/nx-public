use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

mod common;

const WORKSPACE_ONLY_KINDS: &str = r#"
version = 1

sandbox_off_ok = ["wstool", "apitool auth status"]
plan_mode_block = ["wstool sync"]

[[command]]
name = "wstool"
kind = "paths"
alias_prefix = "wstool-"
help_tail = true
help_tail_skip = ["env", "auth aws exec"]
paths = ["agents status", "task show", "sync"]

[[command]]
name = "apitool"
kind = "verbs"
verb_position = "any"
verbs = ["get", "list", "query", "search"]
min_words = 2
max_words = 3
bool_flags = ["--agent"]
value_flags = ["--org"]
help_flags = true
allow_paths = ["auth status"]
matchers = ["api_get"]

[[command]]
name = "trailtool"
kind = "verbs"
verb_position = "trailing"
verbs = ["get", "list"]
min_words = 3
value_flags = ["--params"]
allow_paths = ["schema"]

[[command]]
name = "uv"
kind = "native"
matcher = "uv_run_script"
paths = ["q.py"]
"#;

static SCRATCH_DIRS_MADE: AtomicUsize = AtomicUsize::new(0);

struct Call {
    command: &'static str,
    sandbox_off: bool,
    mode: &'static str,
    reason: Option<&'static str>,
}

fn sandboxed(command: &'static str, reason: Option<&'static str>) -> Call {
    Call {
        command,
        sandbox_off: false,
        mode: "",
        reason,
    }
}

fn sandbox_off(command: &'static str, reason: Option<&'static str>) -> Call {
    Call {
        sandbox_off: true,
        ..sandboxed(command, reason)
    }
}

fn plan_mode(command: &'static str, reason: Option<&'static str>) -> Call {
    Call {
        mode: "plan",
        ..sandboxed(command, reason)
    }
}

fn scratch_dir() -> PathBuf {
    let index = SCRATCH_DIRS_MADE.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "nx-bash-safe-engine-{}-{index}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch");
    dir
}

fn replay(calls: &[Call]) -> Vec<Value> {
    let scratch = scratch_dir();
    let policy = scratch.join("workspace.toml");
    std::fs::write(&policy, WORKSPACE_ONLY_KINDS).expect("write policy");
    let rows = scratch.join("rows.jsonl");
    let input: String = calls
        .iter()
        .map(|call| {
            format!(
                "{}\n",
                json!({"c": call.command, "s": call.sandbox_off, "m": call.mode})
            )
        })
        .collect();
    std::fs::write(&rows, input).expect("write rows");
    let output = common::command()
        .arg("replay")
        .arg(&rows)
        .arg("--policy")
        .arg(&policy)
        .env("TMPDIR", "/tmp/claude")
        .env("SCRATCHPAD", "/tmp/claude/scratchpad")
        .env("HOME", "/nonexistent")
        .env_remove("NX_BASH_SAFE_LAYERS")
        .env_remove("NX_BASH_SAFE_POLICY")
        .output()
        .expect("run replay");
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(
        output.stderr.is_empty(),
        "replay wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "replay exited with {}",
        output.status
    );
    let got: Vec<Value> = String::from_utf8(output.stdout)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("ndjson row"))
        .collect();
    assert_eq!(got.len(), calls.len(), "one output row per input row");
    got
}

fn assert_decisions(calls: &[Call]) {
    let got = replay(calls);
    let mut failures = Vec::new();
    for (call, row) in calls.iter().zip(&got) {
        let allowed = call.reason.is_some();
        if row["a"] != allowed || row["r"] != json!(call.reason) {
            failures.push(format!(
                "{:?} (sandbox_off {}, mode {:?}): want {} / {}, got {} / {}",
                call.command,
                call.sandbox_off,
                call.mode,
                allowed,
                json!(call.reason),
                row["a"],
                row["r"],
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} calls failed:\n  {}",
        failures.len(),
        calls.len(),
        failures.join("\n  ")
    );
}

#[test]
fn a_sandbox_off_call_keeps_its_allow_only_for_an_entitled_reason() {
    assert_decisions(&[
        sandbox_off(
            "wstool agents status",
            Some("wstool agents status (sandbox-off)"),
        ),
        sandbox_off(
            "apitool auth status",
            Some("apitool auth status (sandbox-off)"),
        ),
        sandbox_off(
            "wstool agents status | head -5",
            Some("wstool agents status, head (sandbox-off)"),
        ),
        sandbox_off("apitool dashboards get x", None),
        sandbox_off("git status", None),
        sandbox_off("uv run 00/q.py x", None),
    ]);
}

#[test]
fn a_plan_mode_block_segment_refuses_plan_mode_and_sandbox_off() {
    assert_decisions(&[
        sandboxed("wstool sync", Some("wstool sync")),
        plan_mode("wstool sync", None),
        sandbox_off("wstool sync", None),
    ]);
}

#[test]
fn a_verb_rule_decides_at_the_verb_in_any_position() {
    assert_decisions(&[
        sandboxed(
            "apitool --org acme dashboards get abc",
            Some("apitool dashboards get"),
        ),
        sandboxed("apitool logs --help", Some("apitool help")),
        sandboxed("apitool auth status", Some("apitool auth status")),
        sandboxed("apitool api v2/monitors", Some("apitool api GET")),
        sandboxed("apitool api -X POST v2/x", None),
        sandboxed("apitool get", None),
        sandboxed("apitool a b c get", None),
        sandboxed("apitool logs --query x search", None),
        sandboxed("apitool logs search --query x", Some("apitool logs search")),
    ]);
}

#[test]
fn a_trailing_verb_rule_reads_the_last_word() {
    assert_decisions(&[
        sandboxed(
            "trailtool sheets spreadsheets get --params '{}'",
            Some("trailtool sheets get"),
        ),
        sandboxed(
            "trailtool schema drive.files.list",
            Some("trailtool schema"),
        ),
        sandboxed("trailtool sheets get", None),
    ]);
}

#[test]
fn an_alias_and_a_help_tail_reach_the_paths_rule() {
    assert_decisions(&[
        sandboxed("./bin/wstool-task show X-1", Some("wstool task show")),
        sandboxed("wstool task cache --help", Some("wstool task help")),
        sandboxed("wstool task cache --clear", None),
    ]);
}

#[test]
fn a_help_flag_after_the_option_terminator_is_not_a_help_request() {
    assert_decisions(&[
        sandboxed("wstool task cache -- --help", None),
        sandboxed("wstool run -- sh -c 'echo hi' --help", None),
    ]);
}

#[test]
fn a_path_that_runs_its_arguments_never_takes_the_help_tail() {
    assert_decisions(&[
        sandboxed("wstool env sh probe.sh --help", None),
        sandboxed("wstool-auth aws exec profile sh probe.sh --help", None),
        sandboxed("wstool auth aws --help", Some("wstool auth help")),
    ]);
}

#[test]
fn uv_run_allows_only_a_listed_script_without_install_flags() {
    assert_decisions(&[
        sandboxed("uv run projects/x/q.py revenue", Some("uv run q.py")),
        sandboxed("uv run --quiet 00/q.py x", Some("uv run q.py")),
        sandboxed("uv run --with duckdb q.py x", None),
        sandboxed("uv run analyze.py", None),
    ]);
}
