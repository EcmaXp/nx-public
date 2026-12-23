use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_nx-bash-safe");

const WORKSPACE_LAYER: &str = r#"
version = 1

sandbox_off_ok = ["mytool"]
plan_mode_block = ["mytool sync"]

[[command]]
name = "mytool"
kind = "paths"
paths = ["show", "sync"]
"#;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "nx-bash-safe-validate-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("layer")).expect("create scratch");
        std::fs::write(dir.join("layer/policy.toml"), WORKSPACE_LAYER).expect("write layer");
        std::fs::write(
            dir.join("manifest"),
            format!("{}\n", dir.join("layer").display()),
        )
        .expect("write manifest");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Outcome {
    stdout: String,
    exit_code: Option<i32>,
}

impl Outcome {
    fn cases_line(&self) -> &str {
        self.stdout
            .lines()
            .find(|line| line.starts_with("cases:"))
            .unwrap_or_else(|| panic!("no cases line in:\n{}", self.stdout))
    }
}

fn validate_cases(name: &str, cases: &str) -> Outcome {
    let scratch = Scratch::new(name);
    let fixture = scratch.0.join("cases");
    std::fs::write(&fixture, cases).expect("write cases");
    let output = Command::new(BIN)
        .arg("validate")
        .arg("--cases")
        .arg(&fixture)
        .env("HOME", "/nonexistent")
        .env("NX_BASH_SAFE_LAYERS", scratch.0.join("manifest"))
        .env_remove("NX_BASH_SAFE_POLICY")
        .output()
        .expect("run validate");
    assert!(
        output.stderr.is_empty(),
        "validate wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Outcome {
        stdout: String::from_utf8(output.stdout).expect("utf-8"),
        exit_code: output.status.code(),
    }
}

#[test]
fn a_jsonl_case_row_is_judged_with_its_reason() {
    let outcome = validate_cases(
        "case-row",
        concat!(
            r#"{"allow": true, "c": "mytool show x", "r": "mytool show"}"#,
            "\n",
            r#"{"allow": false, "c": "mytool delete x", "r": null}"#,
            "\n",
        ),
    );
    assert_eq!(outcome.cases_line(), "cases: 2 checked, 0 failed");
    assert_eq!(outcome.exit_code, Some(0), "{}", outcome.stdout);
}

#[test]
fn a_decide_row_carries_its_mode_and_sandbox_flag() {
    let outcome = validate_cases(
        "decide-row",
        concat!(
            r#"{"allow": true, "input": {"command": "mytool show x", "dangerouslyDisableSandbox": true}, "m": "", "r": "mytool show (sandbox-off)"}"#,
            "\n",
            r#"{"allow": true, "input": {"command": "mytool sync"}, "m": "", "r": "mytool sync"}"#,
            "\n",
            r#"{"allow": false, "input": {"command": "mytool sync"}, "m": "plan", "r": null}"#,
            "\n",
            r#"{"allow": false, "input": {"command": "mytool sync", "dangerouslyDisableSandbox": true}, "m": "", "r": null}"#,
            "\n",
        ),
    );
    assert_eq!(outcome.cases_line(), "cases: 4 checked, 0 failed");
    assert_eq!(outcome.exit_code, Some(0), "{}", outcome.stdout);
}

#[test]
fn a_wrong_reason_fails_validate_with_exit_1() {
    let outcome = validate_cases(
        "wrong-reason",
        concat!(
            r#"{"allow": true, "c": "mytool show x", "r": "mytool show"}"#,
            "\n",
            r#"{"allow": true, "c": "mytool show x", "r": "mytool view"}"#,
            "\n",
        ),
    );
    assert_eq!(outcome.cases_line(), "cases: 2 checked, 1 failed");
    assert!(
        outcome.stdout.contains(
            r#"line 2: mytool show x: want allow "mytool view", got allow "mytool show""#
        ),
        "the failure must name the row and both reasons:\n{}",
        outcome.stdout
    );
    assert_eq!(outcome.exit_code, Some(1));
}

#[test]
fn a_wrong_allow_fails_validate_even_without_a_reason_key() {
    let outcome = validate_cases(
        "wrong-allow",
        concat!(
            r#"{"allow": true, "c": "mytool delete x"}"#,
            "\n",
            r#"{"allow": false, "input": {"command": "mytool show x"}, "m": ""}"#,
            "\n",
        ),
    );
    assert_eq!(outcome.cases_line(), "cases: 2 checked, 2 failed");
    assert!(
        outcome
            .stdout
            .contains("line 1: mytool delete x: want allow, got prompt"),
        "{}",
        outcome.stdout
    );
    assert!(
        outcome
            .stdout
            .contains(r#"line 2: mytool show x: want prompt, got allow "mytool show""#),
        "{}",
        outcome.stdout
    );
    assert_eq!(outcome.exit_code, Some(1));
}

#[test]
fn a_tab_separated_case_file_still_works() {
    let passing = validate_cases(
        "tsv-passing",
        "# a comment\nmytool show x\tallow\n\nmytool delete x\tprompt\n",
    );
    assert_eq!(passing.cases_line(), "cases: 2 checked, 0 failed");
    assert_eq!(passing.exit_code, Some(0), "{}", passing.stdout);

    let failing = validate_cases("tsv-failing", "mytool delete x\tallow\n");
    assert_eq!(failing.cases_line(), "cases: 1 checked, 1 failed");
    assert!(
        failing
            .stdout
            .contains("mytool delete x: want allow, got prompt"),
        "{}",
        failing.stdout
    );
    assert_eq!(failing.exit_code, Some(1));
}

#[test]
fn a_row_that_is_not_json_is_reported_as_a_failure() {
    let outcome = validate_cases(
        "not-json",
        concat!(
            r#"{"allow": true, "c": "mytool show x", "r": "mytool show"}"#,
            "\n",
            "{mytool show x\n",
            r#"{"allow": true, "r": "mytool show"}"#,
            "\n",
            r#"{"c": "mytool show x", "r": "mytool show"}"#,
            "\n",
        ),
    );
    assert_eq!(outcome.cases_line(), "cases: 1 checked, 3 failed");
    for line in ["line 2: not a JSON row", "line 3: ", "line 4: "] {
        assert!(
            outcome.stdout.contains(line),
            "no failure starting with {line:?} in:\n{}",
            outcome.stdout
        );
    }
    assert_eq!(outcome.exit_code, Some(1));
}
