use std::collections::HashMap;

pub fn expand(fmt: &str, values: &HashMap<&str, String>) -> String {
    let mut out = String::new();
    let mut rest = fmt;
    while let Some(start) = rest.find("#{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end)
                if after[..end]
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '_') =>
            {
                out.push_str(values.get(&after[..end]).map_or("", String::as_str));
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str("#{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_variables_expand_and_unknown_ones_become_empty() {
        let values = HashMap::from([
            ("pane_id", "%3".to_string()),
            ("window_name", "swarm-view".to_string()),
        ]);
        assert_eq!(expand("#{pane_id}", &values), "%3");
        assert_eq!(expand("#{window_name}:#{nope}.", &values), "swarm-view:.");
    }

    #[test]
    fn style_markup_and_unclosed_braces_stay_literal() {
        let values = HashMap::from([("pane_title", "alpha".to_string())]);
        assert_eq!(
            expand("#[fg=blue,bold] #{pane_title} #[default]", &values),
            "#[fg=blue,bold] alpha #[default]"
        );
        assert_eq!(expand("#{pane_id", &values), "#{pane_id");
    }
}
