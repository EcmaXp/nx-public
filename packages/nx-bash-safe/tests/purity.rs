use std::path::Path;

const SRC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
const AMBIENT_READER: &str = "env.rs";
const WASM_ENTRY: &str = "wasm.rs";
const HOOK_PATH: &[&str] = &[
    "lib.rs",
    "hook.rs",
    "parse.rs",
    "pattern.rs",
    "flags.rs",
    "prompt.rs",
    "policy/mod.rs",
    "policy/load.rs",
    "policy/natives.rs",
    "replay.rs",
    "wasm.rs",
    "wasm/shim.rs",
];
const NATIVE_ONLY: &[&str] = &[
    "main.rs",
    "audit.rs",
    "explain.rs",
    "stdout.rs",
    "validate.rs",
    "policy/collect.rs",
];
const NATIVE_ONLY_DECLARATIONS: &[(&str, &str)] = &[
    ("lib.rs", "pub mod audit;"),
    ("lib.rs", "pub mod explain;"),
    ("lib.rs", "pub mod stdout;"),
    ("lib.rs", "pub mod validate;"),
    ("policy/mod.rs", "pub mod collect;"),
    (
        "policy/load.rs",
        "pub fn load(explicit: &[String]) -> (Policy, Report) {",
    ),
    ("hook.rs", "pub fn run(policy: &Policy) -> Option<()> {"),
    ("replay.rs", "pub use native::{dump_segments, replay};"),
];
const AMBIENT_MODULES: &[&str] = &["env", "fs", "process", "net", "time", "thread"];
const NATIVE_GATE: &str = r#"#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]"#;
const NATIVE_BLOCK_OPENING: &str = "mod native {";
const BLOCK_CLOSING: &str = "}";
const GROUPED_STD_IMPORT: &str = "std::{";

fn source(name: &str) -> String {
    let path = Path::new(SRC).join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn every_source_file(dir: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("read src") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            every_source_file(&path, found);
        } else {
            let relative = path.strip_prefix(SRC).expect("under src");
            found.push(relative.to_string_lossy().into_owned());
        }
    }
}

fn code_lines(text: &str) -> Vec<(usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line))
        .filter(|(_, line)| !line.trim_start().starts_with("//"))
        .collect()
}

fn outside_the_native_block<'a>(name: &str, lines: &[(usize, &'a str)]) -> Vec<(usize, &'a str)> {
    let mut kept = Vec::new();
    let mut inside = false;
    for (position, (number, line)) in lines.iter().enumerate() {
        if inside {
            inside = *line != BLOCK_CLOSING;
            continue;
        }
        if *line == NATIVE_BLOCK_OPENING {
            let gated = position > 0 && lines[position - 1].1 == NATIVE_GATE;
            assert!(
                gated,
                "{name}:{number}: a native block must sit right under the native gate"
            );
            inside = true;
            continue;
        }
        kept.push((*number, *line));
    }
    assert!(!inside, "{name}: the native block never closes");
    kept
}

fn is_identifier_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

fn names_module(line: &str, module: &str) -> bool {
    let path = format!("std::{module}");
    line.match_indices(&path).any(|(start, _)| {
        !line[start + path.len()..]
            .chars()
            .next()
            .is_some_and(is_identifier_character)
    })
}

fn ambient_module_named_by(line: &str) -> Option<&'static str> {
    AMBIENT_MODULES
        .iter()
        .copied()
        .find(|module| names_module(line, module))
}

#[test]
fn only_env_rs_reads_ambient_state_on_the_hook_path() {
    let mut offences = Vec::new();
    for name in HOOK_PATH {
        let text = source(name);
        for (number, line) in outside_the_native_block(name, &code_lines(&text)) {
            if let Some(module) = ambient_module_named_by(line) {
                offences.push(format!("{name}:{number}: std::{module}: {}", line.trim()));
            }
            if line.contains(GROUPED_STD_IMPORT) {
                offences.push(format!(
                    "{name}:{number}: a grouped std import hides what it reads: {}",
                    line.trim()
                ));
            }
        }
    }
    assert!(
        offences.is_empty(),
        "the hook path reads ambient state outside {AMBIENT_READER}:\n  {}",
        offences.join("\n  ")
    );
}

#[test]
fn the_check_itself_still_recognizes_an_ambient_read() {
    assert_eq!(
        ambient_module_named_by("let home = std::env::var(\"HOME\");"),
        Some("env")
    );
    assert_eq!(ambient_module_named_by("use std::fs;"), Some("fs"));
    assert_eq!(ambient_module_named_by("std::thread_local! {"), None);
    assert_eq!(ambient_module_named_by("use std::path::Path;"), None);
    let reader = source(AMBIENT_READER);
    assert!(
        code_lines(&reader)
            .iter()
            .any(|(_, line)| ambient_module_named_by(line).is_some()),
        "{AMBIENT_READER} is where the ambient reads live"
    );
}

#[test]
fn every_source_file_is_on_the_hook_path_or_native_only() {
    let mut found = Vec::new();
    every_source_file(Path::new(SRC), &mut found);
    found.sort();
    let mut classified: Vec<String> = HOOK_PATH
        .iter()
        .chain(NATIVE_ONLY)
        .chain(&[AMBIENT_READER])
        .map(|name| (*name).to_owned())
        .collect();
    classified.sort();
    assert_eq!(found, classified);
}

#[test]
fn native_only_items_are_gated_out_of_the_wasm_build() {
    for (name, declaration) in NATIVE_ONLY_DECLARATIONS {
        let text = source(name);
        let lines: Vec<&str> = text.lines().collect();
        let position = lines
            .iter()
            .position(|line| line == declaration)
            .unwrap_or_else(|| panic!("{name}: no line {declaration:?}"));
        assert!(
            position > 0 && lines[position - 1] == NATIVE_GATE,
            "{name}: {declaration:?} must sit right under the native gate"
        );
    }
}

#[test]
fn only_the_wasm_load_op_injects_facts() {
    let mut found = Vec::new();
    every_source_file(Path::new(SRC), &mut found);
    for name in found {
        let text = source(&name);
        let injects = code_lines(&text)
            .iter()
            .any(|(_, line)| line.contains("inject("));
        let may_inject = name == AMBIENT_READER || name == WASM_ENTRY;
        assert!(
            !injects || may_inject,
            "{name} injects facts, which only the wasm load op may do"
        );
    }
    assert!(source(WASM_ENTRY).contains("env::inject(facts);"));
}
