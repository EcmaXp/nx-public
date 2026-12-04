use nx_bash_safe::env::{self, Facts};
use nx_bash_safe::parse::{OPAQUE, dump_source};
use nx_bash_safe::policy::Policy;
use serde_json::json;

const NEVER_SET: &str = "NX_BASH_SAFE_A_VARIABLE_NOBODY_SETS";

fn on_a_fresh_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::spawn(work)
        .join()
        .expect("the thread finishes")
}

fn facts(home: Option<&str>, tmp_ok: &[(&str, bool)]) -> Facts {
    Facts {
        home: home.map(str::to_owned),
        tmp_ok: tmp_ok
            .iter()
            .map(|(name, trusted)| ((*name).to_owned(), *trusted))
            .collect(),
    }
}

fn segments(command: &str) -> Vec<Vec<String>> {
    dump_source(command.as_bytes(), &Policy::empty()).segments
}

#[test]
fn a_missing_fact_is_untrusted_once_facts_are_injected() {
    on_a_fresh_thread(|| {
        env::inject(facts(None, &[("TMPDIR", true)]));
        assert!(env::env_tmp_ok("TMPDIR"));
        assert!(!env::env_tmp_ok("SCRATCHPAD"));
        assert!(!env::env_tmp_ok(NEVER_SET));
        assert!(env::scratch_path("$TMPDIR/out.txt"));
        assert!(!env::scratch_path("$SCRATCHPAD/out.txt"));
    });
}

#[test]
fn injected_facts_with_nothing_in_them_trust_nothing() {
    on_a_fresh_thread(|| {
        env::inject(Facts::default());
        assert!(!env::env_tmp_ok("TMPDIR"));
        assert!(!env::env_tmp_ok("SCRATCHPAD"));
        assert_eq!(env::home(), None);
    });
}

#[test]
fn an_injected_fact_that_says_untrusted_stays_untrusted() {
    on_a_fresh_thread(|| {
        env::inject(facts(None, &[("TMPDIR", false), ("SCRATCHPAD", true)]));
        assert!(!env::env_tmp_ok("TMPDIR"));
        assert!(env::env_tmp_ok("SCRATCHPAD"));
    });
}

#[test]
fn native_code_never_sees_injected_facts_by_default() {
    on_a_fresh_thread(|| {
        assert_eq!(env::home(), std::env::var("HOME").ok());
        assert!(
            env::env_tmp_ok(NEVER_SET),
            "an unset variable expands to nothing, so the native binary trusts it"
        );
    });
}

#[test]
fn injected_facts_stay_on_the_thread_that_injected_them() {
    on_a_fresh_thread(|| env::inject(facts(Some("/injected/elsewhere"), &[])));
    on_a_fresh_thread(|| {
        assert_eq!(env::home(), std::env::var("HOME").ok());
        assert!(env::env_tmp_ok(NEVER_SET));
    });
}

#[test]
fn an_injected_home_folds_into_the_command() {
    on_a_fresh_thread(|| {
        env::inject(facts(Some("/injected/home"), &[]));
        assert_eq!(
            segments("cat $HOME/notes"),
            vec![vec!["cat".to_owned(), "/injected/home/notes".to_owned()]]
        );
    });
}

#[test]
fn injected_facts_without_a_home_leave_the_expansion_opaque() {
    on_a_fresh_thread(|| {
        env::inject(facts(None, &[]));
        assert_eq!(
            segments("cat $HOME/notes"),
            vec![vec!["cat".to_owned(), OPAQUE.to_owned()]]
        );
    });
}

#[test]
fn an_injected_tmp_fact_decides_whether_the_variable_stays_literal() {
    on_a_fresh_thread(|| {
        env::inject(facts(None, &[("TMPDIR", true), ("SCRATCHPAD", false)]));
        assert_eq!(
            segments("cat $TMPDIR/a $SCRATCHPAD/b"),
            vec![vec![
                "cat".to_owned(),
                "$TMPDIR/a".to_owned(),
                OPAQUE.to_owned()
            ]]
        );
    });
}

#[test]
fn facts_survive_the_trip_through_json() {
    let sent = facts(Some("/Users/x"), &[("TMPDIR", true), ("SCRATCHPAD", false)]);
    let document = sent.to_json();
    assert_eq!(
        document,
        json!({"home": "/Users/x", "tmp_ok": {"TMPDIR": true, "SCRATCHPAD": false}})
    );
    assert_eq!(Facts::from_json(&document), Some(sent));
    let homeless = facts(None, &[]);
    assert_eq!(homeless.to_json(), json!({"home": null, "tmp_ok": {}}));
    assert_eq!(Facts::from_json(&homeless.to_json()), Some(homeless));
}

#[test]
fn facts_of_the_wrong_shape_are_refused() {
    for malformed in [
        json!({"tmp_ok": {}}),
        json!({"home": 7, "tmp_ok": {}}),
        json!({"home": null}),
        json!({"home": null, "tmp_ok": []}),
        json!({"home": null, "tmp_ok": {"TMPDIR": "yes"}}),
        json!(null),
    ] {
        assert_eq!(Facts::from_json(&malformed), None, "{malformed}");
    }
}
