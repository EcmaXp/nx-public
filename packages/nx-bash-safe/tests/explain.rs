use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_nx-bash-safe");

const OVERLAY: &str = r#"
version = 1

[[command]]
name = "mytool"
kind = "paths"
paths = ["show"]
"#;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "nx-bash-safe-explain-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch");
        Self(dir)
    }

    fn overlay(&self) -> PathBuf {
        let path = self.0.join("overlay.toml");
        std::fs::write(&path, OVERLAY).expect("write overlay");
        path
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
    fn segment_lines(&self) -> Vec<&str> {
        self.stdout
            .lines()
            .skip_while(|line| *line != "segments:")
            .skip(1)
            .take_while(|line| line.starts_with("  "))
            .collect()
    }
}

fn explain(args: &[&str]) -> Outcome {
    let output = Command::new(BIN)
        .arg("explain")
        .args(args)
        .env("HOME", "/nonexistent")
        .env_remove("NX_BASH_SAFE_LAYERS")
        .env_remove("NX_BASH_SAFE_POLICY")
        .output()
        .expect("run explain");
    Outcome {
        stdout: String::from_utf8(output.stdout).expect("utf-8"),
        exit_code: output.status.code(),
    }
}

#[test]
fn explain_says_why_a_read_is_allowed() {
    let outcome = explain(&["git status"]);
    assert_eq!(outcome.exit_code, Some(0), "{}", outcome.stdout);
    assert!(
        outcome.stdout.trim_end().ends_with("allow: git status"),
        "{}",
        outcome.stdout
    );
}

#[test]
fn explain_says_where_the_proof_ran_out() {
    let outcome = explain(&["git push origin main"]);
    assert_eq!(outcome.exit_code, Some(1), "{}", outcome.stdout);
    assert!(
        outcome
            .stdout
            .lines()
            .any(|line| line.starts_with("prompt:")),
        "{}",
        outcome.stdout
    );
}

#[test]
fn explain_keeps_the_policy_option_out_of_the_command() {
    let scratch = Scratch::new("policy-option");
    let overlay = scratch.overlay();
    let overlay = overlay.to_str().expect("utf-8 path");

    let outcome = explain(&["--policy", overlay, "mytool show x"]);
    assert_eq!(outcome.exit_code, Some(0), "{}", outcome.stdout);
    assert!(
        outcome.stdout.trim_end().ends_with("allow: mytool show"),
        "{}",
        outcome.stdout
    );
    let segments = outcome.segment_lines();
    assert!(!segments.is_empty(), "{}", outcome.stdout);
    assert!(
        segments.iter().all(|line| !line.contains("--policy")),
        "{}",
        outcome.stdout
    );
}

#[test]
fn explain_with_tree_prints_the_parse_facts() {
    let outcome = explain(&["--tree", "git status"]);
    assert_eq!(outcome.exit_code, Some(0), "{}", outcome.stdout);
    let facts: Vec<&str> = outcome.stdout.lines().map(str::trim_start).collect();
    assert!(
        facts.iter().any(|line| line.starts_with("has_error")),
        "{}",
        outcome.stdout
    );
    assert!(
        facts.iter().any(|line| line.starts_with("cuts")),
        "{}",
        outcome.stdout
    );
    assert!(
        outcome
            .segment_lines()
            .iter()
            .all(|line| !line.contains("--tree")),
        "{}",
        outcome.stdout
    );
}

#[test]
fn explain_without_a_command_exits_2() {
    let outcome = explain(&[]);
    assert_eq!(outcome.exit_code, Some(2), "{}", outcome.stdout);
    assert!(outcome.stdout.is_empty(), "{}", outcome.stdout);
}
