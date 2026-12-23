use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Failure;
use crate::format::expand;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Pane {
    pub id: String,
    pub window: String,
    pub title: String,
    pub anchor: Option<String>,
    pub direction: String,
    pub block: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Window {
    pub id: String,
    pub name: String,
    pub session: String,
    pub rex_window: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub sessions: Vec<String>,
    pub windows: Vec<Window>,
    pub panes: Vec<Pane>,
    pub next_window: u64,
    pub next_pane: u64,
}

pub fn tmux(message: impl Into<String>) -> Failure {
    Failure::Tmux(message.into())
}

pub fn leader_pid(socket: &str) -> Option<i32> {
    let pid = socket.strip_prefix("claude-swarm-")?;
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    pid.parse().ok()
}

impl Server {
    fn pane_at(&self, id: &str) -> Result<usize, Failure> {
        self.panes
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| tmux(format!("can't find pane: {id}")))
    }

    pub fn pane(&self, id: &str) -> Result<&Pane, Failure> {
        Ok(&self.panes[self.pane_at(id)?])
    }

    pub fn pane_mut(&mut self, id: &str) -> Result<&mut Pane, Failure> {
        let at = self.pane_at(id)?;
        Ok(&mut self.panes[at])
    }

    pub fn window(&self, id: &str) -> Result<&Window, Failure> {
        self.windows
            .iter()
            .find(|w| w.id == id)
            .ok_or_else(|| tmux(format!("can't find window: {id}")))
    }

    pub fn window_panes<'a>(&'a self, window: &'a str) -> impl Iterator<Item = &'a Pane> {
        self.panes.iter().filter(move |p| p.window == window)
    }

    pub fn session_windows<'a>(&'a self, session: &'a str) -> impl Iterator<Item = &'a Window> {
        self.windows.iter().filter(move |w| w.session == session)
    }

    pub fn session_panes<'a>(&'a self, session: &'a str) -> impl Iterator<Item = &'a Pane> {
        self.panes
            .iter()
            .filter(move |p| self.session_windows(session).any(|w| w.id == p.window))
    }

    pub fn blocks(&self) -> Vec<String> {
        self.panes.iter().filter_map(|p| p.block.clone()).collect()
    }

    pub fn render(&self, pane: &Pane, fmt: &str) -> String {
        let window = self.window(&pane.window).ok();
        let session = window.map_or("", |w| w.session.as_str());
        let pane_index = self
            .window_panes(&pane.window)
            .position(|p| p.id == pane.id);
        let window_index = self
            .session_windows(session)
            .position(|w| w.id == pane.window);
        let values = HashMap::from([
            ("pane_id", pane.id.clone()),
            ("pane_index", pane_index.unwrap_or(0).to_string()),
            ("pane_title", pane.title.clone()),
            ("session_name", session.to_string()),
            ("window_id", pane.window.clone()),
            ("window_index", window_index.unwrap_or(0).to_string()),
            (
                "window_name",
                window.map_or(String::new(), |w| w.name.clone()),
            ),
        ]);
        expand(fmt, &values) + "\n"
    }

    pub fn window_of(&self, target: Option<&str>) -> Result<String, Failure> {
        let Some(target) = target else {
            return self
                .windows
                .first()
                .map(|w| w.id.clone())
                .ok_or_else(|| tmux("no current window"));
        };
        if target.starts_with('%') {
            return Ok(self.pane(target)?.window.clone());
        }
        if target.starts_with('@') {
            return Ok(self.window(target)?.id.clone());
        }
        let (session, rest) = target.split_once(':').unwrap_or((target, ""));
        let window_part = rest.split('.').next().unwrap_or("");
        if !self.sessions.iter().any(|s| s == session) {
            return Err(tmux(format!("can't find session: {session}")));
        }
        self.windows
            .iter()
            .find(|w| {
                w.session == session
                    && (window_part.is_empty() || window_part == w.name || window_part == w.id)
            })
            .map(|w| w.id.clone())
            .ok_or_else(|| tmux(format!("can't find window: {window_part}")))
    }

    pub fn session_of(&self, target: Option<&str>) -> Result<String, Failure> {
        let window = self.window_of(target)?;
        Ok(self.window(&window)?.session.clone())
    }

    pub fn pane_of(&self, target: Option<&str>) -> Result<String, Failure> {
        if let Some(id) = target.filter(|t| t.starts_with('%')) {
            return Ok(self.pane(id)?.id.clone());
        }
        let window = self.window_of(target)?;
        self.window_panes(&window)
            .last()
            .map(|p| p.id.clone())
            .ok_or_else(|| tmux(format!("can't find pane: {}", target.unwrap_or(""))))
    }

    pub fn add_window(&mut self, session: &str, name: &str) -> String {
        let id = format!("@{}", self.next_window);
        self.next_window += 1;
        self.windows.push(Window {
            id: id.clone(),
            name: name.to_string(),
            session: session.to_string(),
            rex_window: None,
        });
        self.add_pane(&id, None, "below")
    }

    pub fn add_pane(&mut self, window: &str, anchor: Option<&str>, direction: &str) -> String {
        let id = format!("%{}", self.next_pane);
        self.next_pane += 1;
        self.panes.push(Pane {
            id: id.clone(),
            window: window.to_string(),
            title: String::new(),
            anchor: anchor.map(str::to_string),
            direction: direction.to_string(),
            block: None,
        });
        id
    }

    pub fn remove_pane(&mut self, id: &str) -> Result<Pane, Failure> {
        let pane = self.panes.remove(self.pane_at(id)?);
        self.drop_empty();
        Ok(pane)
    }

    pub fn drop_empty(&mut self) {
        let used_windows: HashSet<String> = self.panes.iter().map(|p| p.window.clone()).collect();
        self.windows.retain(|w| used_windows.contains(&w.id));
        let used_sessions: HashSet<String> =
            self.windows.iter().map(|w| w.session.clone()).collect();
        self.sessions.retain(|s| used_sessions.contains(s));
    }

    pub fn prune(&mut self, live: &HashSet<String>) {
        self.panes
            .retain(|p| p.block.as_ref().is_none_or(|b| live.contains(b)));
        self.drop_empty();
    }
}

fn io(context: &Path, error: impl std::fmt::Display) -> Failure {
    Failure::Io(format!("{}: {error}", context.display()))
}

pub fn state_path(root: &Path, socket: &str) -> PathBuf {
    root.join(format!("{socket}.json"))
}

fn lock_path(root: &Path, socket: &str) -> PathBuf {
    root.join(format!("{socket}.lock"))
}

pub fn root() -> Result<PathBuf, Failure> {
    let root = match std::env::var_os("NX_REX_TMUX_STATE") {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => {
            let home = std::env::var_os("HOME")
                .ok_or_else(|| Failure::Io("HOME is not set".to_string()))?;
            PathBuf::from(home).join(".local/state/nx/rex-tmux")
        }
    };
    std::fs::create_dir_all(&root).map_err(|e| io(&root, e))?;
    Ok(root)
}

fn open_lock(root: &Path, socket: &str) -> Result<File, Failure> {
    let path = lock_path(root, socket);
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| io(&path, e))
}

pub fn lock(root: &Path, socket: &str) -> Result<File, Failure> {
    let file = open_lock(root, socket)?;
    file.lock().map_err(|e| io(root, e))?;
    Ok(file)
}

pub fn read_text(path: &Path) -> Result<Option<String>, Failure> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(path, e)),
    }
}

pub fn parse(path: &Path, text: &str) -> Result<Server, Failure> {
    serde_json::from_str(text).map_err(|e| io(path, e))
}

pub fn encode(server: &Server) -> Result<String, Failure> {
    serde_json::to_string(server).map_err(|e| Failure::Io(e.to_string()))
}

pub fn write(path: &Path, text: &str) -> Result<(), Failure> {
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| io(&tmp, e))?;
    std::fs::rename(&tmp, path).map_err(|e| io(path, e))
}

unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

pub fn leader_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    if unsafe { kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().kind() == std::io::ErrorKind::PermissionDenied
}

pub fn sweep(root: &Path, own: &str) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let dead: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let socket = name.strip_suffix(".lock")?;
            let pid = leader_pid(socket)?;
            (socket != own && !leader_alive(pid)).then(|| socket.to_string())
        })
        .collect();
    for socket in dead {
        let Ok(file) = open_lock(root, &socket) else {
            continue;
        };
        if file.try_lock().is_err() {
            continue;
        }
        let state = state_path(root, &socket);
        if let Ok(Some(text)) = read_text(&state)
            && let Ok(server) = parse(&state, &text)
        {
            for block in server.blocks() {
                crate::rex::close_quietly(&block);
            }
        }
        let _ = std::fs::remove_file(state);
        let _ = std::fs::remove_file(lock_path(root, &socket));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_window() -> (Server, String) {
        let mut server = Server::default();
        server.sessions.push("claude-swarm".to_string());
        let pane = server.add_window("claude-swarm", "swarm-view");
        (server, pane)
    }

    #[test]
    fn panes_list_in_creation_order_past_ten() {
        let (mut server, first) = one_window();
        for _ in 0..11 {
            server.add_pane("@0", Some(&first), "below");
        }
        let ids: Vec<&str> = server.window_panes("@0").map(|p| p.id.as_str()).collect();
        assert_eq!(ids.first(), Some(&"%0"));
        assert_eq!(ids.last(), Some(&"%11"));
        assert_eq!(ids[2], "%2");
    }

    #[test]
    fn pruning_a_dead_block_drops_its_empty_window_and_session() {
        let (mut server, pane) = one_window();
        server.pane_mut(&pane).unwrap().block = Some("block:gone".to_string());
        server.prune(&HashSet::new());
        assert!(server.panes.is_empty() && server.windows.is_empty() && server.sessions.is_empty());
    }

    #[test]
    fn a_pending_pane_survives_pruning() {
        let (mut server, _) = one_window();
        server.prune(&HashSet::new());
        assert_eq!(server.sessions, vec!["claude-swarm".to_string()]);
    }

    #[test]
    fn targets_resolve_by_session_window_name_and_pane() {
        let (server, pane) = one_window();
        assert_eq!(
            server
                .window_of(Some("claude-swarm:swarm-view"))
                .ok()
                .as_deref(),
            Some("@0")
        );
        assert_eq!(server.pane_of(Some("claude-swarm")).ok(), Some(pane));
        assert_eq!(
            server.session_of(Some("%0")).ok().as_deref(),
            Some("claude-swarm")
        );
        assert!(server.window_of(Some("other")).is_err());
        assert!(server.pane_of(Some("%9")).is_err());
    }

    #[test]
    fn only_numbered_claude_swarm_sockets_name_a_leader() {
        assert_eq!(leader_pid("claude-swarm-42"), Some(42));
        assert_eq!(leader_pid("claude-swarm-"), None);
        assert_eq!(leader_pid("claude-swarm-4x"), None);
        assert_eq!(leader_pid("work"), None);
    }
}
