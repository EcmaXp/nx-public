//! Why a command was allowed, or where the proof ran out.
//!
//! This is the feedback loop that makes an editable policy usable. Without it,
//! "my new rule did not fire" is guesswork against a binary whose entire design
//! is to say nothing.

use std::fmt::Write as _;

use crate::parse;
use crate::policy::Policy;

pub fn explain(command: &str, policy: &Policy, show_tree: bool) -> i32 {
    let dump = parse::dump_source(command.as_bytes(), policy);
    let mut out = String::new();

    if show_tree {
        writeln!(out, "parse:").unwrap();
        writeln!(out, "  has_error   {}", dump.errored).unwrap();
        writeln!(out, "  cuts        {:?}", dump.cuts).unwrap();
    }

    writeln!(out, "segments:").unwrap();
    if dump.segments.is_empty() {
        writeln!(out, "  (none: nothing classifiable was reached)").unwrap();
    }
    for segment in &dump.segments {
        let rendered: Vec<String> = segment
            .iter()
            .map(|token| token.replace(parse::OPAQUE, parse::OPAQUE_LABEL))
            .collect();
        let verdict =
            crate::policy::classify_segment(segment, policy).unwrap_or_else(|| "PROMPT".to_owned());
        writeln!(out, "  {:<40} {verdict}", rendered.join(" ")).unwrap();
    }

    let code = match parse::explain_source(command.as_bytes(), policy) {
        Ok(reason) => {
            writeln!(out, "\nallow: {reason}").unwrap();
            0
        }
        Err(prompt) => {
            writeln!(out, "\nprompt: {prompt}").unwrap();
            1
        }
    };
    crate::stdout::finish(&out, code)
}
