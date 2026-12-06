use std::io::{Read, Write};

use nx_comment_scan::respond;

fn main() {
    if let Some(line) = report() {
        let _ = writeln!(std::io::stdout().lock(), "{line}");
    }
}

fn report() -> Option<String> {
    let mut raw = String::new();
    std::io::stdin().read_to_string(&mut raw).ok()?;
    respond(&raw)
}
