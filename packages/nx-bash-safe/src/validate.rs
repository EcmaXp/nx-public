//! Check a policy, loudly.
//!
//! `nix build` covers the baseline, but nothing covers a freshly edited overlay,
//! because the overlay needs no rebuild. This is what closes that gap: edit,
//! validate, done, in seconds and without a build.
//!
//! It is also the only place a discarded row is ever mentioned. The hook stays
//! silent about one on purpose, since discarding can only add prompts, but
//! silence is a poor way to learn you mistyped a table.

use std::fmt::Write as _;

use serde_json::{Value, json};

use crate::policy::Policy;
use crate::policy::load::{self, Report};

fn verdict(allow: bool, reason: Option<&Value>) -> String {
    let word = if allow { "allow" } else { "prompt" };
    match reason {
        None | Some(Value::Null) => word.to_owned(),
        Some(reason) => format!("{word} {reason}"),
    }
}

fn judge_row(line: &str, policy: &Policy) -> Result<Option<String>, String> {
    let row: Value =
        serde_json::from_str(line).map_err(|error| format!("not a JSON row: {error}"))?;
    let (command, got) = if let Some(command) = row.get("c").and_then(Value::as_str) {
        let input = json!({"command": command});
        (command.to_owned(), crate::decide(&input, "", policy))
    } else if let Some(input) = row.get("input") {
        let mode = row.get("m").and_then(Value::as_str).unwrap_or("");
        let command = match input.get("command").and_then(Value::as_str) {
            Some(command) => command.to_owned(),
            None => input.to_string(),
        };
        (command, crate::decide(input, mode, policy))
    } else {
        return Err("a row needs c or input".to_owned());
    };
    let Some(want_allow) = row.get("allow").and_then(Value::as_bool) else {
        return Err("a row needs a boolean allow".to_owned());
    };
    let want_reason = row.get("r");
    let got_reason = json!(got);
    let matches = got.is_some() == want_allow && want_reason.is_none_or(|want| *want == got_reason);
    Ok((!matches).then(|| {
        format!(
            "{command}: want {}, got {}",
            verdict(want_allow, want_reason),
            verdict(got.is_some(), Some(&got_reason))
        )
    }))
}

/// A case file: one `command<TAB>allow|prompt` or one JSON fixture row per line, `#` for a comment.
fn run_cases(path: &str, policy: &Policy) -> Result<(usize, Vec<String>), std::io::Error> {
    let text = std::fs::read_to_string(path)?;
    let mut checked = 0;
    let mut failures = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('{') {
            let number = index + 1;
            match judge_row(line, policy) {
                Ok(mismatch) => {
                    checked += 1;
                    failures.extend(mismatch.map(|mismatch| format!("line {number}: {mismatch}")));
                }
                Err(malformed) => failures.push(format!("line {number}: {malformed}")),
            }
            continue;
        }
        let (command, expected) = match line.rsplit_once('\t') {
            Some(parts) => parts,
            None => {
                failures.push(format!("{line}: no tab separating the expectation"));
                continue;
            }
        };
        let want_allow = match expected.trim() {
            "allow" => true,
            "prompt" => false,
            other => {
                failures.push(format!("{command}: unknown expectation {other}"));
                continue;
            }
        };
        checked += 1;
        let got = crate::classify(command, policy);
        if got.is_some() != want_allow {
            failures.push(format!(
                "{command}: want {expected}, got {}",
                got.unwrap_or_else(|| "prompt".to_owned())
            ));
        }
    }
    Ok((checked, failures))
}

pub fn validate(policy: &Policy, report: &Report, cases: Option<&str>) -> i32 {
    let source = match report.source {
        load::Source::Manifest => "manifest",
        load::Source::Baseline => "baseline fallback, no manifest",
    };
    let mut out = String::new();
    writeln!(out, "files: {} ({source})", report.files.len()).unwrap();
    for path in &report.files {
        writeln!(out, "  {}", path.display()).unwrap();
    }
    writeln!(out, "rules: {}", report.rules).unwrap();
    writeln!(out, "readers: {}", policy.readers.len()).unwrap();

    let mut code = 0;
    if report.problems.is_empty() {
        writeln!(out, "discarded: none").unwrap();
    } else {
        writeln!(out, "discarded: {}", report.problems.len()).unwrap();
        for problem in &report.problems {
            writeln!(out, "  {problem}").unwrap();
        }
        code = 1;
    }

    if let Some(path) = cases {
        match run_cases(path, policy) {
            Err(error) => {
                eprintln!("{path}: {error}");
                code = 1;
            }
            Ok((checked, failures)) => {
                writeln!(out, "cases: {checked} checked, {} failed", failures.len()).unwrap();
                for failure in &failures {
                    writeln!(out, "  {failure}").unwrap();
                }
                if !failures.is_empty() {
                    code = 1;
                }
            }
        }
    }
    crate::stdout::finish(&out, code)
}

/// Load and report in one step, for the CLI.
pub fn run(explicit: &[String], cases: Option<&str>) -> i32 {
    let (policy, report) = load::load(explicit);
    validate(&policy, &report, cases)
}
