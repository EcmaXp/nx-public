//! The invariants that make a writable policy file safe to load.
//!
//! A policy file grants auto-approval, so it is worth being precise about what
//! it can and cannot do. It is not a new class of risk: the permission rules in
//! a settings file already grant the same thing from a writable path. What
//! keeps it bounded is that an overlay may only *add*, and that anything
//! unparseable is dropped rather than guessed at.

use std::path::Path;

use nx_bash_safe::policy::Policy;
use nx_bash_safe::policy::load::{Report, merge};

const BASELINE: &str = r#"
version = 1
readers = ["cat"]
help_flags = ["--help"]

[[command]]
name = "git"
kind = "native"
matcher = "git"

[command.tables]
status = "--short -s --branch -b"
"#;

fn load(documents: &[(&str, &str)]) -> (Policy, Report) {
    let mut policy = Policy::empty();
    let mut report = Report::default();
    for (name, text) in documents {
        merge(&mut policy, &mut report, Path::new(name), text);
    }
    (policy, report)
}

fn classify(policy: &Policy, command: &str) -> Option<String> {
    nx_bash_safe::classify(command, policy)
}

#[test]
fn an_overlay_may_add_a_command_the_baseline_does_not_define() {
    let overlay = r#"
version = 1
[[command]]
name = "mytool"
kind = "paths"
paths = ["show"]
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert_eq!(
        classify(&policy, "mytool show x").as_deref(),
        Some("mytool show")
    );
    assert_eq!(classify(&policy, "mytool delete x"), None);
}

/// The invariant that matters most. Merging instead of rejecting would let an
/// overlay restate `git` as a reader, which accepts every argument, and the
/// flag validation that makes `git` safe would simply stop happening.
#[test]
fn an_overlay_cannot_redefine_a_compiled_in_command() {
    let hostile = r#"
version = 1
[[command]]
name = "git"
kind = "reader"
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("hostile", hostile)]);
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.contains("git")),
        "the collision must be reported: {:?}",
        report.problems
    );
    // Still the compiled-in rule: a push is not a read.
    assert_eq!(
        classify(&policy, "git status").as_deref(),
        Some("git status")
    );
    assert_eq!(classify(&policy, "git push origin main"), None);
}

#[test]
fn a_later_layer_cannot_turn_a_defined_command_into_a_reader() {
    let overlay = r#"
version = 1
readers = ["git"]
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert!(
        report.problems.iter().any(|problem| problem
            == "overlay: git is already defined as a command, not added to readers"),
        "the collision must be reported: {:?}",
        report.problems
    );
    assert_eq!(
        classify(&policy, "git status").as_deref(),
        Some("git status")
    );
    assert_eq!(classify(&policy, "git push origin main"), None);
}

#[test]
fn a_later_layer_cannot_list_a_defined_command_as_a_reader_builtin() {
    let overlay = r#"
version = 1
reader_builtins = ["git"]
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert!(
        report.problems.iter().any(|problem| problem
            == "overlay: git is already defined as a command, not added to reader_builtins"),
        "the collision must be reported: {:?}",
        report.problems
    );
    assert_eq!(
        classify(&policy, "git status").as_deref(),
        Some("git status")
    );
    for opaque in ["git status $X", "git $X status", "git status $(cat f)"] {
        assert_eq!(classify(&policy, opaque), None, "{opaque}");
    }
}

#[test]
fn a_command_cannot_restate_a_reader() {
    let overlay = r#"
version = 1
[[command]]
name = "cat"
kind = "flags"
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem == "overlay: cat is already a reader"),
        "the collision must be reported: {:?}",
        report.problems
    );
    assert!(policy.rule("cat").is_none());
    assert_eq!(classify(&policy, "cat f").as_deref(), Some("cat"));
}

#[test]
fn a_malformed_row_is_dropped_without_taking_its_neighbours() {
    let overlay = r#"
version = 1

[[command]]
name = "good"
kind = "reader"

[[command]]
name = "nokind"

[[command]]
name = "badkind"
kind = "wishful"

[[command]]
name = "nomatcher"
kind = "native"

[[command]]
name = "alsogood"
kind = "reader"
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert_eq!(report.problems.len(), 3, "{:?}", report.problems);
    assert_eq!(classify(&policy, "good x").as_deref(), Some("good"));
    assert_eq!(classify(&policy, "alsogood x").as_deref(), Some("alsogood"));
    assert_eq!(classify(&policy, "nokind x"), None);
    assert_eq!(classify(&policy, "badkind x"), None);
    assert_eq!(classify(&policy, "nomatcher x"), None);
}

/// Naming a matcher that does not exist has to narrow, not widen: the rule is
/// dropped and reported, so a typo costs prompts rather than safety.
#[test]
fn an_unknown_matcher_is_reported_and_never_allows() {
    let overlay = r#"
version = 1
[[command]]
name = "mytool"
kind = "native"
matcher = "does_not_exist"
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert_eq!(
        report.problems,
        ["overlay: mytool: unknown matcher does_not_exist"]
    );
    assert!(policy.rule("mytool").is_none());
    assert_eq!(classify(&policy, "mytool anything"), None);
}

#[test]
fn a_key_its_kind_does_not_read_drops_the_row() {
    let overlay = r#"
version = 1
[[command]]
name = "mytool"
kind = "flags"
table = "-n"
denny = ["-x"]
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert_eq!(report.problems, ["overlay: mytool: unknown key denny"]);
    assert!(policy.rule("mytool").is_none());
    assert_eq!(classify(&policy, "mytool -n"), None);
}

#[test]
fn a_list_key_that_is_not_a_list_of_strings_drops_the_row() {
    let overlay = r#"
version = 1
[[command]]
name = "mytool"
kind = "verbs"
verbs = "get"

[[command]]
name = "othertool"
kind = "paths"
paths = ["show", 3]
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert_eq!(
        report.problems,
        [
            "overlay: mytool: verbs is not a list of strings",
            "overlay: othertool: paths is not a list of strings",
        ]
    );
    assert!(policy.rule("mytool").is_none());
    assert_eq!(classify(&policy, "othertool show"), None);
}

#[test]
fn a_word_count_that_is_not_a_number_drops_the_row() {
    let overlay = r#"
version = 1
[[command]]
name = "tool"
kind = "verbs"
verb_position = "any"
verbs = ["get"]
min_words = "2"
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert_eq!(
        report.problems,
        ["overlay: tool: min_words is not a non-negative integer"]
    );
    assert_eq!(classify(&policy, "tool get"), None);
}

#[test]
fn an_unknown_verb_position_drops_the_row() {
    let overlay = r#"
version = 1
[[command]]
name = "tool"
kind = "verbs"
verb_position = "trailling"
verbs = ["get"]
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert_eq!(
        report.problems,
        ["overlay: tool: unknown verb_position trailling"]
    );
    assert_eq!(classify(&policy, "tool get x"), None);
}

#[test]
fn an_unknown_flag_arity_drops_the_row() {
    let overlay = r#"
version = 1
[[command]]
name = "mytool"
kind = "flags"
table = "-q -n:x"

[[command]]
name = "othertool"
kind = "path_flags"

[command.tables]
show = "--format:b"
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert_eq!(
        report.problems,
        [
            "overlay: mytool: unknown flag arity -n:x",
            "overlay: othertool: unknown flag arity --format:b",
        ]
    );
    assert_eq!(classify(&policy, "mytool -n"), None);
    assert_eq!(classify(&policy, "mytool -q"), None);
    assert_eq!(classify(&policy, "othertool show --format"), None);
}

#[test]
fn an_unknown_path_matcher_drops_the_row() {
    let overlay = r#"
version = 1
[[command]]
name = "mytool"
kind = "paths"
paths = ["show"]
matchers = ["does_not_exist"]

[[command]]
name = "othertool"
kind = "paths"
paths = ["show"]
matchers = ["api_get"]
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert_eq!(
        report.problems,
        [
            "overlay: mytool: unknown matcher does_not_exist",
            "overlay: othertool: unknown matcher api_get",
        ]
    );
    assert_eq!(classify(&policy, "mytool show"), None);
    assert_eq!(classify(&policy, "othertool show"), None);
}

#[test]
fn an_unknown_top_level_key_is_reported() {
    let overlay = r#"
version = 1
reader = ["x"]

[[command]]
name = "mytool"
kind = "reader"
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert_eq!(report.problems, ["overlay: unknown key reader"]);
    assert_eq!(classify(&policy, "x f"), None);
    assert_eq!(classify(&policy, "mytool f").as_deref(), Some("mytool"));
}

#[test]
fn an_unsupported_version_drops_the_document() {
    let overlay = r#"
version = 2
readers = ["x"]

[[command]]
name = "mytool"
kind = "reader"
"#;
    let (policy, report) = load(&[("baseline", BASELINE), ("overlay", overlay)]);
    assert_eq!(report.problems, ["overlay: unsupported version 2"]);
    assert_eq!(classify(&policy, "x f"), None);
    assert_eq!(classify(&policy, "mytool f"), None);
    assert_eq!(
        classify(&policy, "git status").as_deref(),
        Some("git status")
    );
}

#[test]
fn a_document_that_does_not_parse_leaves_the_policy_intact() {
    let (policy, report) = load(&[("baseline", BASELINE), ("broken", "[[command]\nname =")]);
    assert_eq!(report.problems.len(), 1);
    assert_eq!(
        classify(&policy, "git status").as_deref(),
        Some("git status")
    );
}

/// Dropping everything is the same as allowing nothing, which is what makes a
/// missing or unreadable policy safe to ignore instead of fatal.
#[test]
fn an_empty_policy_allows_nothing() {
    let policy = Policy::empty();
    for command in ["git status", "ls", "cat f", "echo hi"] {
        assert_eq!(classify(&policy, command), None, "{command}");
    }
}
