use std::io::{Read, Write};

use nx_edit_scan::respond;

fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--batch")
    {
        // Drain stdin before writing replies. Both pipes may exceed their buffers.
        let mut raw = String::new();
        if std::io::stdin().read_to_string(&mut raw).is_err() {
            std::process::exit(1);
        }
        let mut out = std::io::stdout().lock();
        for line in raw.lines() {
            let reply = respond(line);
            if writeln!(out, "{}", reply.as_deref().unwrap_or("null")).is_err() {
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(line) = report() {
        let _ = writeln!(std::io::stdout().lock(), "{line}");
    }
}

fn report() -> Option<String> {
    let mut raw = String::new();
    std::io::stdin().read_to_string(&mut raw).ok()?;
    respond(&raw)
}
