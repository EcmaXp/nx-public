mod argv;
mod commands;
mod format;
mod rex;
mod state;

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug)]
pub enum Failure {
    Unsupported(String),
    Tmux(String),
    Rex(String),
    Io(String),
}

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn main() -> ExitCode {
    let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
    let argv: Vec<String> = raw
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let global = argv::split_global(&argv);
    match swarm_socket(&global, &argv) {
        Some(socket) => ExitCode::from(commands::handle(&socket, &global.words, &argv)),
        None => exec_real_tmux(&raw),
    }
}

fn swarm_socket(global: &argv::Global, argv: &[String]) -> Option<String> {
    let socket = global.socket.as_deref()?;
    let pid = state::leader_pid(socket)?;
    let in_rex = std::env::var_os("REX_BLOCK").is_some_and(|b| !b.is_empty());
    let in_tmux = std::env::var_os("TMUX").is_some_and(|t| !t.is_empty());
    let switched_off = std::env::var_os("NX_REX_TMUX").is_some_and(|v| v == "off");
    if !in_rex || in_tmux || switched_off || global.words.is_empty() {
        return None;
    }
    let parent = std::os::unix::process::parent_id();
    if i64::from(pid) != i64::from(parent) {
        commands::note_foreign_caller(argv, parent);
        return None;
    }
    Some(socket.to_string())
}

const SHIM_MARK: &str = "no tmux binary on PATH behind the shim";

fn is_shim(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| {
        bytes
            .windows(SHIM_MARK.len())
            .any(|w| w[0] == SHIM_MARK.as_bytes()[0] && w == SHIM_MARK.as_bytes())
    })
}

fn exec_real_tmux(argv: &[OsString]) -> ExitCode {
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("tmux");
        let Ok(meta) = candidate.metadata() else {
            continue;
        };
        if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 || is_shim(&candidate) {
            continue;
        }
        let error = Command::new(&candidate).args(argv).exec();
        eprintln!("nx-rex-tmux: {}: {error}", candidate.display());
        return ExitCode::from(126);
    }
    eprintln!("nx-rex-tmux: {SHIM_MARK}");
    ExitCode::from(127)
}
