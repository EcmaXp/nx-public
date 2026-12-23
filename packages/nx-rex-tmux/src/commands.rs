use std::io::Write;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::argv::{self, Opts};
use crate::rex;
use crate::state::{self, Server, tmux};
use crate::{Failure, now};

const WRAP: &str = r#"if [ -n "$3" ] && command -v direnv >/dev/null 2>&1; then
  case $(cd "$3" 2>/dev/null && direnv status --json 2>/dev/null | tr -d ' \n') in
    *'"foundRC":{"allowed":0'*)
      if exports=$(cd "$3" && direnv export bash 2>/dev/null); then
        eval "$exports"
      else
        printf "[direnv export failed in %s; running without it]\n" "$3" >&2
      fi ;;
  esac
fi
sh -c "$1"
rc=$?
[ "$rc" -eq 0 ] || { printf "\n[%s exited %s; press Enter]\n" "$2" "$rc"; read -r _; }
exit "$rc""#;
const SPLIT_DEFAULT: &str = "#{session_name}:#{window_index}.#{pane_index}";
const NO_OPS: [&str; 4] = ["set-option", "show-options", "select-layout", "resize-pane"];

pub fn handle(socket: &str, words: &[String], argv: &[String]) -> u8 {
    let rc = match dispatch(socket, words) {
        Ok(out) => {
            let mut stdout = std::io::stdout();
            let _ = stdout.write_all(out.as_bytes());
            let _ = stdout.flush();
            0
        }
        Err(Failure::Unsupported(message)) => {
            log_unsupported(argv, &message);
            eprintln!("nx-rex-tmux: unsupported: {message}");
            1
        }
        Err(Failure::Tmux(message)) => {
            eprintln!("{message}");
            1
        }
        Err(Failure::Rex(message)) => {
            eprintln!("nx-rex-tmux: rex {message}");
            1
        }
        Err(Failure::Io(message)) => {
            eprintln!("nx-rex-tmux: {message}");
            1
        }
    };
    if std::env::var_os("NX_REX_TMUX_TRACE").is_some_and(|v| v == "1") {
        append_log(
            "trace.log",
            json!({"ts": now(), "pid": std::process::id(), "argv": redact(argv), "rc": rc}),
        );
    }
    rc
}

fn no_server(socket: &str) -> Failure {
    tmux(format!("no server running on {socket}"))
}

fn dispatch(socket: &str, words: &[String]) -> Result<String, Failure> {
    let sub = argv::canonical(&words[0]);
    let spec = argv::spec(sub)
        .ok_or_else(|| Failure::Unsupported(format!("unsupported command {sub}")))?;
    let (opts, rest) = argv::parse_options(spec, &words[1..]).map_err(Failure::Unsupported)?;
    let root = state::root()?;
    if NO_OPS.contains(&sub) {
        return match state::state_path(&root, socket).exists() {
            true => Ok(String::new()),
            false => Err(no_server(socket)),
        };
    }
    let _lock = state::lock(&root, socket)?;
    let mut shim = Shim::load(root, socket)?;
    let result = shim.run(sub, &opts, &rest);
    let saved = shim.save();
    let out = result?;
    saved?;
    Ok(out)
}

pub fn note_foreign_caller(argv: &[String], parent: u32) {
    log_unsupported(
        argv,
        &format!(
            "the caller (pid {parent}) does not own this claude-swarm socket; passed to the real tmux"
        ),
    );
}

fn log_unsupported(argv: &[String], error: &str) {
    append_log(
        "unsupported.log",
        json!({"ts": now(), "argv": redact(argv), "error": error}),
    );
}

fn append_log(name: &str, record: Value) {
    let Ok(root) = state::root() else {
        return;
    };
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join(name))
    {
        let _ = writeln!(log, "{record}");
    }
}

pub fn redact(argv: &[String]) -> Vec<String> {
    let command_at = argv
        .iter()
        .position(|a| a == "--")
        .map_or(argv.len(), |i| i + 1);
    argv.iter()
        .enumerate()
        .map(|(i, arg)| {
            if i < command_at {
                return arg.clone();
            }
            let names: Vec<&str> = arg
                .split_whitespace()
                .filter(|word| {
                    word.starts_with("--")
                        && word[2..].starts_with(|c: char| c.is_ascii_lowercase())
                })
                .collect();
            format!("<cmd {}>", names.join(" "))
        })
        .collect()
}

pub fn command_dir(cmd: &str) -> Option<String> {
    let rest = cmd.trim_start().strip_prefix("cd ")?.trim_start();
    let mut dir = String::new();
    let mut chars = rest.chars();
    loop {
        match chars.next()? {
            '\'' => loop {
                match chars.next()? {
                    '\'' => break,
                    c => dir.push(c),
                }
            },
            '"' => loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => {
                        let next = chars.next()?;
                        if !matches!(next, '$' | '`' | '"' | '\\') {
                            dir.push('\\');
                        }
                        dir.push(next);
                    }
                    c => dir.push(c),
                }
            },
            '\\' => dir.push(chars.next()?),
            c if c.is_whitespace() || c == ';' || c == '&' => break,
            c => dir.push(c),
        }
    }
    (!dir.is_empty()).then_some(dir)
}

struct Shim {
    socket: String,
    root: PathBuf,
    path: PathBuf,
    loaded: Option<String>,
    server: Option<Server>,
}

impl Shim {
    fn load(root: PathBuf, socket: &str) -> Result<Self, Failure> {
        let path = state::state_path(&root, socket);
        let loaded = state::read_text(&path)?;
        let server = match &loaded {
            Some(text) => Some(state::parse(&path, text)?),
            None => None,
        };
        Ok(Shim {
            socket: socket.to_string(),
            root,
            path,
            loaded,
            server,
        })
    }

    fn save(&self) -> Result<(), Failure> {
        match &self.server {
            Some(server) if !server.sessions.is_empty() => {
                let text = state::encode(server)?;
                if self.loaded.as_deref() == Some(text.as_str()) {
                    return Ok(());
                }
                state::write(&self.path, &text)
            }
            _ => {
                if self.loaded.is_some() {
                    let _ = std::fs::remove_file(&self.path);
                }
                Ok(())
            }
        }
    }

    fn server(&self) -> Result<&Server, Failure> {
        self.server.as_ref().ok_or_else(|| no_server(&self.socket))
    }

    fn server_mut(&mut self) -> Result<&mut Server, Failure> {
        self.server.as_mut().ok_or_else(|| no_server(&self.socket))
    }

    fn run(&mut self, sub: &str, opts: &Opts, rest: &[String]) -> Result<String, Failure> {
        if matches!(sub, "has-session" | "new-session") {
            state::sweep(&self.root, &self.socket);
        }
        match sub {
            "has-session" => self.has_session(opts),
            "new-session" => self.new_session(opts),
            "new-window" => self.new_window(opts),
            "split-window" => self.split_window(opts),
            "respawn-pane" => self.respawn_pane(opts, rest),
            "select-pane" => self.select_pane(opts),
            "list-panes" => self.list_panes(opts),
            "list-windows" => self.list_windows(opts),
            "display-message" => self.display_message(opts, rest),
            "kill-pane" => self.kill_pane(opts),
            "kill-session" => self.kill_session(opts),
            "kill-server" => self.kill_server(),
            "attach-session" => self.attach_session(opts),
            other => Err(Failure::Unsupported(format!("unsupported command {other}"))),
        }
    }

    fn prune(&mut self) -> Result<(), Failure> {
        let server = self.server_mut()?;
        if server.panes.iter().all(|p| p.block.is_none()) {
            return Ok(());
        }
        let live = rex::live_blocks()?;
        server.prune(&live);
        Ok(())
    }

    fn printed(&self, opts: &Opts, pane: &str, default: &str) -> Result<String, Failure> {
        if !opts.has('P') {
            return Ok(String::new());
        }
        let server = self.server()?;
        Ok(server.render(server.pane(pane)?, opts.value('F').unwrap_or(default)))
    }

    fn has_session(&mut self, opts: &Opts) -> Result<String, Failure> {
        self.prune()?;
        self.server()?
            .session_of(opts.value('t'))
            .map(|_| String::new())
    }

    fn new_session(&mut self, opts: &Opts) -> Result<String, Failure> {
        let server = self.server.get_or_insert_with(Server::default);
        let name = opts
            .value('s')
            .map_or_else(|| server.sessions.len().to_string(), str::to_string);
        if server.sessions.contains(&name) {
            return Err(tmux(format!("duplicate session: {name}")));
        }
        server.sessions.push(name.clone());
        let pane = server.add_window(&name, opts.value('n').unwrap_or("0"));
        self.printed(opts, &pane, "#{session_name}:")
    }

    fn new_window(&mut self, opts: &Opts) -> Result<String, Failure> {
        let server = self.server_mut()?;
        let session = server.session_of(opts.value('t'))?;
        let name = opts
            .value('n')
            .map_or_else(|| server.windows.len().to_string(), str::to_string);
        let pane = server.add_window(&session, &name);
        self.printed(opts, &pane, SPLIT_DEFAULT)
    }

    fn split_window(&mut self, opts: &Opts) -> Result<String, Failure> {
        let server = self.server_mut()?;
        let target = server.pane_of(opts.value('t'))?;
        let window = server.pane(&target)?.window.clone();
        let direction = if opts.has('h') { "right" } else { "below" };
        let pane = server.add_pane(&window, Some(&target), direction);
        self.printed(opts, &pane, SPLIT_DEFAULT)
    }

    fn respawn_pane(&mut self, opts: &Opts, rest: &[String]) -> Result<String, Failure> {
        let pane = self.server()?.pane_of(opts.value('t'))?;
        if rest.is_empty() {
            return Err(Failure::Unsupported(
                "respawn-pane without a command".to_string(),
            ));
        }
        self.materialize(&pane, &rest.join(" "))?;
        Ok(String::new())
    }

    fn materialize(&mut self, pane_id: &str, cmd: &str) -> Result<(), Failure> {
        self.prune()?;
        let leader = std::env::var("REX_BLOCK").unwrap_or_default();
        let server = self.server_mut()?;
        let pane = server.pane(pane_id)?.clone();
        if let Some(old) = &pane.block {
            rex::close_quietly(old);
        }
        let label = if pane.title.is_empty() {
            pane.id.clone()
        } else {
            pane.title.clone()
        };
        let last_live = server
            .window_panes(&pane.window)
            .filter(|p| p.id != pane.id)
            .filter_map(|p| p.block.clone())
            .last();
        let (anchor, direction, ratio) = match last_live {
            None => (leader, "right".to_string(), Some("70")),
            Some(last) => {
                let anchor = pane
                    .anchor
                    .as_deref()
                    .and_then(|a| server.pane(a).ok())
                    .and_then(|p| p.block.clone())
                    .unwrap_or(last);
                (anchor, pane.direction.clone(), None)
            }
        };
        let dir = command_dir(cmd).unwrap_or_default();
        let mut args = vec!["split", "-b", &anchor, "--split", &direction];
        if let Some(ratio) = ratio {
            args.extend(["--ratio", ratio]);
        }
        args.extend([
            "--focus=false",
            "--json",
            "--label",
            &label,
            "--",
            "sh",
            "-c",
            WRAP,
            "sh",
            cmd,
            &label,
            &dir,
        ]);
        let created: rex::Split = rex::rex_json(&args)?;
        let block = created
            .block_ids
            .into_iter()
            .next()
            .ok_or_else(|| Failure::Rex("split: no block id in the reply".to_string()))?;
        if let Some(rex_window) = created.window_id
            && let Some(window) = server.windows.iter_mut().find(|w| w.id == pane.window)
        {
            window.rex_window = Some(rex_window);
        }
        server.pane_mut(pane_id)?.block = Some(block);
        Ok(())
    }

    fn select_pane(&mut self, opts: &Opts) -> Result<String, Failure> {
        let server = self.server_mut()?;
        let pane = server.pane_of(opts.value('t'))?;
        if let Some(title) = opts.value('T') {
            let stored = server.pane_mut(&pane)?;
            stored.title = title.to_string();
            if let Some(block) = &stored.block {
                let _ = rex::rex(&["block", "rename", block, title]);
            }
        }
        Ok(String::new())
    }

    fn list_panes(&mut self, opts: &Opts) -> Result<String, Failure> {
        self.prune()?;
        let server = self.server()?;
        let fmt = opts.value('F').unwrap_or("#{pane_index}: #{pane_id}");
        let render = |p| server.render(p, fmt);
        if opts.has('a') {
            return Ok(server.panes.iter().map(render).collect());
        }
        if opts.has('s') {
            let session = server.session_of(opts.value('t'))?;
            return Ok(server.session_panes(&session).map(render).collect());
        }
        let window = server.window_of(opts.value('t'))?;
        Ok(server.window_panes(&window).map(render).collect())
    }

    fn list_windows(&mut self, opts: &Opts) -> Result<String, Failure> {
        self.prune()?;
        let server = self.server()?;
        let session = server.session_of(opts.value('t'))?;
        let fmt = opts.value('F').unwrap_or("#{window_index}: #{window_name}");
        Ok(server
            .session_windows(&session)
            .filter_map(|w| {
                server
                    .window_panes(&w.id)
                    .next()
                    .map(|p| server.render(p, fmt))
            })
            .collect())
    }

    fn display_message(&mut self, opts: &Opts, rest: &[String]) -> Result<String, Failure> {
        if !opts.has('p') {
            return Ok(String::new());
        }
        let server = self.server()?;
        let fmt = rest
            .first()
            .map(String::as_str)
            .or(opts.value('F'))
            .unwrap_or("");
        let pane = server.pane_of(opts.value('t'))?;
        Ok(server.render(server.pane(&pane)?, fmt))
    }

    fn kill_pane(&mut self, opts: &Opts) -> Result<String, Failure> {
        let server = self.server_mut()?;
        let id = server.pane_of(opts.value('t'))?;
        let pane = server.remove_pane(&id)?;
        if let Some(block) = pane.block
            && !rex::close_quietly(&block)
        {
            return Err(tmux(format!("can't find pane: {id}")));
        }
        Ok(String::new())
    }

    fn kill_session(&mut self, opts: &Opts) -> Result<String, Failure> {
        let server = self.server_mut()?;
        let session = server.session_of(opts.value('t'))?;
        let doomed: Vec<String> = server
            .session_panes(&session)
            .map(|p| p.id.clone())
            .collect();
        for block in server
            .session_panes(&session)
            .filter_map(|p| p.block.as_deref())
        {
            rex::close_quietly(block);
        }
        server.panes.retain(|p| !doomed.contains(&p.id));
        server.drop_empty();
        Ok(String::new())
    }

    fn kill_server(&mut self) -> Result<String, Failure> {
        for block in self.server()?.blocks() {
            rex::close_quietly(&block);
        }
        self.server = None;
        Ok(String::new())
    }

    fn attach_session(&mut self, opts: &Opts) -> Result<String, Failure> {
        let server = self.server()?;
        let window = server.window_of(opts.value('t'))?;
        if let Some(rex_window) = &server.window(&window)?.rex_window {
            rex::rex(&["focus", rex_window])?;
        }
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_teammate_command_is_reduced_to_its_flag_names() {
        let argv: Vec<String> = [
            "-L",
            "claude-swarm-1",
            "respawn-pane",
            "-t",
            "%0",
            "--",
            "cd /w && env X='' /claude --agent-id a@t --lead-verify-key SECRET --model m",
        ]
        .map(String::from)
        .to_vec();
        let redacted = redact(&argv);
        assert_eq!(redacted[..6], argv[..6]);
        assert_eq!(redacted[6], "<cmd --agent-id --lead-verify-key --model>");
        assert!(!redacted.concat().contains("SECRET"));
    }

    fn wrapped(cmd: &str, dir: &str, path: &str, allowed: &str) -> std::process::Output {
        wrapped_with(cmd, dir, path, allowed, "0")
    }

    fn wrapped_with(
        cmd: &str,
        dir: &str,
        path: &str,
        allowed: &str,
        export_rc: &str,
    ) -> std::process::Output {
        std::process::Command::new("/bin/sh")
            .args(["-c", WRAP, "sh", cmd, "t", dir])
            .env("PATH", path)
            .env("STUB_ALLOWED", allowed)
            .env("STUB_EXPORT_RC", export_rc)
            .env_remove("DIRENV_STUB_LOADED")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }

    fn shell_path() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let path = std::env::var_os("PATH").unwrap();
        for tool in ["sh", "tr"] {
            let binary = std::env::split_paths(&path)
                .map(|p| p.join(tool))
                .find(|p| p.is_file())
                .unwrap();
            std::os::unix::fs::symlink(binary, dir.path().join(tool)).unwrap();
        }
        dir
    }

    fn stub_direnv(dir: &std::path::Path) {
        let stub = dir.join("direnv");
        std::fs::write(
            &stub,
            "#!/bin/sh\ncase \"$1\" in\nstatus) printf '{\"state\": {\"foundRC\": {\"allowed\": %s, \"path\": \"x\"}}}\\n' \"$STUB_ALLOWED\" ;;\nexport) echo 'direnv: loading .envrc' >&2; printf 'export DIRENV_STUB_LOADED=%s\\n' \"$PWD\"; exit \"$STUB_EXPORT_RC\" ;;\nesac\n",
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
    }

    #[test]
    fn the_failure_wrapper_pauses_only_on_a_non_zero_exit() {
        let bin = shell_path();
        let path = bin.path().to_str().unwrap();
        let out = wrapped("exit 0", "", path, "0");
        assert!(out.status.success() && out.stdout.is_empty());
        let out = wrapped("exit 3", "", path, "0");
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "\n[t exited 3; press Enter]\n"
        );
    }

    #[test]
    fn an_allowed_envrc_is_loaded_without_direnv_log_lines() {
        let bin = shell_path();
        let path = bin.path().to_str().unwrap();
        stub_direnv(bin.path());
        let out = wrapped("echo \"loaded=$DIRENV_STUB_LOADED\"", "/tmp", path, "0");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "loaded=/tmp\n");
        assert!(
            out.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn a_failed_direnv_export_is_reported_and_the_command_still_runs() {
        let bin = shell_path();
        let path = bin.path().to_str().unwrap();
        stub_direnv(bin.path());
        let out = wrapped_with("echo ran", "/tmp", path, "0", "1");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "ran\n");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            "[direnv export failed in /tmp; running without it]\n"
        );
    }

    #[test]
    fn a_blocked_envrc_or_missing_direnv_still_runs_the_command_plainly() {
        let bin = shell_path();
        let path = bin.path().to_str().unwrap();
        let no_direnv = wrapped("echo ran", "/tmp", path, "0");
        assert_eq!(String::from_utf8_lossy(&no_direnv.stdout), "ran\n");
        stub_direnv(bin.path());
        let blocked = wrapped("echo \"loaded=$DIRENV_STUB_LOADED\"", "/tmp", path, "1");
        assert_eq!(String::from_utf8_lossy(&blocked.stdout), "loaded=\n");
        let no_dir = wrapped("echo \"loaded=$DIRENV_STUB_LOADED\"", "", path, "0");
        assert_eq!(String::from_utf8_lossy(&no_dir.stdout), "loaded=\n");
    }

    #[test]
    fn the_teammate_dir_is_the_first_word_after_cd() {
        assert_eq!(
            command_dir("cd /a/b && env X=1 claude").as_deref(),
            Some("/a/b")
        );
        assert_eq!(command_dir("cd '/a b' && claude").as_deref(), Some("/a b"));
        assert_eq!(
            command_dir("cd '/it'\\''s' && claude").as_deref(),
            Some("/it's")
        );
        assert_eq!(
            command_dir("cd \"/a \\$b\" && claude").as_deref(),
            Some("/a $b")
        );
        assert_eq!(command_dir("cd /a\\ b && claude").as_deref(), Some("/a b"));
        assert_eq!(command_dir("env X=1 claude"), None);
        assert_eq!(command_dir("cd /unterminated"), None);
    }
}
