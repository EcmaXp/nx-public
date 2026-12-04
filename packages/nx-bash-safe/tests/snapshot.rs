use std::path::{Path, PathBuf};
use std::process::Command;

use nx_bash_safe::policy::collect;
use nx_bash_safe::policy::load::{Content, Entry, Snapshot, Source, assemble, load};
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_nx-bash-safe");
const CHECKOUT_BASELINE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/policy");
const FILE_CAP: usize = 16;
const BYTE_CAP: usize = 256 * 1024;
const RULE_CAP: usize = 512;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "nx-bash-safe-snapshot-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch");
        Self(dir)
    }

    fn file(&self, relative: &str, body: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("create parent");
        std::fs::write(&path, body).expect("write file");
        path
    }

    fn layer(&self, name: &str, body: &str) -> PathBuf {
        self.file(&format!("{name}/policy.toml"), body);
        self.0.join(name)
    }

    fn manifest(&self, lines: &[&str]) -> PathBuf {
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        self.file("manifest", text)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

fn reader(name: &str) -> String {
    format!("[[command]]\nname = \"{name}\"\nkind = \"reader\"\n")
}

fn snapshot_with(configure: impl FnOnce(&mut Command)) -> Value {
    let mut command = Command::new(BIN);
    command
        .arg("snapshot")
        .env("HOME", "/nonexistent")
        .env_remove("NX_BASH_SAFE_LAYERS")
        .env_remove("NX_BASH_SAFE_POLICY")
        .env_remove("TMPDIR")
        .env_remove("SCRATCHPAD");
    configure(&mut command);
    let output = command.output().expect("run snapshot");
    assert_eq!(output.status.code(), Some(0));
    assert!(
        output.stderr.is_empty(),
        "snapshot wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).expect("utf-8");
    let line = text.strip_suffix('\n').expect("a final newline");
    assert!(!line.contains('\n'), "the snapshot is one line");
    serde_json::from_str(line).expect("the snapshot is JSON")
}

fn watched(snapshot: &Value, how: &str) -> Vec<String> {
    snapshot["watch"]
        .as_array()
        .expect("a watch list")
        .iter()
        .filter(|entry| entry["how"] == how)
        .map(|entry| entry["path"].as_str().expect("a path").to_owned())
        .collect()
}

fn text_entry(path: &str, text: String) -> Entry {
    Entry {
        path: path.to_owned(),
        content: Content::Text(text),
    }
}

#[test]
fn a_snapshot_assembles_to_the_policy_load_builds() {
    let scratch = Scratch::new("assemble");
    scratch.file(
        "layer/10-good.toml",
        format!("readers = [\"cat\"]\n{}", reader("good")),
    );
    scratch.file("layer/20-broken.toml", "[[command]\nname =");
    scratch.file("layer/30-not-utf8.toml", [0x66u8, 0xff, 0xfe]);
    scratch.file("layer/40-huge.toml", "#".repeat(BYTE_CAP + 1));
    scratch.file("layer/50-collides.toml", reader("good"));
    scratch.file("layer/60-no-kind.toml", "[[command]]\nname = \"nokind\"\n");
    scratch.file("layer/notes.txt", "not a policy file");
    let explicit = vec![shown(&scratch.0.join("layer"))];

    let (policy, report) = load(&explicit);
    let printed = collect::snapshot(&explicit).to_string();
    let document: Value = serde_json::from_str(&printed).expect("the snapshot is JSON");
    let snapshot = Snapshot::from_json(&document).expect("the snapshot is valid");
    let (assembled, assembled_report) = assemble(&snapshot);

    assert_eq!(format!("{assembled:?}"), format!("{policy:?}"));
    assert_eq!(format!("{assembled_report:?}"), format!("{report:?}"));
    assert_eq!(document["rules"], json!(report.rules));
    let ours: Vec<&String> = report
        .problems
        .iter()
        .filter(|problem| problem.starts_with(&explicit[0]))
        .collect();
    assert_eq!(ours.len(), 5, "{:?}", report.problems);
    assert!(ours[0].contains("20-broken.toml: "), "{}", ours[0]);
    assert!(
        ours[1].ends_with("30-not-utf8.toml: unreadable"),
        "{}",
        ours[1]
    );
    assert!(
        ours[2].ends_with("40-huge.toml: larger than 262144 bytes"),
        "{}",
        ours[2]
    );
    assert!(
        ours[3].ends_with("50-collides.toml: good is already defined"),
        "{}",
        ours[3]
    );
    assert!(
        ours[4].ends_with("60-no-kind.toml: nokind has no kind"),
        "{}",
        ours[4]
    );
}

#[test]
fn the_snapshot_holds_exactly_the_files_load_would_consider() {
    let scratch = Scratch::new("files");
    let first = scratch.layer("first", &reader("mytool"));
    let second = scratch.layer("second", &reader("othertool"));
    scratch.file("second/huge.toml", "#".repeat(BYTE_CAP + 1));
    let manifest = scratch.manifest(&[&shown(&first), &shown(&second), &shown(&first)]);

    let snapshot = snapshot_with(|command| {
        command.env("NX_BASH_SAFE_LAYERS", &manifest);
    });

    assert_eq!(snapshot["v"], 1);
    assert_eq!(snapshot["source"], "manifest");
    assert_eq!(snapshot["rules"], 2);
    assert_eq!(snapshot["problems"], json!([]));
    assert_eq!(
        snapshot["files"],
        json!([
            {"path": shown(&first.join("policy.toml")), "text": reader("mytool")},
            {"path": shown(&second.join("huge.toml")), "problem": "larger than 262144 bytes"},
            {"path": shown(&second.join("policy.toml")), "text": reader("othertool")},
        ])
    );
}

#[test]
fn the_file_count_cap_is_a_problem_that_belongs_to_no_file() {
    let scratch = Scratch::new("cap");
    for index in 0..20 {
        scratch.file(
            &format!("many/{index:02}.toml"),
            reader(&format!("tool{index}")),
        );
    }
    let manifest = scratch.manifest(&[&shown(&scratch.0.join("many"))]);

    let snapshot = snapshot_with(|command| {
        command.env("NX_BASH_SAFE_LAYERS", &manifest);
    });

    assert_eq!(snapshot["files"].as_array().map(Vec::len), Some(FILE_CAP));
    assert_eq!(
        snapshot["problems"],
        json!(["20 policy files, more than 16; the rest were ignored"])
    );
    assert_eq!(snapshot["rules"], FILE_CAP);
}

#[test]
fn the_snapshot_watches_the_manifest_and_every_layer_outside_the_store() {
    let scratch = Scratch::new("watch");
    let present = scratch.layer("present", &reader("mytool"));
    let absent = scratch.0.join("absent");
    let from_env_one = scratch.0.join("env-one");
    let from_env_two = scratch.0.join("env-two");
    let explicit = scratch.file("explicit.toml", reader("othertool"));
    let manifest = scratch.manifest(&[
        &shown(&present),
        "relative/is/not/a/layer",
        &shown(&absent),
        "/nix/store/00000000000000000000000000000000-layer/policy",
    ]);

    let snapshot = snapshot_with(|command| {
        command
            .env("NX_BASH_SAFE_LAYERS", &manifest)
            .env(
                "NX_BASH_SAFE_POLICY",
                format!("{}::{}", shown(&from_env_one), shown(&from_env_two)),
            )
            .env("TMPDIR", "/tmp")
            .arg("--policy")
            .arg(&explicit);
    });

    assert_eq!(
        snapshot["watch"],
        json!([
            {"path": shown(&manifest), "how": "realpath"},
            {"path": shown(&manifest), "how": "list"},
            {"path": shown(&present), "how": "list"},
            {"path": shown(&absent), "how": "list"},
            {"path": shown(&from_env_one), "how": "list"},
            {"path": shown(&from_env_two), "how": "list"},
            {"path": shown(&explicit), "how": "list"},
            {"path": "/tmp", "how": "realpath"},
        ])
    );
}

#[test]
fn a_store_layer_is_not_watched() {
    let scratch = Scratch::new("store");
    let live = scratch.layer("live", &reader("mytool"));
    let manifest = scratch.manifest(&[
        "/nix/store/00000000000000000000000000000000-baseline/share/policy",
        &shown(&live),
    ]);

    let snapshot = snapshot_with(|command| {
        command
            .env("NX_BASH_SAFE_LAYERS", &manifest)
            .arg("--policy")
            .arg("/nix/store/00000000000000000000000000000000-extra/policy.toml");
    });

    assert_eq!(
        watched(&snapshot, "list"),
        vec![shown(&manifest), shown(&live)]
    );
}

#[test]
fn a_manifest_edited_in_place_is_watched_by_content_as_well_as_by_resolved_path() {
    let scratch = Scratch::new("in-place");
    let layer = scratch.layer("layer", &reader("mytool"));
    let manifest = scratch.manifest(&[&shown(&layer)]);

    let snapshot = snapshot_with(|command| {
        command.env("NX_BASH_SAFE_LAYERS", &manifest);
    });

    assert_eq!(
        snapshot["watch"],
        json!([
            {"path": shown(&manifest), "how": "realpath"},
            {"path": shown(&manifest), "how": "list"},
            {"path": shown(&layer), "how": "list"},
        ])
    );
}

#[test]
fn a_missing_manifest_is_watched_and_so_is_the_baseline_that_stands_in() {
    let scratch = Scratch::new("missing");
    let manifest = scratch.0.join("no-manifest-here");

    let snapshot = snapshot_with(|command| {
        command.env("NX_BASH_SAFE_LAYERS", &manifest);
    });

    assert_eq!(snapshot["source"], "baseline");
    assert_eq!(watched(&snapshot, "realpath"), vec![shown(&manifest)]);
    assert_eq!(
        watched(&snapshot, "list"),
        vec![shown(&manifest), CHECKOUT_BASELINE.to_owned()]
    );
}

#[test]
fn a_manifest_whose_layers_are_all_gone_watches_them_and_the_baseline() {
    let scratch = Scratch::new("gone");
    let gone = scratch.0.join("gone");
    let manifest = scratch.manifest(&[&shown(&gone)]);

    let snapshot = snapshot_with(|command| {
        command.env("NX_BASH_SAFE_LAYERS", &manifest);
    });

    assert_eq!(snapshot["source"], "baseline");
    assert_eq!(
        watched(&snapshot, "list"),
        vec![shown(&manifest), shown(&gone), CHECKOUT_BASELINE.to_owned()]
    );
}

#[test]
fn the_default_manifest_path_is_under_home() {
    let snapshot = snapshot_with(|command| {
        command.env("HOME", "/nonexistent/home");
    });

    let default_manifest = "/nonexistent/home/.nx/manifest/layers/bash-safe".to_owned();
    assert_eq!(
        watched(&snapshot, "realpath"),
        vec![default_manifest.clone()]
    );
    assert_eq!(
        watched(&snapshot, "list"),
        vec![default_manifest, CHECKOUT_BASELINE.to_owned()]
    );
}

#[test]
fn without_a_home_or_an_override_there_is_no_manifest_to_watch() {
    let snapshot = snapshot_with(|command| {
        command.env_remove("HOME");
    });

    assert_eq!(watched(&snapshot, "realpath"), Vec::<String>::new());
    assert_eq!(
        watched(&snapshot, "list"),
        vec![CHECKOUT_BASELINE.to_owned()]
    );
    assert_eq!(snapshot["facts"]["home"], Value::Null);
}

#[test]
fn a_tmp_variable_that_does_not_resolve_yet_watches_each_missing_ancestor() {
    let scratch = Scratch::new("ancestors");
    let manifest = scratch.manifest(&[]);
    let deepest = scratch.0.join("not-yet/deeper");

    let snapshot = snapshot_with(|command| {
        command
            .env("NX_BASH_SAFE_LAYERS", &manifest)
            .env("SCRATCHPAD", &deepest)
            .env("TMPDIR", "");
    });

    assert_eq!(
        watched(&snapshot, "realpath"),
        vec![
            shown(&manifest),
            shown(&deepest),
            shown(&scratch.0.join("not-yet")),
            shown(&scratch.0),
        ]
    );
}

#[test]
fn the_facts_record_home_and_whether_each_tmp_variable_resolves_into_tmp() {
    let snapshot = snapshot_with(|command| {
        command
            .env("HOME", "/nonexistent/home")
            .env("TMPDIR", "/tmp/claude")
            .env("SCRATCHPAD", "/nonexistent/scratchpad");
    });

    assert_eq!(
        snapshot["facts"],
        json!({"home": "/nonexistent/home", "tmp_ok": {"TMPDIR": true, "SCRATCHPAD": false}})
    );
}

#[test]
fn an_unset_tmp_variable_is_recorded_as_trusted_like_the_native_decision() {
    let snapshot = snapshot_with(|_| {});

    assert_eq!(
        snapshot["facts"]["tmp_ok"],
        json!({"TMPDIR": true, "SCRATCHPAD": true})
    );
}

#[test]
fn a_snapshot_from_anywhere_cannot_exceed_the_caps() {
    let too_many_files: Vec<Entry> = (0..FILE_CAP + 4)
        .map(|index| {
            text_entry(
                &format!("/forged/{index:02}.toml"),
                reader(&format!("tool{index}")),
            )
        })
        .collect();
    let (policy, report) = assemble(&Snapshot {
        source: Source::Manifest,
        files: too_many_files,
        problems: Vec::new(),
    });
    assert_eq!(policy.rules.len(), FILE_CAP);
    assert_eq!(report.files.len(), FILE_CAP);
    assert_eq!(
        report.problems,
        vec!["20 policy files, more than 16; the rest were ignored".to_owned()]
    );

    let (policy, report) = assemble(&Snapshot {
        source: Source::Manifest,
        files: vec![text_entry(
            "/forged/huge.toml",
            format!("{}{}", reader("huge"), "#".repeat(BYTE_CAP)),
        )],
        problems: Vec::new(),
    });
    assert!(policy.rules.is_empty());
    assert!(report.files.is_empty());
    assert_eq!(
        report.problems,
        vec!["/forged/huge.toml: larger than 262144 bytes".to_owned()]
    );

    let crowded: Vec<Entry> = (0..3)
        .map(|file| {
            let rules: String = (0..300)
                .map(|rule| reader(&format!("t{file}x{rule}")))
                .collect();
            text_entry(&format!("/forged/crowded-{file}.toml"), rules)
        })
        .collect();
    let (policy, report) = assemble(&Snapshot {
        source: Source::Manifest,
        files: crowded,
        problems: Vec::new(),
    });
    assert_eq!(policy.rules.len(), RULE_CAP);
    assert_eq!(report.rules, RULE_CAP);
    assert_eq!(
        report.problems,
        vec![
            "/forged/crowded-1.toml: more than 512 rules".to_owned(),
            "/forged/crowded-2.toml: more than 512 rules".to_owned(),
        ]
    );
}

#[test]
fn a_snapshot_of_another_version_or_shape_is_refused() {
    let valid = json!({
        "v": 1,
        "source": "baseline",
        "files": [{"path": "/p/a.toml", "text": ""}, {"path": "/p/b.toml", "problem": "unreadable"}],
        "problems": ["said once"],
    });
    assert_eq!(
        Snapshot::from_json(&valid),
        Some(Snapshot {
            source: Source::Baseline,
            files: vec![
                text_entry("/p/a.toml", String::new()),
                Entry {
                    path: "/p/b.toml".to_owned(),
                    content: Content::Problem("unreadable".to_owned()),
                },
            ],
            problems: vec!["said once".to_owned()],
        })
    );

    let with = |key: &str, value: Value| {
        let mut document = valid.clone();
        document[key] = value;
        document
    };
    let without = |key: &str| {
        let mut document = valid.clone();
        document.as_object_mut().expect("an object").remove(key);
        document
    };
    for (what, document) in [
        ("a later version", with("v", json!(2))),
        ("a version that is text", with("v", json!("1"))),
        ("no version", without("v")),
        ("an unknown source", with("source", json!("overlay"))),
        ("no source", without("source")),
        ("no files", without("files")),
        ("files that are not a list", with("files", json!({}))),
        ("a file with no path", with("files", json!([{"text": ""}]))),
        (
            "a file with neither text nor problem",
            with("files", json!([{"path": "/p"}])),
        ),
        (
            "a file with both text and problem",
            with("files", json!([{"path": "/p", "text": "", "problem": ""}])),
        ),
        (
            "a file whose text is not text",
            with("files", json!([{"path": "/p", "text": 1}])),
        ),
        ("no problems", without("problems")),
        ("a problem that is not text", with("problems", json!([1]))),
        ("a document that is not an object", json!([])),
    ] {
        assert_eq!(Snapshot::from_json(&document), None, "{what}");
    }
}

#[test]
fn the_usage_text_names_the_snapshot_verb() {
    let output = Command::new(BIN).output().expect("run");
    let usage = String::from_utf8(output.stdout).expect("utf-8");
    assert!(usage.contains("\n  snapshot  "), "{usage}");
}
