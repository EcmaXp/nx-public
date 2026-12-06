use crate::mask::mask;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::LazyLock;

pub const MIN_ASSISTANT: usize = 80;
pub const MIN_REPORT: usize = 300;
pub const ERROR_CHARS: usize = 300;

static COMMIT_OUT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[([\w./+-]+)(?: \(root-commit\))? ([0-9a-f]{7,12})\] ([^\n]{1,160})").unwrap()
});
static SELF_CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:nx-memory|nxm|nx\s+memory)\s+(?:search|show)\b").unwrap());
static REMINDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<system-reminder>.*?</system-reminder>").unwrap());
static CODEX_WRAPPERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<(environment_context|user_instructions|permissions instructions|collaboration_mode|system-reminder)>.*?</(?:environment_context|user_instructions|permissions instructions|collaboration_mode|system-reminder)>").unwrap()
});
static TASK_RESULT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<result>(.*?)</result>").unwrap());
static PATCH_FILE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\*\*\* (?:Add|Update|Delete) File: (.+?)\s*$").unwrap());
static REPL_WRITE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\b(edit|write)\(\s*([`'"])([^`'"\n]+)["'`]"#).unwrap());
static REPL_READ: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bfile\(\s*([`'"])([^`'"\n]+)["'`]"#).unwrap());

const INJECTED: &[&str] = &[
    "<local-command",
    "<system-reminder",
    "<task-notification",
    "<bash-",
    "<user-prompt-submit-hook",
    "[Request interrupted",
    "Caveat:",
];
const CONTINUED: &str = "This session is being continued from a previous conversation";
const SKIPPED_TOOLS: &[&str] = &["mcp__nx__memory_search", "mcp__nx__memory_show"];

#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    pub kind: &'static str,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileOp {
    pub kind: &'static str,
    pub path: String,
    pub exact: bool,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub docs: Vec<Doc>,
    pub files: Vec<FileOp>,
    pub ts: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub title: Option<String>,
    pub custom_title: Option<String>,
    pub compact_boundary: bool,
    pub parent: Option<String>,
    pub origin: Option<String>,
    pub thread_source: Option<String>,
    pub message: bool,
}

fn masked_text(text: String) -> String {
    let replaced = match mask(&text) {
        Cow::Borrowed(_) => None,
        Cow::Owned(masked) => Some(masked),
    };
    replaced.unwrap_or(text)
}

impl Parsed {
    pub fn masked(mut self) -> Self {
        for doc in &mut self.docs {
            doc.text = masked_text(std::mem::take(&mut doc.text));
        }
        self.title = self.title.map(masked_text);
        self.custom_title = self.custom_title.map(masked_text);
        self
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub tools: HashSet<String>,
    #[serde(default)]
    pub agents: HashSet<String>,
    #[serde(default)]
    pub commits: HashSet<String>,
    #[serde(default)]
    pub skipped: HashSet<String>,
    #[serde(default)]
    pub prompted: bool,
    #[serde(default)]
    pub scripted: bool,
    #[serde(default)]
    pub subagent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    Claude,
    Subagent,
    Codex,
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn first_line(text: &str, limit: usize) -> String {
    clip(
        text.lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim(),
        limit,
    )
}

pub fn clip(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

fn text_blocks(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter(|b| {
                matches!(
                    str_of(b, "type"),
                    Some("text" | "input_text" | "output_text")
                )
            })
            .filter_map(|b| str_of(b, "text"))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub fn result_text(block: &Value) -> String {
    text_blocks(block.get("content").unwrap_or(&Value::Null))
}

fn command_prompt(text: &str) -> Option<String> {
    let name = text
        .split("<command-name>")
        .nth(1)?
        .split("</command-name>")
        .next()?
        .trim();
    let args = text
        .split("<command-args>")
        .nth(1)
        .and_then(|s| s.split("</command-args>").next())
        .unwrap_or("")
        .trim();
    Some(if args.is_empty() {
        name.to_string()
    } else {
        format!("{name} {args}")
    })
}

fn claude_user_doc(row: &Value) -> Option<Doc> {
    if row.get("isMeta").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    if let Some(kind) = row.get("origin").and_then(|o| str_of(o, "kind"))
        && kind != "human"
    {
        return None;
    }
    let content = row.get("message")?.get("content")?;
    if let Value::Array(items) = content
        && items
            .iter()
            .any(|b| str_of(b, "type") == Some("tool_result"))
    {
        return None;
    }
    let raw = text_blocks(content);
    let text = REMINDER.replace_all(&raw, "");
    let text = text.trim();
    if text.chars().count() < 2 {
        return None;
    }
    if text.contains("<command-name>") {
        let prompt = command_prompt(text)?;
        return (prompt.chars().count() > 1).then_some(Doc {
            kind: "user",
            text: prompt,
        });
    }
    if text.starts_with(CONTINUED) {
        return Some(Doc {
            kind: "summary",
            text: text.to_string(),
        });
    }
    if text.starts_with("<task-notification>") {
        let found = TASK_RESULT.captures(text)?.get(1)?.as_str().trim();
        return (!found.is_empty()).then(|| Doc {
            kind: "report",
            text: found.to_string(),
        });
    }
    if text.starts_with("<pasted_content") {
        return Some(Doc {
            kind: "paste",
            text: text.to_string(),
        });
    }
    if INJECTED.iter().any(|p| text.starts_with(p)) || text.starts_with("<command-") {
        return None;
    }
    let scripted = str_of(row, "entrypoint").is_some_and(|e| e.starts_with("sdk"));
    Some(Doc {
        kind: if scripted { "prompt" } else { "user" },
        text: text.to_string(),
    })
}

fn tool_files(name: &str, input: &Value, out: &mut Vec<FileOp>) {
    let path_of = |key: &str| {
        str_of(input, key)
            .filter(|p| !p.is_empty())
            .map(str::to_string)
    };
    match name {
        "Edit" | "Write" | "MultiEdit" => {
            if let Some(path) = path_of("file_path") {
                out.push(FileOp {
                    kind: "edit",
                    path,
                    exact: true,
                });
            }
        }
        "NotebookEdit" => {
            if let Some(path) = path_of("notebook_path") {
                out.push(FileOp {
                    kind: "edit",
                    path,
                    exact: true,
                });
            }
        }
        "Read" => {
            if let Some(path) = path_of("file_path") {
                out.push(FileOp {
                    kind: "read",
                    path,
                    exact: true,
                });
            }
        }
        "REPL" => {
            if let Some(code) = str_of(input, "code") {
                repl_files(code, out);
            }
        }
        _ => {}
    }
}

fn template_path(raw: &str) -> FileOp {
    match raw.rfind('}') {
        Some(at) => FileOp {
            kind: "edit",
            path: raw[at + 1..].to_string(),
            exact: false,
        },
        None => FileOp {
            kind: "edit",
            path: raw.to_string(),
            exact: true,
        },
    }
}

pub fn repl_files(code: &str, out: &mut Vec<FileOp>) {
    for cap in REPL_WRITE.captures_iter(code) {
        let op = template_path(&cap[3]);
        if op.path.contains('/') || op.path.contains('.') {
            out.push(op);
        }
    }
    for cap in REPL_READ.captures_iter(code) {
        let mut op = template_path(&cap[2]);
        op.kind = "read";
        if op.path.contains('/') || op.path.contains('.') {
            out.push(op);
        }
    }
}

pub fn patch_files(text: &str, out: &mut Vec<FileOp>) {
    for cap in PATCH_FILE.captures_iter(text) {
        out.push(FileOp {
            kind: "edit",
            path: cap[1].to_string(),
            exact: true,
        });
    }
}

fn commits(text: &str, state: &mut State, docs: &mut Vec<Doc>) {
    let head = match text.char_indices().nth(20_000) {
        Some((at, _)) => &text[..at],
        None => text,
    };
    for cap in COMMIT_OUT.captures_iter(head) {
        let hash = cap[2].to_string();
        if state.commits.insert(hash.clone()) {
            docs.push(Doc {
                kind: "commit",
                text: format!("{hash} {} ({})", &cap[3], &cap[1]),
            });
        }
    }
}

fn step(description: Option<&str>, command: &str) -> Option<String> {
    let line = first_line(&mask(command), 300);
    match description.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) if line.is_empty() => Some(d.to_string()),
        Some(d) => Some(format!("{d}\n{line}")),
        None => None,
    }
}

fn claude_tool_use(block: &Value, state: &mut State, out: &mut Parsed) {
    let id = str_of(block, "id").unwrap_or("").to_string();
    if !id.is_empty() && !state.tools.insert(id.clone()) {
        return;
    }
    let name = str_of(block, "name").unwrap_or("");
    let input = block.get("input").unwrap_or(&Value::Null);
    let command = str_of(input, "command").unwrap_or("");
    let code = str_of(input, "code").unwrap_or("");
    if SKIPPED_TOOLS.contains(&name) || SELF_CALL.is_match(command) || SELF_CALL.is_match(code) {
        state.skipped.insert(id);
        return;
    }
    tool_files(name, input, &mut out.files);
    match name {
        "Bash" | "PowerShell" | "REPL" => {
            if let Some(text) = step(str_of(input, "description"), command) {
                out.docs.push(Doc { kind: "step", text });
            }
        }
        "Agent" | "Task" => {
            state.agents.insert(id);
            if let Some(d) = str_of(input, "description") {
                out.docs.push(Doc {
                    kind: "step",
                    text: format!("agent: {d}"),
                });
            }
        }
        _ => {}
    }
}

fn claude_tool_result(block: &Value, state: &mut State, out: &mut Parsed) {
    let id = str_of(block, "tool_use_id").unwrap_or("");
    if state.skipped.contains(id) {
        return;
    }
    let text = result_text(block);
    if state.agents.contains(id) && text.chars().count() >= MIN_REPORT {
        out.docs.push(Doc {
            kind: "report",
            text: text.clone(),
        });
    }
    commits(&text, state, &mut out.docs);
    if block
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let line = clip(&mask(text.trim()), ERROR_CHARS);
        if line.chars().count() >= 20 && !line.starts_with("<tool_use_error>The user doesn't want")
        {
            out.docs.push(Doc {
                kind: "error",
                text: line,
            });
        }
    }
}

pub fn claude_row(row: &Value, source: Source, state: &mut State) -> Parsed {
    let mut out = Parsed {
        ts: str_of(row, "timestamp").map(str::to_string),
        cwd: str_of(row, "cwd").map(str::to_string),
        branch: str_of(row, "gitBranch")
            .filter(|b| !b.is_empty())
            .map(str::to_string),
        origin: str_of(row, "entrypoint").map(str::to_string),
        message: matches!(str_of(row, "type"), Some("user" | "assistant")),
        ..Default::default()
    };
    match str_of(row, "type").unwrap_or("") {
        "ai-title" => out.title = str_of(row, "aiTitle").map(str::to_string),
        "custom-title" => out.custom_title = str_of(row, "customTitle").map(str::to_string),
        "system" => out.compact_boundary = str_of(row, "subtype") == Some("compact_boundary"),
        "user" => {
            if row
                .get("isCompactSummary")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                let text = text_blocks(
                    row.get("message")
                        .and_then(|m| m.get("content"))
                        .unwrap_or(&Value::Null),
                );
                out.docs.push(Doc {
                    kind: "summary",
                    text,
                });
                return out;
            }
            if let Some(mut doc) = claude_user_doc(row) {
                if source == Source::Subagent {
                    if state.prompted {
                        return out;
                    }
                    state.prompted = true;
                    doc.kind = "task";
                }
                out.docs.push(doc);
                return out;
            }
            if let Some(Value::Array(items)) = row.get("message").and_then(|m| m.get("content")) {
                for block in items
                    .iter()
                    .filter(|b| str_of(b, "type") == Some("tool_result"))
                {
                    claude_tool_result(block, state, &mut out);
                }
            }
        }
        "assistant" => {
            if let Some(Value::Array(items)) = row.get("message").and_then(|m| m.get("content")) {
                for block in items {
                    match str_of(block, "type") {
                        Some("text") => {
                            let text = str_of(block, "text").unwrap_or("").trim();
                            if text.chars().count() >= MIN_ASSISTANT {
                                out.docs.push(Doc {
                                    kind: "assistant",
                                    text: text.to_string(),
                                });
                            }
                        }
                        Some("tool_use") => claude_tool_use(block, state, &mut out),
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
    out
}

pub fn codex_user_text(text: &str) -> String {
    let text = text.trim();
    if [
        "# AGENTS.md instructions",
        "<INSTRUCTIONS>",
        "<instructions>",
        "<turn_aborted>",
    ]
    .iter()
    .any(|p| text.starts_with(p))
    {
        return String::new();
    }
    CODEX_WRAPPERS.replace_all(text, "").trim().to_string()
}

fn codex_command(args: &Value) -> String {
    match args.get("command").or_else(|| args.get("cmd")) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
            match parts.as_slice() {
                [shell, flag, script] if flag.starts_with('-') && shell.ends_with("sh") => {
                    script.to_string()
                }
                _ => parts.join(" "),
            }
        }
        _ => String::new(),
    }
}

fn codex_output(payload: &Value) -> String {
    match payload.get("output") {
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Object(obj)) => obj
                .get("output")
                .and_then(Value::as_str)
                .unwrap_or(s)
                .to_string(),
            _ => s.clone(),
        },
        Some(other) => text_blocks(other),
        None => String::new(),
    }
}

pub fn codex_row(row: &Value, state: &mut State) -> Parsed {
    let mut out = Parsed {
        ts: str_of(row, "timestamp").map(str::to_string),
        ..Default::default()
    };
    let payload = row.get("payload").unwrap_or(&Value::Null);
    out.message = str_of(row, "type") == Some("response_item")
        && str_of(payload, "type") == Some("message")
        && matches!(str_of(payload, "role"), Some("user" | "assistant"));
    match str_of(row, "type").unwrap_or("") {
        "session_meta" => {
            match payload.get("source") {
                Some(Value::String(source)) => {
                    state.scripted = matches!(source.as_str(), "exec" | "mcp");
                    out.origin = Some(source.clone());
                }
                Some(Value::Object(source)) => {
                    out.parent = source
                        .get("subagent")
                        .and_then(|s| s.get("thread_spawn"))
                        .and_then(|t| str_of(t, "parent_thread_id"))
                        .map(str::to_string);
                    state.subagent = out.parent.is_some();
                    state.scripted = out.parent.is_none();
                    out.origin = if out.parent.is_some() {
                        Some("subagent".into())
                    } else {
                        source
                            .get("subagent")
                            .and_then(|s| str_of(s, "other"))
                            .or_else(|| source.keys().next().map(String::as_str))
                            .map(str::to_string)
                    };
                }
                _ => {}
            }
            out.thread_source = str_of(payload, "thread_source").map(str::to_string);
            out.cwd = str_of(payload, "cwd").map(str::to_string);
            out.branch = payload
                .get("git")
                .and_then(|g| str_of(g, "branch"))
                .map(str::to_string);
        }
        "turn_context" => out.cwd = str_of(payload, "cwd").map(str::to_string),
        "compacted" => {
            if let Some(text) = str_of(payload, "message").filter(|t| !t.trim().is_empty()) {
                out.docs.push(Doc {
                    kind: "summary",
                    text: text.to_string(),
                });
            }
            out.compact_boundary = true;
        }
        "response_item" => match str_of(payload, "type").unwrap_or("") {
            "message" => {
                let text = text_blocks(payload.get("content").unwrap_or(&Value::Null));
                match str_of(payload, "role") {
                    Some("user") => {
                        let said = codex_user_text(&text);
                        if said.chars().count() >= 2 {
                            let kind = if state.scripted {
                                "prompt"
                            } else if state.subagent {
                                "task"
                            } else {
                                "user"
                            };
                            out.docs.push(Doc { kind, text: said });
                        }
                    }
                    Some("assistant") if text.trim().chars().count() >= MIN_ASSISTANT => {
                        out.docs.push(Doc {
                            kind: "assistant",
                            text: text.trim().to_string(),
                        });
                    }
                    _ => {}
                }
            }
            "function_call" | "custom_tool_call" => {
                let id = str_of(payload, "call_id").unwrap_or("").to_string();
                let name = str_of(payload, "name").unwrap_or("");
                let raw = str_of(payload, "arguments")
                    .or_else(|| str_of(payload, "input"))
                    .unwrap_or("");
                let args: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
                let command = if args.is_null() {
                    raw.to_string()
                } else {
                    codex_command(&args)
                };
                if SELF_CALL.is_match(&command)
                    || SKIPPED_TOOLS
                        .iter()
                        .any(|t| name.ends_with(t.trim_start_matches("mcp__nx__")))
                {
                    state.skipped.insert(id);
                    return out;
                }
                patch_files(raw, &mut out.files);
                if name != "apply_patch" && !command.is_empty() {
                    out.docs.push(Doc {
                        kind: "step",
                        text: first_line(&mask(&command), 300),
                    });
                }
            }
            "function_call_output" | "custom_tool_call_output" => {
                let id = str_of(payload, "call_id").unwrap_or("");
                if !state.skipped.contains(id) {
                    let text = codex_output(payload);
                    commits(&text, state, &mut out.docs);
                }
            }
            _ => {}
        },
        _ => {}
    }
    out
}
