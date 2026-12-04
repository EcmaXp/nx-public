//! The hook contract, asserted before any policy exists to satisfy it.
//!
//! What is pinned here is not "the right commands are allowed" (that is the
//! case fixture's job) but the surrounding discipline: an unparseable, hostile,
//! or simply irrelevant payload must produce no stdout, no stderr, and exit 0,
//! because Claude Code surfaces hook output in the transcript and a hook that
//! fails loudly is worse than one that stays quiet.

use std::io::Write;
use std::process::{Output, Stdio};

use nx_bash_safe::hook::{allow_json, permission_request_allow_json};
use serde_json::{Value, json};

mod common;

fn run(stdin: &str) -> Output {
    let mut child = common::command()
        .arg("hook")
        .env("HOME", "/nonexistent")
        .env_remove("NX_BASH_SAFE_LAYERS")
        .env_remove("NX_BASH_SAFE_POLICY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(stdin.as_bytes())
        .expect("write");
    child.wait_with_output().expect("wait")
}

fn assert_silent(output: &Output, what: &str) {
    assert_eq!(
        output.status.code(),
        Some(0),
        "{what}: exit code must be 0, hook failures surface to the user"
    );
    assert!(
        output.stdout.is_empty(),
        "{what}: expected no stdout, got {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        output.stderr.is_empty(),
        "{what}: expected no stderr, got {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn empty_stdin_is_silent() {
    assert_silent(&run(""), "empty stdin");
}

#[test]
fn malformed_json_is_silent() {
    assert_silent(&run("{not json"), "malformed json");
    assert_silent(&run("[]"), "wrong toplevel type");
    assert_silent(&run("null"), "null payload");
}

#[test]
fn embedded_nul_is_silent() {
    assert_silent(&run("{\"tool_name\":\"Bash\0\"}"), "embedded NUL");
}

#[test]
fn a_payload_for_another_tool_is_silent() {
    let payload = json!({
        "tool_name": "Read",
        "tool_input": {"file_path": "/etc/passwd"},
    });
    assert_silent(&run(&payload.to_string()), "non-Bash tool");
}

#[test]
fn a_bash_payload_without_a_command_is_silent() {
    let payload = json!({"tool_name": "Bash", "tool_input": {}});
    assert_silent(&run(&payload.to_string()), "no command");
}

/// Size is the point here, not the verdict, so the command is one that
/// prompts: a huge *allowed* command would pass this by printing, and prove
/// nothing about surviving the input.
#[test]
fn an_oversized_payload_is_silent() {
    let payload = json!({
        "tool_name": "Bash",
        "tool_input": {"command": "git push origin ".repeat(20_000)},
    });
    assert_silent(&run(&payload.to_string()), "300KB payload");
}

/// The hook does its job when a policy is loaded: this is the other half of
/// the contract, and without it the silence assertions above would also pass
/// on a binary that never allows anything.
#[test]
fn a_read_only_command_is_allowed() {
    let payload = json!({
        "tool_name": "Bash",
        "tool_input": {"command": "git status && rg -n foo src/"},
    });
    let output = run(&payload.to_string());
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let body: Value =
        serde_json::from_slice(&output.stdout).expect("an allow decision is one JSON line");
    assert_eq!(
        body["hookSpecificOutput"]["permissionDecisionReason"],
        Value::String("safe command: git status, rg".to_owned())
    );
}

#[test]
fn an_unknown_verb_fails_loudly_but_hook_never_does() {
    let output = common::command().arg("frobnicate").output().expect("run");
    assert_eq!(output.status.code(), Some(2));
    assert!(!output.stderr.is_empty());
}

/// The exact bytes an allow decision produces. Claude Code parses this, so the
/// assertion is on the parsed value, but the "safe command: " prefix is part of
/// what the user sees and what the recorded oracle contains.
#[test]
fn the_allow_body_matches_the_recorded_shape() {
    let body: Value = allow_json("git status, rg");
    assert_eq!(
        body,
        json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "allow",
                "permissionDecisionReason": "safe command: git status, rg",
            }
        })
    );
}

fn hook_payload(event: &str, mode: &str, command: &str) -> String {
    json!({
        "hook_event_name": event,
        "permission_mode": mode,
        "tool_name": "Bash",
        "tool_input": {"command": command},
    })
    .to_string()
}

fn permission_request(mode: &str, command: &str) -> String {
    hook_payload("PermissionRequest", mode, command)
}

fn pre_tool_use(mode: &str, command: &str) -> String {
    hook_payload("PreToolUse", mode, command)
}

fn allow_body(output: &Output) -> Value {
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).expect("an allow decision is one JSON line")
}

#[test]
fn the_permission_request_body_matches_the_documented_shape() {
    assert_eq!(
        permission_request_allow_json(),
        json!({
            "hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": {"behavior": "allow"},
            }
        })
    );
}

#[test]
fn permission_request_in_plan_mode_allows_what_policy_allows() {
    let output = run(&permission_request("plan", "git status && rg -n foo src/"));
    assert_eq!(allow_body(&output), permission_request_allow_json());
}

#[test]
fn permission_request_outside_plan_mode_stays_silent() {
    for mode in [
        "",
        "default",
        "acceptEdits",
        "auto",
        "dontAsk",
        "bypassPermissions",
    ] {
        assert_silent(&run(&permission_request(mode, "git status")), mode);
    }
}

#[test]
fn permission_request_stays_silent_when_policy_does_not_allow() {
    assert_silent(
        &run(&permission_request("plan", "git push origin main")),
        "unproven command",
    );
}

#[test]
fn permission_request_keeps_the_plan_mode_block() {
    let command = "git fetch origin";
    let outside_plan_mode = allow_body(&run(&pre_tool_use("default", command)));
    assert_eq!(outside_plan_mode, allow_json("git fetch"));
    assert_silent(
        &run(&permission_request("plan", command)),
        "mutating reason",
    );
}

#[test]
fn permission_request_never_emits_deny() {
    for mode in ["plan", "default"] {
        for command in [
            "git reset --hard",
            "git push --force origin main",
            "git status",
        ] {
            let output = run(&permission_request(mode, command));
            assert_eq!(output.status.code(), Some(0));
            assert!(output.stderr.is_empty());
            if !output.stdout.is_empty() {
                assert_eq!(allow_body(&output), permission_request_allow_json());
            }
        }
    }
}

#[test]
fn pre_tool_use_in_plan_mode_keeps_the_pre_tool_use_body() {
    let output = run(&pre_tool_use("plan", "git status"));
    assert_eq!(allow_body(&output), allow_json("git status"));
}

#[test]
fn missing_event_name_is_treated_as_pre_tool_use() {
    let unnamed = json!({
        "permission_mode": "default",
        "tool_name": "Bash",
        "tool_input": {"command": "git status"},
    });
    let unnamed = run(&unnamed.to_string());
    let named = run(&pre_tool_use("default", "git status"));
    assert!(!named.stdout.is_empty());
    assert_eq!(unnamed.stdout, named.stdout);
}

#[test]
fn an_unknown_event_name_is_silent() {
    for event in [json!("PostToolUse"), json!("Stop"), json!(7), Value::Null] {
        let payload = json!({
            "hook_event_name": event,
            "permission_mode": "plan",
            "tool_name": "Bash",
            "tool_input": {"command": "git status"},
        });
        assert_silent(&run(&payload.to_string()), "unknown event");
    }
}
