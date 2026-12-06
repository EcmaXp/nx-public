use crate::mask::mask;
use crate::parse::{clip, codex_user_text, result_text};
use crate::store::{Result, SessionInfo, Store};
use serde_json::Value;
use std::io::BufRead;

const AROUND: i64 = 400;
const TARGET_CHARS: usize = 4000;
const OTHER_CHARS: usize = 1200;
const SESSION_USER: usize = 400;
const SESSION_ASSISTANT: usize = 300;
const SESSION_BUDGET: usize = 16_000;

pub struct Item {
    pub line: i64,
    pub label: &'static str,
    pub text: String,
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn blocks_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .filter(|b| matches!(s(b, "type"), "text" | "input_text" | "output_text"))
            .map(|b| s(b, "text"))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn tool_line(name: &str, input: &Value) -> String {
    let detail = [
        "description",
        "file_path",
        "notebook_path",
        "command",
        "pattern",
        "url",
        "query",
        "prompt",
    ]
    .iter()
    .map(|k| s(input, k))
    .find(|t| !t.is_empty())
    .unwrap_or("");
    let detail = clip(&mask(detail.lines().next().unwrap_or("")), 200);
    if detail.is_empty() {
        name.to_string()
    } else {
        format!("{name}: {detail}")
    }
}

pub fn render_claude(row: &Value, line: i64, with_output: bool, out: &mut Vec<Item>) {
    let content = row
        .get("message")
        .and_then(|m| m.get("content"))
        .unwrap_or(&Value::Null);
    match s(row, "type") {
        "user" => {
            if row
                .get("isCompactSummary")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                out.push(Item {
                    line,
                    label: "summary",
                    text: blocks_text(content),
                });
                return;
            }
            if row.get("isMeta").and_then(Value::as_bool).unwrap_or(false) {
                return;
            }
            if let Value::Array(items) = content {
                for b in items.iter().filter(|b| s(b, "type") == "tool_result") {
                    if with_output {
                        out.push(Item {
                            line,
                            label: "output",
                            text: result_text(b),
                        });
                    }
                }
                if items.iter().any(|b| s(b, "type") == "tool_result") {
                    return;
                }
            }
            let text = blocks_text(content);
            let trimmed = text.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with("<system-reminder")
                && !trimmed.starts_with("<local-command")
            {
                out.push(Item {
                    line,
                    label: "user",
                    text: trimmed.to_string(),
                });
            }
        }
        "assistant" => {
            if let Value::Array(items) = content {
                for b in items {
                    match s(b, "type") {
                        "text" if !s(b, "text").trim().is_empty() => out.push(Item {
                            line,
                            label: "assistant",
                            text: s(b, "text").trim().to_string(),
                        }),
                        "tool_use" => out.push(Item {
                            line,
                            label: "tool",
                            text: tool_line(s(b, "name"), b.get("input").unwrap_or(&Value::Null)),
                        }),
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
}

pub fn render_codex(row: &Value, line: i64, with_output: bool, out: &mut Vec<Item>) {
    if s(row, "type") != "response_item" {
        return;
    }
    let p = row.get("payload").unwrap_or(&Value::Null);
    match s(p, "type") {
        "message" => {
            let text = blocks_text(p.get("content").unwrap_or(&Value::Null));
            match s(p, "role") {
                "user" => {
                    let said = codex_user_text(&text);
                    if !said.is_empty() {
                        out.push(Item {
                            line,
                            label: "user",
                            text: said,
                        });
                    }
                }
                "assistant" if !text.trim().is_empty() => out.push(Item {
                    line,
                    label: "assistant",
                    text: text.trim().to_string(),
                }),
                _ => {}
            }
        }
        "function_call" | "custom_tool_call" => {
            let raw = if s(p, "arguments").is_empty() {
                s(p, "input")
            } else {
                s(p, "arguments")
            };
            out.push(Item {
                line,
                label: "tool",
                text: format!(
                    "{}: {}",
                    s(p, "name"),
                    clip(&mask(raw.lines().next().unwrap_or("")), 200)
                ),
            });
        }
        "function_call_output" | "custom_tool_call_output" if with_output => {
            out.push(Item {
                line,
                label: "output",
                text: s(p, "output").to_string(),
            });
        }
        _ => {}
    }
}

fn read_items(info: &SessionInfo, from: i64, to: i64, with_output: bool) -> Result<Vec<Item>> {
    let reader = crate::sources::reader(std::path::Path::new(&info.path), 0)?;
    let mut out = Vec::new();
    let codex = info.provider == "codex";
    for (n, raw) in reader.split(b'\n').enumerate() {
        let line = n as i64 + 1;
        if line > to {
            break;
        }
        let raw = raw?;
        if line < from || raw.len() > crate::store::MAX_LINE {
            continue;
        }
        let Ok(row) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        if codex {
            render_codex(&row, line, with_output, &mut out);
        } else {
            render_claude(&row, line, with_output, &mut out);
        }
    }
    Ok(out)
}

fn header(info: &SessionInfo) -> String {
    let mut head = format!("session {}", info.id);
    if let Some(t) = &info.title {
        head.push_str(&format!("  \"{t}\""));
    }
    if info.root_id != info.id {
        head.push_str(&format!("\nsubagent of {}", info.root_id));
        if let Some(a) = &info.agent_type {
            head.push_str(&format!(" ({a})"));
        }
    }
    let span = match (&info.first_ts, &info.last_ts) {
        (Some(a), Some(b)) => format!(
            "{} → {}",
            a.get(..16).unwrap_or(a),
            b.get(..16).unwrap_or(b)
        ),
        _ => String::new(),
    };
    head.push_str(&format!(
        "\n{} {}{}  {span} UTC",
        info.provider,
        info.cwd.as_deref().unwrap_or("?"),
        info.branch
            .as_deref()
            .map(|b| format!(" ({b})"))
            .unwrap_or_default()
    ));
    head
}

pub fn show_ref(
    store: &Store,
    prefix: &str,
    line: i64,
    window: usize,
    with_output: bool,
) -> Result<String> {
    let info = store.session_info(prefix)?;
    let items = read_items(&info, line - AROUND, line + AROUND, with_output)?;
    if items.is_empty() {
        return Err(format!("no readable rows near {prefix}:{line}").into());
    }
    let target = items
        .iter()
        .position(|i| i.line >= line)
        .unwrap_or(items.len() - 1);
    let from = target.saturating_sub(window);
    let to = (target + window + 1).min(items.len());
    let mut out = header(&info);
    out.push('\n');
    for (n, item) in items[from..to].iter().enumerate() {
        let is_target = from + n == target;
        let limit = if is_target { TARGET_CHARS } else { OTHER_CHARS };
        out.push_str(&format!(
            "\n{} {}:{} {}\n{}\n",
            if is_target { "▶" } else { "-" },
            store.short_id(&info.id),
            item.line,
            item.label,
            clip(&mask(item.text.trim()), limit)
        ));
    }
    Ok(out)
}

pub fn show_session(store: &Store, prefix: &str) -> Result<String> {
    let info = store.session_info(prefix)?;
    let items = read_items(&info, 0, i64::MAX, false)?;
    let mut out = header(&info);
    let agents = store.subagents(&info.id)?;
    if !agents.is_empty() {
        out.push_str("\nsubagents:");
        for (id, kind) in &agents {
            out.push_str(&format!(
                "\n  {} {}",
                store.short_id(id),
                kind.as_deref().unwrap_or("")
            ));
        }
    }
    out.push('\n');
    let mut lines: Vec<String> = Vec::new();
    for (n, item) in items.iter().enumerate() {
        let next_user = items[n + 1..]
            .iter()
            .find(|i| i.label != "tool")
            .map(|i| i.label == "user")
            .unwrap_or(true);
        let text = match item.label {
            "user" => clip(&mask(&item.text), SESSION_USER),
            "assistant" if next_user => clip(&mask(&item.text), SESSION_ASSISTANT),
            "summary" => clip(&mask(&item.text), SESSION_ASSISTANT),
            _ => continue,
        };
        lines.push(format!(
            "{}:{} {}: {}",
            store.short_id(&info.id),
            item.line,
            item.label,
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        ));
    }
    let total: usize = lines.iter().map(String::len).sum();
    if total > SESSION_BUDGET {
        let mut head_len = 0;
        let keep_head = lines
            .iter()
            .take_while(|l| {
                head_len += l.len();
                head_len < SESSION_BUDGET / 2
            })
            .count();
        let mut tail_len = 0;
        let keep_tail = lines
            .iter()
            .rev()
            .take_while(|l| {
                tail_len += l.len();
                tail_len < SESSION_BUDGET / 2
            })
            .count();
        let skipped = lines.len().saturating_sub(keep_head + keep_tail);
        let mut cut: Vec<String> = lines[..keep_head].to_vec();
        cut.push(format!(
            "… {skipped} turns left out; open one with its ref …"
        ));
        cut.extend(lines[lines.len() - keep_tail..].iter().cloned());
        lines = cut;
    }
    out.push_str(&lines.join("\n"));
    Ok(out)
}
