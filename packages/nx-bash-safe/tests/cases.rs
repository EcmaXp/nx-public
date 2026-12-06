use serde_json::{Value, json};

mod common;

const CASES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/cases.jsonl");
const DECIDE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/decide.jsonl");

fn rows(path: &str) -> Vec<Value> {
    std::fs::read_to_string(path)
        .expect("read fixture")
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("fixture row"))
        .collect()
}

/// Replay a fixture through the real binary, under the environment the
/// expectations were recorded in: `$TMPDIR` and `$SCRATCHPAD` are trusted only
/// when they resolve into tmp, so they decide some of these cases.
fn replayed(input: String, tag: &str) -> Vec<Value> {
    fixture_rows("replay", input, tag)
}

fn fixture_rows(verb: &str, input: String, tag: &str) -> Vec<Value> {
    let scratch =
        std::env::temp_dir().join(format!("nx-bash-safe-{tag}-{}.jsonl", std::process::id()));
    std::fs::write(&scratch, input).expect("write scratch fixture");
    let output = common::command()
        .arg(verb)
        .arg(&scratch)
        .env("TMPDIR", "/tmp/claude")
        .env("SCRATCHPAD", "/tmp/claude/scratchpad")
        // No HOME means no overlay, so these run against the baseline alone.
        // That is what keeps this suite hermetic and identical under a packaged
        // build, where the overlay does not exist. The cases the overlay
        // decides live beside the overlay.
        .env("HOME", "/nonexistent")
        .env_remove("NX_BASH_SAFE_LAYERS")
        .env_remove("NX_BASH_SAFE_POLICY")
        .output()
        .expect("run the fixture verb");
    let _ = std::fs::remove_file(&scratch);
    assert!(
        output.status.success(),
        "{verb} failed with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{verb} wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("ndjson row"))
        .collect()
}

#[test]
fn classification_matches_the_recorded_expectations() {
    let want = rows(CASES);
    let input: String = want
        .iter()
        .map(|row| format!("{}\n", json!({"c": row["c"], "s": row["s"], "m": row["m"]})))
        .collect();
    let got = replayed(input, "cases");
    assert_eq!(want.len(), got.len());

    let mut failures = Vec::new();
    for (want_row, got_row) in want.iter().zip(&got) {
        let command = want_row["c"].as_str().unwrap_or_default();
        if want_row["allow"] != got_row["a"] {
            failures.push(format!(
                "{command:?}: want {}, got {}",
                want_row["allow"], got_row["a"]
            ));
        } else if want_row["r"] != got_row["r"] {
            failures.push(format!(
                "{command:?}: reason want {} got {}",
                want_row["r"], got_row["r"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases failed:\n  {}",
        failures.len(),
        want.len(),
        failures.join("\n  ")
    );
}

#[test]
fn the_suite_still_spends_most_of_itself_on_rejections() {
    let cases = rows(CASES);
    let rejects = cases.iter().filter(|row| row["allow"] == false).count();
    assert!(
        rejects * 2 >= cases.len(),
        "only {rejects} of {} cases expect a rejection; the suite is drifting \
         toward testing what works instead of what must not",
        cases.len()
    );
}

/// Plan mode and the sandbox annotation live in `decide`, not `classify`, and
/// the corpus cannot cover them: a suppressed call prints nothing, and nothing
/// is what the transcripts record.
#[test]
fn plan_mode_and_the_sandbox_flag_match_the_recorded_expectations() {
    let want = rows(DECIDE);
    let input: String = want
        .iter()
        .map(|row| {
            let tool_input = &row["input"];
            format!(
                "{}\n",
                json!({
                    "c": tool_input["command"],
                    "s": tool_input.get("dangerouslyDisableSandbox").is_some_and(|flag| flag == true),
                    "m": row["m"],
                })
            )
        })
        .collect();
    let got = replayed(input, "decide");
    assert_eq!(want.len(), got.len());

    let mut failures = Vec::new();
    for (want_row, got_row) in want.iter().zip(&got) {
        if want_row["allow"] != got_row["a"] || want_row["r"] != got_row["r"] {
            failures.push(format!(
                "{} in mode {}: want {} / {}, got {} / {}",
                want_row["input"]["command"],
                want_row["m"],
                want_row["allow"],
                want_row["r"],
                got_row["a"],
                got_row["r"],
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const WORD_COUNTS_ON_BOTH_SIDES_OF_32_BITS: &str = r#"
version = 1

[[command]]
name = "widetool"
kind = "verbs"
verbs = ["get"]
min_words = 4294967296

[[command]]
name = "narrowtool"
kind = "verbs"
verbs = ["get"]
min_words = 1
"#;

#[test]
fn a_word_count_past_32_bits_is_never_read_as_zero() {
    let scratch = std::env::temp_dir().join(format!("nx-bash-safe-width-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("create scratch");
    let policy = scratch.join("width.toml");
    std::fs::write(&policy, WORD_COUNTS_ON_BOTH_SIDES_OF_32_BITS).expect("write policy");
    let rows = scratch.join("rows.jsonl");
    let input = format!(
        "{}\n{}\n",
        json!({"c": "widetool get"}),
        json!({"c": "narrowtool get"})
    );
    std::fs::write(&rows, input).expect("write rows");
    let output = common::command()
        .arg("replay")
        .arg(&rows)
        .arg("--policy")
        .arg(&policy)
        .env("TMPDIR", "/tmp/claude")
        .env("SCRATCHPAD", "/tmp/claude/scratchpad")
        .env("HOME", "/nonexistent")
        .output()
        .expect("run replay");
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(
        output.stderr.is_empty(),
        "replay wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let got: Vec<Value> = String::from_utf8(output.stdout)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("ndjson row"))
        .collect();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0]["a"], false, "a minimum no command can reach");
    assert_eq!(got[1]["r"], "narrowtool get");
}

const MISPARSED_PIPELINE_TAIL: &str = r#"grep -v "A\|B" | grep -A1 "name\" x" | head -2"#;
const READ: &str = "cat a.txt";
const UNCLASSIFIABLE: &str = "rm -rf ./x";

fn re_split_into_three_pieces(pieces: [&str; 3]) -> String {
    let [first, second, third] = pieces;
    format!(
        "{first} | {MISPARSED_PIPELINE_TAIL}\n\
         {second} 2>&1 | {MISPARSED_PIPELINE_TAIL}\n\
         {third} 2>&1 | head -1"
    )
}

#[test]
fn a_re_split_command_with_one_unclassifiable_piece_still_prompts() {
    let commands = [
        re_split_into_three_pieces([READ, READ, READ]),
        re_split_into_three_pieces([UNCLASSIFIABLE, READ, READ]),
        re_split_into_three_pieces([READ, UNCLASSIFIABLE, READ]),
        re_split_into_three_pieces([READ, READ, UNCLASSIFIABLE]),
    ];
    let input: String = commands
        .iter()
        .map(|command| format!("{}\n", json!({"c": command})))
        .collect();

    let dumped = fixture_rows("dump-segments", input.clone(), "re-split-cuts");
    assert_eq!(dumped.len(), commands.len());
    for (command, row) in commands.iter().zip(&dumped) {
        assert_eq!(
            row["cuts"].as_array().map(Vec::len),
            Some(2),
            "{command:?} is no longer re-split into three pieces"
        );
    }

    let got = replayed(input, "re-split");
    assert_eq!(got.len(), commands.len());
    assert_eq!(got[0]["a"], true, "every piece is a read");
    for (command, row) in commands.iter().zip(&got).skip(1) {
        assert_eq!(row["a"], false, "{command:?}");
        assert_eq!(row["r"], Value::Null, "{command:?}");
    }
}
