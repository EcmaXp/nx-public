use serde_json::Value;

use crate::text;

pub fn unterminated(payload: &Value) -> Option<String> {
    let input = payload.get("tool_input")?;
    let path = input.get("file_path").and_then(Value::as_str)?;
    let written = match payload.get("tool_name").and_then(Value::as_str)? {
        "Write" => input.get("content").and_then(Value::as_str)?.to_string(),
        "Edit" | "MultiEdit" => {
            let original = payload
                .get("tool_response")
                .and_then(|response| response.get("originalFile"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !terminated(original) {
                return None;
            }
            edited(original, input)?
        }
        _ => return None,
    };
    (!terminated(&written)).then(|| path.to_string())
}

fn terminated(text: &str) -> bool {
    text.is_empty() || text.ends_with('\n')
}

fn edited(original: &str, input: &Value) -> Option<String> {
    let mut file = original.to_string();
    for (old, new, every) in edits(input) {
        file = if old.is_empty() {
            if !file.is_empty() {
                return None;
            }
            new.to_string()
        } else if !file.contains(old) {
            return None;
        } else if every {
            file.replace(old, new)
        } else {
            file.replacen(old, new, 1)
        };
    }
    Some(file)
}

fn edits(input: &Value) -> Vec<(&str, &str, bool)> {
    match input.get("edits").and_then(Value::as_array) {
        Some(edits) => edits.iter().map(one_edit).collect(),
        None => vec![one_edit(input)],
    }
}

fn one_edit(edit: &Value) -> (&str, &str, bool) {
    let every = edit
        .get("replace_all")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    (text(edit, "old_string"), text(edit, "new_string"), every)
}
