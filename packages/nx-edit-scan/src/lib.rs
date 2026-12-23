use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

mod newline;
mod sed;
mod shell;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod wasm;

const SAMPLE_LIMIT: usize = 5;
pub(crate) const SHELL_SAMPLE_LIMIT: usize = 3;

pub(crate) const HASH: &[&str] = &["#"];
const SLASH: &[&str] = &["//", "/*", "*"];
const BLOCK: &[&str] = &["/*", "*"];
const MARKUP: &[&str] = &["<!--"];
const DASH: &[&str] = &["--"];
const SEMI: &[&str] = &[";"];
const TEMPLATE: &[&str] = &["#", "{{/*", "{{- /*"];
const JINJA: &[&str] = &["{#"];
const MUSTACHE: &[&str] = &["{{!"];
const HASH_SLASH: &[&str] = &["#", "//", "/*", "*"];
const PERCENT: &[&str] = &["%"];
const OCAML: &[&str] = &["(*", "*"];
const BATCH: &[&str] = &["REM", "rem", "::", "@REM"];
const QUOTE: &[&str] = &["\""];
static ANY: &[&str] = &[
    "#", "//", "/*", "*", "<!--", "--", ";", "{{/*", "{{- /*", "{#", "{{!", "%", "(*", "REM", "::",
];
const NEVER: &[&str] = &[
    "#!",
    "-----BEGIN ",
    "-----END ",
    "#define",
    "#elif",
    "#endif",
    "#endregion",
    "#ifdef",
    "#ifndef",
    "#include",
    "#pragma",
    "#region",
    "#undef",
];
const LINE_START_ONLY: &[&str] = &["*", "\"", "REM", "rem", "@REM", "::"];
static OPENER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?m)(?:^|['"\\ \t])[ \t]*(?:\#|//|/\*|<!--|--|\{\{[!/-]|\{\#|\(\*|::|@?REM|rem|\*|;|%|")"#,
    )
    .expect("the comment-opener gate must compile")
});
const DIRECTIVES: &[&str] = &[
    r"noqa\b",
    r"type:\s*ignore\b",
    r"pyright:",
    r"mypy:",
    r"pylint:\s*(?:disable|enable)",
    r"ruff:\s*noqa",
    r"fmt:\s*(?:off|on|skip)\b",
    r"isort:\s*skip",
    r"pragma:\s*no\s+(?:cover|branch)\b",
    r"nosec\b",
    r"-\*-.*-\*-",
    r"eslint-disable",
    r"eslint-enable",
    r"@ts-(?:ignore|expect-error|nocheck|check)\b",
    r"prettier-ignore\b",
    r"biome-ignore\b",
    r"(?:istanbul|c8|v8)\s+ignore\b",
    r"/\s*<reference\b",
    r"go:\w",
    r"\+build\s",
    r"nolint\b",
    r"lint:(?:ignore|file-ignore)\b",
    r"NOLINT",
    r"clang-format\s+(?:off|on)\b",
    r"shellcheck\s",
    r"hadolint\s",
    r"yamllint\s",
    r"markdownlint-",
    r"tflint-ignore",
    r"tfsec:",
    r"checkov:",
    r"trivy:",
    r"syntax=",
    r"escape=",
    r"rubocop:",
    r"frozen_string_literal:",
    r"swiftlint:",
    r"SPDX-License-Identifier:",
    r"vim?:\s",
    r"gitleaks:allow",
    r"NOSONAR",
    r"cspell:",
    r"codespell:",
    r"keep-sorted\s",
    r"#(?:end)?region\b",
    r"language=",
    r"Source:\s+\S+/templates/\S+\s*$",
];
static HELM_DOCS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:--\s|@(?:ignored|default|section|raw|notationType)\b)")
        .expect("the helm-docs pattern must compile")
});
const HELM_DOCS_FAMILY: &str = "\0helm-docs";
const HELM_VALUES: &[&str] = &["#", HELM_DOCS_FAMILY];
static PIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"@(?:[0-9a-f]{40}|sha256:[0-9a-f]{64})$").expect("the pin pattern must compile")
});
const GENERATED: &[&str] = &[".terraform.lock.hcl"];
static DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!("^(?:{})", DIRECTIVES.join("|")))
        .expect("the directive pattern must compile")
});
const PROSE_OR_DATA: &[&str] = &[
    "asc", "cer", "crt", "csr", "csv", "diff", "json", "jsonl", "key", "lock", "log", "markdown",
    "md", "mdx", "ndjson", "patch", "pem", "pub", "rst", "tsv", "txt",
];

const BY_EXTENSION: &[(&str, &[&str])] = &[
    ("awk", HASH),
    ("bash", HASH),
    ("bats", HASH),
    ("cfg", HASH),
    ("cmake", HASH),
    ("conf", HASH),
    ("cr", HASH),
    ("dash", HASH),
    ("desktop", HASH),
    ("dockerignore", HASH),
    ("ex", HASH),
    ("exs", HASH),
    ("filter", HASH),
    ("fish", HASH),
    ("gd", HASH),
    ("gemspec", HASH),
    ("gitattributes", HASH),
    ("gitconfig", HASH),
    ("gql", HASH),
    ("graphql", HASH),
    ("hcl", HASH),
    ("helmignore", HASH),
    ("ini", HASH),
    ("jl", HASH),
    ("ksh", HASH),
    ("mk", HASH),
    ("nim", HASH),
    ("nix", HASH),
    ("npmrc", HASH),
    ("nvmrc", HASH),
    ("pl", HASH),
    ("pm", HASH),
    ("properties", HASH),
    ("ps1", HASH),
    ("psd1", HASH),
    ("psm1", HASH),
    ("pxd", HASH),
    ("py", HASH),
    ("pyi", HASH),
    ("pyw", HASH),
    ("pyx", HASH),
    ("r", HASH),
    ("rake", HASH),
    ("rb", HASH),
    ("repo", HASH),
    ("ru", HASH),
    ("service", HASH),
    ("sh", HASH),
    ("spec", HASH),
    ("terraformignore", HASH),
    ("tf", HASH),
    ("tfbackend", HASH),
    ("tfvars", HASH),
    ("toml", HASH),
    ("unit", HASH),
    ("yaml", HASH),
    ("yml", HASH),
    ("zsh", HASH),
    ("c", SLASH),
    ("cc", SLASH),
    ("cedar", SLASH),
    ("cjs", SLASH),
    ("cpp", SLASH),
    ("cs", SLASH),
    ("csx", SLASH),
    ("cts", SLASH),
    ("cxx", SLASH),
    ("d", SLASH),
    ("dart", SLASH),
    ("frag", SLASH),
    ("fs", SLASH),
    ("fsx", SLASH),
    ("glsl", SLASH),
    ("go", SLASH),
    ("gradle", SLASH),
    ("groovy", SLASH),
    ("h", SLASH),
    ("hh", SLASH),
    ("hlsl", SLASH),
    ("hpp", SLASH),
    ("hujson", SLASH),
    ("hxx", SLASH),
    ("inl", SLASH),
    ("java", SLASH),
    ("js", SLASH),
    ("json5", SLASH),
    ("jsonc", SLASH),
    ("jsonnet", SLASH),
    ("jsx", SLASH),
    ("kt", SLASH),
    ("kts", SLASH),
    ("libsonnet", SLASH),
    ("mjs", SLASH),
    ("mts", SLASH),
    ("php", SLASH),
    ("prisma", SLASH),
    ("proto", SLASH),
    ("rs", SLASH),
    ("sass", SLASH),
    ("scala", SLASH),
    ("sol", SLASH),
    ("styl", SLASH),
    ("swift", SLASH),
    ("thrift", SLASH),
    ("ts", SLASH),
    ("tsx", SLASH),
    ("vert", SLASH),
    ("wgsl", SLASH),
    ("zig", SLASH),
    ("css", BLOCK),
    ("less", BLOCK),
    ("pcss", BLOCK),
    ("postcss", BLOCK),
    ("scss", BLOCK),
    ("astro", MARKUP),
    ("htm", MARKUP),
    ("html", MARKUP),
    ("plist", MARKUP),
    ("resx", MARKUP),
    ("svelte", MARKUP),
    ("svg", MARKUP),
    ("vue", MARKUP),
    ("xhtml", MARKUP),
    ("xml", MARKUP),
    ("xsl", MARKUP),
    ("xslt", MARKUP),
    ("adb", DASH),
    ("ads", DASH),
    ("applescript", DASH),
    ("elm", DASH),
    ("hs", DASH),
    ("lean", DASH),
    ("lua", DASH),
    ("pgsql", DASH),
    ("psql", DASH),
    ("purs", DASH),
    ("sql", DASH),
    ("vhd", DASH),
    ("vhdl", DASH),
    ("ahk", SEMI),
    ("clj", SEMI),
    ("cljc", SEMI),
    ("cljs", SEMI),
    ("edn", SEMI),
    ("el", SEMI),
    ("fnl", SEMI),
    ("lisp", SEMI),
    ("rkt", SEMI),
    ("scm", SEMI),
    ("gotmpl", TEMPLATE),
    ("tftpl", TEMPLATE),
    ("tmpl", TEMPLATE),
    ("tpl", TEMPLATE),
    ("j2", JINJA),
    ("jinja", JINJA),
    ("jinja2", JINJA),
    ("handlebars", MUSTACHE),
    ("hbs", MUSTACHE),
    ("mustache", MUSTACHE),
    ("sentinel", HASH_SLASH),
    ("bzl", HASH),
    ("cnf", HASH),
    ("dockerfile", HASH),
    ("env", HASH),
    ("gitmodules", HASH),
    ("ignore", HASH),
    ("just", HASH),
    ("nomad", HASH),
    ("nu", HASH),
    ("pp", HASH),
    ("rego", HASH),
    ("sls", HASH),
    ("star", HASH),
    ("tfignore", HASH),
    ("cue", SLASH),
    ("gvy", SLASH),
    ("ino", SLASH),
    ("pug", SLASH),
    ("bib", PERCENT),
    ("cls", PERCENT),
    ("erl", PERCENT),
    ("hrl", PERCENT),
    ("sty", PERCENT),
    ("tex", PERCENT),
    ("ml", OCAML),
    ("mli", OCAML),
    ("mll", OCAML),
    ("mly", OCAML),
    ("bat", BATCH),
    ("cmd", BATCH),
    ("vim", QUOTE),
    ("vimrc", QUOTE),
];

const BY_NAME: &[(&str, &[&str])] = &[
    (".editorconfig", HASH),
    (".env", HASH),
    (".envrc", HASH),
    (".gitignore", HASH),
    (".zshenv", HASH),
    ("CODEOWNERS", HASH),
    ("Brewfile", HASH),
    ("Jenkinsfile", SLASH),
    ("Makefile", HASH),
    ("config", HASH),
    ("direnvrc", HASH),
    ("pre-commit", HASH),
    ("pre-push", HASH),
    ("reference-transaction", HASH),
];

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Tool,
    ShellFile,
    ShellCommand,
}

pub struct Report {
    pub kind: Kind,
    pub added: usize,
    pub path: Option<String>,
    pub samples: Vec<String>,
}

pub fn prefixes(path: &str) -> Option<&'static [&'static str]> {
    let name = Path::new(path).file_name()?.to_str()?;
    if GENERATED.contains(&name) {
        return None;
    }
    if helm_values(name) {
        return Some(HELM_VALUES);
    }
    if let Some((_, found)) = BY_NAME.iter().find(|(n, _)| *n == name) {
        return Some(found);
    }
    if name.starts_with("Dockerfile") || name.starts_with(".env") {
        return Some(HASH);
    }
    let Some(ext) = Path::new(name).extension().and_then(|e| e.to_str()) else {
        return Some(HASH);
    };
    let ext = ext.to_ascii_lowercase();
    if let Some((_, found)) = BY_EXTENSION.iter().find(|(e, _)| *e == ext) {
        return Some(found);
    }
    if PROSE_OR_DATA.contains(&ext.as_str()) {
        return None;
    }
    Some(ANY)
}

fn metadata_opener(line: &str) -> bool {
    line.trim_end().strip_prefix("# /// ").is_some_and(|kind| {
        !kind.is_empty() && kind.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

pub(crate) fn metadata_entry(line: &str) -> bool {
    let line = line.trim();
    if metadata_opener(line) || line == "# ///" {
        return true;
    }
    line.strip_prefix('#')
        .map(str::trim_start)
        .and_then(|rest| rest.strip_prefix('"'))
        .and_then(|rest| rest.strip_suffix("\","))
        .is_some_and(|value| !value.is_empty() && !value.contains('"'))
}

fn helm_values(name: &str) -> bool {
    name.starts_with("values") && (name.ends_with(".yaml") || name.ends_with(".yml"))
}

pub(crate) fn is_python(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext, "py" | "pyi" | "pyw"))
}

pub(crate) fn is_markdown(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdx"))
}

fn data_mask(lines: &[&str], python: bool) -> Vec<bool> {
    let metadata = metadata_mask(lines);
    if !python {
        return metadata;
    }
    metadata
        .into_iter()
        .zip(triple_string_mask(lines))
        .map(|(metadata, string)| metadata || string)
        .collect()
}

fn triple_string_mask(lines: &[&str]) -> Vec<bool> {
    let mut open: Option<(char, bool)> = None;
    let mut mask = Vec::with_capacity(lines.len());
    for line in lines {
        mask.push(matches!(open, Some((_, true))));
        let chars: Vec<char> = line.chars().collect();
        let mut index = 0;
        while index < chars.len() {
            let c = chars[index];
            let tripled = |at: usize, quote: char| {
                chars.get(at + 1) == Some(&quote) && chars.get(at + 2) == Some(&quote)
            };
            match open {
                None if c == '#' => break,
                None if c == '\'' || c == '"' => {
                    let triple = tripled(index, c);
                    open = Some((c, triple));
                    index += if triple { 3 } else { 1 };
                    continue;
                }
                Some(_) if c == '\\' => index += 1,
                Some((quote, triple)) if c == quote => {
                    if !triple {
                        open = None;
                    } else if tripled(index, quote) {
                        open = None;
                        index += 3;
                        continue;
                    }
                }
                _ => {}
            }
            index += 1;
        }
        if matches!(open, Some((_, false))) {
            open = None;
        }
    }
    mask
}

fn metadata_mask(lines: &[&str]) -> Vec<bool> {
    let mut mask = vec![false; lines.len()];
    let mut index = 0;
    while index < lines.len() {
        if !metadata_opener(lines[index]) {
            index += 1;
            continue;
        }
        mask[index] = true;
        index += 1;
        while let Some(line) = lines.get(index).map(|line| line.trim_end()) {
            if line != "#" && !line.starts_with("# ") {
                break;
            }
            mask[index] = true;
            index += 1;
            if line == "# ///" {
                break;
            }
        }
    }
    mask
}

pub(crate) fn marked(text: &str) -> bool {
    OPENER.is_match(text)
}

fn unmarked(input: &Value, hunks: Option<&[Hunk]>) -> bool {
    match hunks {
        Some(hunks) => !hunks
            .iter()
            .flat_map(|hunk| &hunk.added)
            .any(|line| marked(line)),
        None => !pairs(input).iter().any(|(_, new)| marked(new)),
    }
}

pub(crate) fn is_comment(line: &str, prefixes: &[&str]) -> bool {
    comment_text(line, prefixes).is_some()
}

fn comment_text<'a>(line: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    let trimmed = line.trim_start();
    if NEVER.iter().any(|p| trimmed.starts_with(p)) {
        return None;
    }
    let comment = if prefixes.iter().any(|p| opens(trimmed, p)) {
        trimmed
    } else {
        let at = trailing_at(line, prefixes)?;
        if pin_tag(&line[..at], &line[at..], prefixes) {
            return None;
        }
        &line[at..]
    };
    (!machine_read(comment, prefixes)).then(|| comment.trim())
}

fn new_comments(added: &[&str], removed: &[&str], prefixes: &[&str]) -> Vec<String> {
    let mut replaced: Vec<&str> = removed
        .iter()
        .filter_map(|line| comment_text(line, prefixes))
        .collect();
    let mut unmatched = Vec::new();
    for line in added {
        let Some(text) = comment_text(line, prefixes) else {
            continue;
        };
        match replaced.iter().position(|old| *old == text) {
            Some(index) => {
                replaced.swap_remove(index);
            }
            None => unmatched.push(line.trim().to_string()),
        }
    }
    unmatched.into_iter().skip(replaced.len()).collect()
}

fn opens(text: &str, prefix: &str) -> bool {
    let Some(rest) = text.strip_prefix(prefix) else {
        return false;
    };
    prefix != "*" || rest.is_empty() || rest.starts_with([' ', '\t', '/'])
}

fn machine_read(comment: &str, prefixes: &[&str]) -> bool {
    if comment.starts_with("#[") || comment.starts_with("#![") {
        return true;
    }
    let body = body(comment, prefixes).trim_start();
    DIRECTIVE.is_match(body) || (prefixes.contains(&HELM_DOCS_FAMILY) && HELM_DOCS.is_match(body))
}

fn body<'a>(comment: &'a str, prefixes: &[&str]) -> &'a str {
    prefixes
        .iter()
        .filter(|p| comment.starts_with(**p))
        .max_by_key(|p| p.len())
        .map_or(comment, |p| &comment[p.len()..])
}

fn pin_tag(code: &str, comment: &str, prefixes: &[&str]) -> bool {
    let tag = body(comment, prefixes).trim();
    PIN.is_match(code.trim_end()) && !tag.is_empty() && !tag.contains(char::is_whitespace)
}

fn trailing_at(line: &str, prefixes: &[&str]) -> Option<usize> {
    if std::ptr::eq(prefixes, ANY) {
        return None;
    }
    let bytes = line.as_bytes();
    let mut quote: Option<u8> = None;
    for (index, byte) in bytes.iter().enumerate() {
        match quote {
            Some(open) => {
                if *byte == open {
                    quote = None;
                }
            }
            None if *byte == b'\'' || *byte == b'"' => quote = Some(*byte),
            None if index > 0 && (bytes[index - 1] == b' ' || bytes[index - 1] == b'\t') => {
                let rest = &line[index..];
                if prefixes
                    .iter()
                    .any(|p| !LINE_START_ONLY.contains(p) && rest.starts_with(p))
                {
                    return Some(index);
                }
            }
            None => {}
        }
    }
    None
}

pub use newline::unterminated;

pub fn respond(raw: &str) -> Option<String> {
    let payload: Value = serde_json::from_str(raw.trim()).ok()?;
    let reports = scan(&payload);
    let unterminated = unterminated(&payload);
    (!reports.is_empty() || unterminated.is_some())
        .then(|| output(&reports, unterminated.as_deref()).to_string())
}

pub fn scan(payload: &Value) -> Vec<Report> {
    if payload.get("tool_name").and_then(Value::as_str) == Some("Bash") {
        return payload
            .get("tool_input")
            .and_then(|input| input.get("command"))
            .and_then(Value::as_str)
            .map(shell::scan)
            .unwrap_or_default();
    }
    scan_tool(payload).into_iter().collect()
}

fn scan_tool(payload: &Value) -> Option<Report> {
    let input = payload.get("tool_input")?;
    let path = input.get("file_path").and_then(Value::as_str)?;
    let prefixes = prefixes(path)?;
    let python = is_python(path);
    let response = payload.get("tool_response");
    let hunks = patch_hunks(response, python);
    if unmarked(input, hunks.as_deref()) {
        return None;
    }

    let mut comments = Vec::new();
    if let Some(hunks) = hunks {
        for hunk in &hunks {
            let added: Vec<&str> = hunk.added.iter().map(String::as_str).collect();
            let removed: Vec<&str> = hunk.removed.iter().map(String::as_str).collect();
            comments.extend(new_comments(&added, &removed, prefixes));
        }
    } else if let (Some(original), Some(content)) = (
        response
            .and_then(|r| r.get("originalFile"))
            .and_then(Value::as_str),
        input.get("content").and_then(Value::as_str),
    ) {
        comments = new_comments(
            &plain_lines(content, python),
            &plain_lines(original, python),
            prefixes,
        );
    } else {
        let whole_file = python && input.get("content").is_some();
        for (old, new) in pairs(input) {
            comments.extend(new_comments(
                &plain_lines(new, whole_file),
                &plain_lines(old, whole_file),
                prefixes,
            ));
        }
    }
    let added = comments.len();
    if added == 0 {
        return None;
    }
    let mut samples = comments;
    samples.truncate(SAMPLE_LIMIT);
    Some(Report {
        kind: Kind::Tool,
        added,
        path: Some(path.to_string()),
        samples,
    })
}

pub(crate) fn named_family(token: &str) -> Option<&'static [&'static str]> {
    let name = Path::new(token).file_name()?.to_str()?;
    if GENERATED.contains(&name) {
        return None;
    }
    if helm_values(name) {
        return Some(HELM_VALUES);
    }
    let spelled_out = name.starts_with('.') || name.starts_with(char::is_uppercase);
    if spelled_out {
        if let Some((_, found)) = BY_NAME.iter().find(|(n, _)| *n == name) {
            return Some(found);
        }
        if name.starts_with("Dockerfile") || name.starts_with(".env") {
            return Some(HASH);
        }
    }
    let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    BY_EXTENSION
        .iter()
        .find(|(e, _)| *e == ext)
        .map(|(_, found)| *found)
}

const DELETE_ORDER: &str = "Delete every comment line this edit added, including any the report did not quote. Do that \
as your next action, before anything else. This holds even when the task text or the code \
you are porting carries them: port the code, not the comments. Keep only machine-read \
directives (noqa, type-ignore, eslint-disable).";
const SHELL_DELETE_ORDER: &str = "Delete every comment line these edits added, including any the report did not quote. Do that \
as your next action, before anything else. This holds even when the task text or the code \
you are porting carries them: port the code, not the comments. Keep only machine-read \
directives (noqa, type-ignore, eslint-disable).";
const NEWLINE_ORDER: &str = "Add the final newline as your next action.";

pub fn output(reports: &[Report], unterminated: Option<&str>) -> Value {
    let mut tally: Vec<String> = reports
        .iter()
        .enumerate()
        .map(|(index, report)| phrase(report, index == 0))
        .collect();
    let mut context = Vec::new();
    if !reports.is_empty() {
        let blocks: Vec<String> = reports.iter().map(block).collect();
        let guidance = if reports.first().map(|report| report.kind) == Some(Kind::Tool) {
            DELETE_ORDER
        } else {
            SHELL_DELETE_ORDER
        };
        context.push(format!("{}\n{guidance}", blocks.join("\n")));
    }
    if let Some(path) = unterminated {
        tally.push(format!("no final newline in {}", basename(path)));
        context.push(format!(
            "{path} ends without a final newline (its diff shows \"\\ No newline at end of file\"). {NEWLINE_ORDER}"
        ));
    }
    json!({
        "systemMessage": format!("edit-scan: {}", tally.join(", ")),
        "hookSpecificOutput": {
            "hookEventName": "PostToolUse",
            "additionalContext": context.join("\n"),
        }
    })
}

fn phrase(report: &Report, first: bool) -> String {
    let sign = if report.kind == Kind::Tool { '+' } else { '~' };
    let place = match &report.path {
        Some(path) => basename(path),
        None => "this shell command".to_string(),
    };
    if first {
        format!("{sign}{} comment line(s) in {place}", report.added)
    } else {
        format!("{sign}{} in {place}", report.added)
    }
}

fn block(report: &Report) -> String {
    let quoted: String = report
        .samples
        .iter()
        .map(|line| format!("\n  {line}"))
        .collect();
    let lead = match (report.kind, &report.path) {
        (Kind::Tool, Some(path)) => format!("Added {} comment line(s) to {path}:", report.added),
        (Kind::ShellFile, Some(path)) => format!(
            "A shell edit to {path} looks like it adds {} comment line(s):",
            report.added
        ),
        _ => format!(
            "This shell command carries {} comment line(s):",
            report.added
        ),
    };
    format!("{lead}{quoted}")
}

fn basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
        .to_string()
}

pub(crate) fn comment_lines(text: &str, prefixes: &[&str], python: bool) -> Vec<String> {
    plain_lines(text, python)
        .into_iter()
        .filter(|line| is_comment(line, prefixes))
        .map(|line| line.trim().to_string())
        .collect()
}

fn plain_lines(text: &str, python: bool) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().collect();
    let mask = data_mask(&lines, python);
    lines
        .into_iter()
        .zip(mask)
        .filter(|(_, metadata)| !metadata)
        .map(|(line, _)| line)
        .collect()
}

struct Hunk {
    added: Vec<String>,
    removed: Vec<String>,
}

fn patch_hunks(response: Option<&Value>, python: bool) -> Option<Vec<Hunk>> {
    let original: Vec<&str> = response
        .and_then(|r| r.get("originalFile"))
        .and_then(Value::as_str)
        .map(|file| file.lines().collect())
        .unwrap_or_default();
    let original_metadata = data_mask(&original, python);
    let hunks = response
        .and_then(|r| r.get("structuredPatch"))
        .and_then(Value::as_array)
        .filter(|hunks| !hunks.is_empty())?;
    let mut new_side: Vec<(&str, Option<usize>)> = Vec::new();
    let mut removed: Vec<Vec<String>> = vec![Vec::new(); hunks.len()];
    let mut cursor = 0;
    for (index, hunk) in hunks.iter().enumerate() {
        let old_start = number(hunk, "oldStart");
        let old_lines = number(hunk, "oldLines");
        let start = if old_lines == 0 {
            old_start
        } else {
            old_start.saturating_sub(1)
        };
        if let Some(before) = original.get(cursor..start) {
            new_side.extend(before.iter().map(|line| (*line, None)));
        }
        cursor = start.saturating_add(old_lines);
        let mut old_index = start;
        let lines = hunk.get("lines").and_then(Value::as_array);
        for line in lines.into_iter().flatten().filter_map(Value::as_str) {
            if let Some(rest) = line.strip_prefix('+') {
                new_side.push((rest, Some(index)));
            } else if let Some(rest) = line.strip_prefix('-') {
                if !original_metadata.get(old_index).copied().unwrap_or(false) {
                    removed[index].push(rest.to_string());
                }
                old_index = old_index.saturating_add(1);
            } else if let Some(rest) = line.strip_prefix(' ') {
                new_side.push((rest, None));
                old_index = old_index.saturating_add(1);
            }
        }
    }
    let lines: Vec<&str> = new_side.iter().map(|(line, _)| *line).collect();
    let mut added: Vec<Vec<String>> = vec![Vec::new(); hunks.len()];
    for ((line, hunk), metadata) in new_side.iter().zip(data_mask(&lines, python)) {
        if let (Some(hunk), false) = (hunk, metadata) {
            added[*hunk].push(line.to_string());
        }
    }
    Some(
        added
            .into_iter()
            .zip(removed)
            .map(|(added, removed)| Hunk { added, removed })
            .collect(),
    )
}

fn number(value: &Value, key: &str) -> usize {
    value
        .get(key)
        .and_then(Value::as_u64)
        .map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX))
}

fn pairs(input: &Value) -> Vec<(&str, &str)> {
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        return edits
            .iter()
            .map(|edit| (text(edit, "old_string"), text(edit, "new_string")))
            .collect();
    }
    let new = if input.get("content").is_some() {
        text(input, "content")
    } else {
        text(input, "new_string")
    };
    vec![(text(input, "old_string"), new)]
}

pub(crate) fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{ANY, BY_EXTENSION, BY_NAME, LINE_START_ONLY, marked};

    fn families() -> impl Iterator<Item = &'static [&'static str]> {
        BY_EXTENSION
            .iter()
            .map(|(_, family)| *family)
            .chain(BY_NAME.iter().map(|(_, family)| *family))
            .chain([ANY])
    }

    #[test]
    fn the_gate_admits_every_comment_opener_a_family_can_use() {
        for family in families() {
            for prefix in family {
                assert!(
                    marked(&format!("  {prefix} note")),
                    "the gate would skip a comment opening with {prefix}"
                );
            }
        }
    }

    #[test]
    fn the_gate_admits_every_opener_that_may_trail_code() {
        for family in families() {
            for prefix in family {
                if LINE_START_ONLY.contains(prefix) {
                    continue;
                }
                assert!(
                    marked(&format!("a: 1 {prefix} note")),
                    "the gate would skip a trailing comment opening with {prefix}"
                );
            }
        }
    }
}
