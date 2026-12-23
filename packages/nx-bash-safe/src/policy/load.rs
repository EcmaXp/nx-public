//! Loading policy, and the trust tiers that make loading it safe.
//!
//! - **Additive only.** An overlay may introduce a command the baseline does
//!   not define. A name collision is rejected rather than merged, because
//!   merging would let an overlay redefine `git` as a reader and neuter the
//!   classifier.
//! - **Monotone.** Dropping any file, row, or field can only produce more
//!   prompts, never fewer. That is what makes "discard what does not parse"
//!   identical to failing closed, and it is why the hook can stay silent about
//!   a malformed overlay instead of refusing to run.
//!
//! There is deliberately **no ambient discovery**: nothing is loaded relative
//! to the project directory, so opening a hostile repository cannot hand it a
//! rule that auto-allows its own commands.

use std::path::{Path, PathBuf};

use serde_json::{Value as Json, json};
use toml::Value;

use crate::flags::FlagTable;
use crate::policy::natives::{NATIVE_MATCHERS, PATH_MATCHERS, VERB_MATCHERS};
use crate::policy::{Kind, Policy, Positional, Rule, VerbSpec};

/// Caps, so a runaway or hostile file cannot turn the hook into a hang.
pub(crate) const MAX_FILES: usize = 16;
pub(crate) const MAX_BYTES: u64 = 256 * 1024;
const MAX_RULES: usize = 512;
const READER_KEYS: [&str; 2] = ["readers", "reader_builtins"];
const POLICY_VERSION: i64 = 1;
const DOCUMENT_KEYS: [&str; 9] = [
    "command",
    "help_flags",
    "plan_mode_block",
    "reader_builtins",
    "readers",
    "safe_assign_vars",
    "sandbox_off_ok",
    "shell_critical_vars",
    "version",
];
const ROW_KEYS: [&str; 2] = ["name", "kind"];

/// Where the list of directories came from. Worth reporting: an unexpected
/// `Baseline` is how "the workspace layer is missing" looks from the outside,
/// and that failure is otherwise indistinguishable from a policy that simply
/// never had those rules.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Manifest,
    #[default]
    Baseline,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::Manifest => "manifest",
            Self::Baseline => "baseline",
        }
    }

    fn named(name: &str) -> Option<Self> {
        [Self::Manifest, Self::Baseline]
            .into_iter()
            .find(|source| source.name() == name)
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub files: Vec<PathBuf>,
    pub rules: usize,
    pub source: Source,
    /// Everything discarded, with a reason. Silent in hook mode, printed by
    /// `validate`, which is the only way to see an overlay typo.
    pub problems: Vec<String>,
}

pub const SNAPSHOT_VERSION: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Text(String),
    Problem(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub content: Content,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub source: Source,
    pub files: Vec<Entry>,
    pub problems: Vec<String>,
}

impl Entry {
    fn to_json(&self) -> Json {
        match &self.content {
            Content::Text(text) => json!({"path": self.path, "text": text}),
            Content::Problem(problem) => json!({"path": self.path, "problem": problem}),
        }
    }

    fn from_json(value: &Json) -> Option<Self> {
        let path = value.get("path")?.as_str()?.to_owned();
        let content = match (value.get("text"), value.get("problem")) {
            (Some(text), None) => Content::Text(text.as_str()?.to_owned()),
            (None, Some(problem)) => Content::Problem(problem.as_str()?.to_owned()),
            _ => return None,
        };
        Some(Self { path, content })
    }
}

impl Snapshot {
    pub fn to_json(&self) -> Json {
        let files: Vec<Json> = self.files.iter().map(Entry::to_json).collect();
        json!({
            "v": SNAPSHOT_VERSION,
            "source": self.source.name(),
            "files": files,
            "problems": self.problems,
        })
    }

    pub fn from_json(document: &Json) -> Option<Self> {
        let is_this_version = document.get("v").and_then(Json::as_u64) == Some(SNAPSHOT_VERSION);
        if !is_this_version {
            return None;
        }
        let source = Source::named(document.get("source")?.as_str()?)?;
        let files = document
            .get("files")?
            .as_array()?
            .iter()
            .map(Entry::from_json)
            .collect::<Option<Vec<_>>>()?;
        let problems = document
            .get("problems")?
            .as_array()?
            .iter()
            .map(|problem| problem.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            source,
            files,
            problems,
        })
    }
}

pub(crate) fn too_many_files(count: usize) -> String {
    format!("{count} policy files, more than {MAX_FILES}; the rest were ignored")
}

pub(crate) fn too_large() -> String {
    format!("larger than {MAX_BYTES} bytes")
}

fn within_byte_cap(text: &str) -> bool {
    u64::try_from(text.len()).is_ok_and(|bytes| bytes <= MAX_BYTES)
}

pub fn assemble(snapshot: &Snapshot) -> (Policy, Report) {
    let mut policy = Policy::empty();
    let mut report = Report {
        source: snapshot.source,
        problems: snapshot.problems.clone(),
        ..Report::default()
    };
    if snapshot.files.len() > MAX_FILES {
        // Truncating in silence would look exactly like a policy that never
        // mentioned those commands, so say it rather than imply it.
        report.problems.push(too_many_files(snapshot.files.len()));
    }
    for entry in snapshot.files.iter().take(MAX_FILES) {
        let text = match &entry.content {
            Content::Text(text) if within_byte_cap(text) => text,
            Content::Text(_) => {
                report
                    .problems
                    .push(format!("{}: {}", entry.path, too_large()));
                continue;
            }
            Content::Problem(problem) => {
                report.problems.push(format!("{}: {problem}", entry.path));
                continue;
            }
        };
        let path = PathBuf::from(&entry.path);
        merge(&mut policy, &mut report, &path, text);
        report.files.push(path);
    }
    report.rules = policy.rules.len();
    (policy, report)
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub fn load(explicit: &[String]) -> (Policy, Report) {
    assemble(&super::collect::collect(explicit))
}

/// Parse one document into the policy, recording whatever it had to discard.
pub fn merge(policy: &mut Policy, report: &mut Report, path: &Path, text: &str) {
    let name = path.display().to_string();
    let document: Value = match toml::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            report.problems.push(format!("{name}: {error}"));
            return;
        }
    };

    match document.get("version") {
        None => {}
        Some(version) if version.as_integer() == Some(POLICY_VERSION) => {}
        Some(version) => {
            report
                .problems
                .push(format!("{name}: unsupported version {version}"));
            return;
        }
    }
    let unknown = keys_outside(&document, |key| DOCUMENT_KEYS.contains(&key));
    if !unknown.is_empty() {
        report
            .problems
            .push(format!("{name}: unknown key {}", unknown.join(", ")));
    }

    for (key, target) in [
        ("readers", &mut policy.readers),
        ("reader_builtins", &mut policy.reader_builtins),
        ("help_flags", &mut policy.help_flags),
        ("plan_mode_block", &mut policy.plan_mode_block),
        ("safe_assign_vars", &mut policy.safe_assign_vars),
        ("shell_critical_vars", &mut policy.shell_critical_vars),
        ("sandbox_off_ok", &mut policy.sandbox_off_ok),
    ] {
        let lists_readers = READER_KEYS.contains(&key);
        if document
            .get(key)
            .is_some_and(|list| !is_list_of_strings(list))
        {
            report
                .problems
                .push(format!("{name}: {key} is not a list of strings"));
        }
        for item in strings(document.get(key)) {
            if lists_readers && policy.rules.iter().any(|rule| rule.name == item) {
                report.problems.push(format!(
                    "{name}: {item} is already defined as a command, not added to {key}"
                ));
                continue;
            }
            if !target.contains(&item) {
                target.push(item);
            }
        }
    }

    let commands = match document.get("command") {
        None => return,
        Some(Value::Array(commands)) => commands,
        Some(_) => {
            report
                .problems
                .push(format!("{name}: command is not a list of tables"));
            return;
        }
    };
    for entry in commands {
        if policy.rules.len() >= MAX_RULES {
            report
                .problems
                .push(format!("{name}: more than {MAX_RULES} rules"));
            return;
        }
        match rule_from(entry) {
            Err(problem) => report.problems.push(format!("{name}: {problem}")),
            Ok(rule) => {
                if policy
                    .rules
                    .iter()
                    .any(|existing| existing.name == rule.name)
                {
                    // Additive only: shadowing a compiled-in command is how an
                    // overlay would turn a flag-validated tool into a reader.
                    report
                        .problems
                        .push(format!("{name}: {} is already defined", rule.name));
                    continue;
                }
                if policy.is_simple_reader(&rule.name) {
                    report
                        .problems
                        .push(format!("{name}: {} is already a reader", rule.name));
                    continue;
                }
                policy.rules.push(rule);
            }
        }
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn is_list_of_strings(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(Value::is_str))
}

fn keys_outside(table: &Value, is_read: impl Fn(&str) -> bool) -> Vec<&str> {
    table
        .as_table()
        .into_iter()
        .flat_map(|table| table.keys())
        .map(String::as_str)
        .filter(|key| !is_read(key))
        .collect()
}

fn keys_read_by(kind: &Kind) -> &'static [&'static str] {
    match kind {
        Kind::Reader => &[],
        Kind::Flags { .. } => &["table", "positionals"],
        Kind::Paths { .. } => &[
            "paths",
            "skip_flags",
            "skip_value_flags",
            "help_tail",
            "help_tail_skip",
            "alias_prefix",
            "matchers",
        ],
        Kind::PathFlags { .. } => &["tables", "help_after_path"],
        Kind::Verbs(_) => &[
            "verbs",
            "verb_position",
            "min_words",
            "max_words",
            "bool_flags",
            "value_flags",
            "help_flags",
            "allow_paths",
            "matchers",
        ],
        Kind::Native { .. } => &["matcher", "table", "tables", "deny", "bool_flags", "paths"],
    }
}

struct Row<'a> {
    name: &'a str,
    entry: &'a Value,
}

impl<'a> Row<'a> {
    fn problem(&self, problem: impl std::fmt::Display) -> String {
        format!("{}: {problem}", self.name)
    }

    fn wrong_type(&self, key: &str, expected: &str) -> String {
        self.problem(format_args!("{key} is not {expected}"))
    }

    fn text(&self, key: &str) -> Result<Option<&'a str>, String> {
        match self.entry.get(key) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(self.wrong_type(key, "a string")),
        }
    }

    fn strings(&self, key: &str) -> Result<Vec<String>, String> {
        match self.entry.get(key) {
            Some(list) if !is_list_of_strings(list) => {
                Err(self.wrong_type(key, "a list of strings"))
            }
            list => Ok(strings(list)),
        }
    }

    fn words(&self, key: &str) -> Result<Vec<Vec<String>>, String> {
        Ok(self
            .strings(key)?
            .into_iter()
            .map(|path| path.split_whitespace().map(str::to_owned).collect())
            .filter(|path: &Vec<String>| !path.is_empty())
            .collect())
    }

    fn boolean(&self, key: &str) -> Result<bool, String> {
        match self.entry.get(key) {
            None => Ok(false),
            Some(Value::Boolean(value)) => Ok(*value),
            Some(_) => Err(self.wrong_type(key, "a boolean")),
        }
    }

    fn count(&self, key: &str) -> Result<usize, String> {
        let Some(value) = self.entry.get(key) else {
            return Ok(0);
        };
        value
            .as_integer()
            .and_then(|value| u64::try_from(value).ok())
            .map(|value| usize::try_from(value).unwrap_or(usize::MAX))
            .ok_or_else(|| self.wrong_type(key, "a non-negative integer"))
    }

    fn flag_table(&self) -> Result<FlagTable, String> {
        let spec = self.text("table")?.unwrap_or("");
        FlagTable::try_parse(spec).map_err(|problem| self.problem(problem))
    }

    fn flag_tables(&self) -> Result<Vec<(Vec<String>, FlagTable)>, String> {
        let Some(value) = self.entry.get("tables") else {
            return Ok(Vec::new());
        };
        let not_a_table_of_strings = || self.wrong_type("tables", "a table of strings");
        let mut tables = Vec::new();
        for (key, spec) in value.as_table().ok_or_else(not_a_table_of_strings)? {
            let spec = spec.as_str().ok_or_else(not_a_table_of_strings)?;
            let table = FlagTable::try_parse(spec).map_err(|problem| self.problem(problem))?;
            let path: Vec<String> = key.split_whitespace().map(str::to_owned).collect();
            if !path.is_empty() {
                tables.push((path, table));
            }
        }
        Ok(tables)
    }

    fn matchers(&self, compiled: &[&str]) -> Result<Vec<String>, String> {
        let matchers = self.strings("matchers")?;
        match matchers
            .iter()
            .find(|matcher| !compiled.contains(&matcher.as_str()))
        {
            Some(unknown) => Err(self.problem(format_args!("unknown matcher {unknown}"))),
            None => Ok(matchers),
        }
    }
}

fn rule_from(entry: &Value) -> Result<Rule, String> {
    let name = entry
        .get("name")
        .and_then(Value::as_str)
        .ok_or("a command has no name")?
        .to_owned();
    let kind_name = entry
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{name} has no kind"))?;
    let row = Row { name: &name, entry };

    let kind = match kind_name {
        "reader" => Kind::Reader,
        "flags" => Kind::Flags {
            table: row.flag_table()?,
            positionals: match row.text("positionals")? {
                None | Some("any") => Positional::Any,
                Some("plus_prefixed") => Positional::PlusPrefixed,
                Some("at_least_one") => Positional::AtLeastOne,
                Some(other) => return Err(format!("{name}: unknown positionals {other}")),
            },
        },
        "paths" => Kind::Paths {
            paths: row.words("paths")?,
            skip_flags: row.boolean("skip_flags")?,
            skip_value_flags: row.strings("skip_value_flags")?,
            help_tail: row.boolean("help_tail")?,
            help_tail_skip: row.words("help_tail_skip")?,
            alias_prefix: row.text("alias_prefix")?.map(str::to_owned),
            matchers: row.matchers(&PATH_MATCHERS)?,
        },
        "path_flags" => Kind::PathFlags {
            tables: row.flag_tables()?,
            help_after_path: row.boolean("help_after_path")?,
        },
        "verbs" => Kind::Verbs(VerbSpec {
            verbs: row.strings("verbs")?,
            trailing: match row.text("verb_position")? {
                None | Some("any") => false,
                Some("trailing") => true,
                Some(other) => return Err(format!("{name}: unknown verb_position {other}")),
            },
            min_words: row.count("min_words")?,
            max_words: row.count("max_words")?,
            bool_flags: row.strings("bool_flags")?,
            value_flags: row.strings("value_flags")?,
            help_flags: row.boolean("help_flags")?,
            allow_paths: row.strings("allow_paths")?,
            matchers: row.matchers(&VERB_MATCHERS)?,
        }),
        "native" => {
            let matcher = row
                .text("matcher")?
                .ok_or_else(|| format!("{name} is native with no matcher"))?;
            if !NATIVE_MATCHERS.contains(&matcher) {
                return Err(format!("{name}: unknown matcher {matcher}"));
            }
            Kind::Native {
                matcher: matcher.to_owned(),
                table: row.flag_table()?,
                tables: row.flag_tables()?,
                deny: row.strings("deny")?,
                bool_flags: row.strings("bool_flags")?,
                paths: row.strings("paths")?,
            }
        }
        other => return Err(format!("{name}: unknown kind {other}")),
    };
    let unknown = keys_outside(entry, |key| {
        ROW_KEYS.contains(&key) || keys_read_by(&kind).contains(&key)
    });
    if !unknown.is_empty() {
        return Err(format!("{name}: unknown key {}", unknown.join(", ")));
    }
    Ok(Rule { name, kind })
}
