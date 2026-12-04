use crate::parse::{self, Parsed, Source, State, clip};
use crate::query::{self, Term};
use crate::sources::{self, Roots, SourceFile};
use rusqlite::functions::FunctionFlags;
use rusqlite::types::Value as Sql;
use rusqlite::{
    Connection, ErrorCode, OptionalExtension, TransactionBehavior, params, params_from_iter,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub const MAX_LINE: usize = 32 << 20;
const CHUNK: usize = 1500;
const CANDIDATES: usize = 400;
const SNIPPET: usize = 200;
const PARSER_VERSION: &str = "6";
const LISTED_KINDS: [&str; 4] = ["user", "prompt", "task", "title"];

const SCHEMA: &str = "
create table if not exists sources (
    path text primary key, provider text not null, session_id text not null,
    size integer not null, mtime integer not null, offset integer not null, line integer not null, state text
);
create table if not exists sessions (
    id text primary key, provider text not null, path text not null, root_id text not null, agent_type text,
    cwd text, branch text, title text, custom_title text, first_ts text, last_ts text, boundary text,
    origin text, thread_source text, first_prompt text, messages integer not null default 0
);
create index if not exists sessions_root on sessions(root_id);
create table if not exists events (
    id integer primary key, session_id text not null, line integer not null, byte_offset integer not null,
    ts text, kind text not null, text text not null
);
create index if not exists events_session on events(session_id, line);
create table if not exists event_files (event_id integer not null, path text not null, exact integer not null);
create index if not exists event_files_event on event_files(event_id);
create table if not exists seen (hash integer primary key);
create table if not exists meta (key text primary key, value text);
create virtual table if not exists events_fts using fts5(
    text, content='events', content_rowid='id', tokenize='unicode61 remove_diacritics 2'
);
";

pub fn weight(kind: &str) -> f64 {
    match kind {
        "commit" => 1.3,
        "title" => 1.2,
        "user" => 1.1,
        "summary" | "report" => 0.9,
        "edit" | "task" | "paste" => 0.8,
        "error" => 0.7,
        "step" | "prompt" => 0.6,
        "read" => 0.5,
        _ => 1.0,
    }
}

pub fn default_db() -> PathBuf {
    if let Some(db) = std::env::var_os("NX_MEMORY_DB").filter(|v| !v.is_empty()) {
        return PathBuf::from(db);
    }
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| sources::home().join(".local/state"));
    state.join("nx/memory/index.sqlite3")
}

fn fnv(parts: &[&str]) -> i64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for part in parts {
        for byte in part.bytes().chain([0u8]) {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash as i64
}

fn seen_key(kind: &str, ts: &str, text: &str, session: &str) -> i64 {
    match kind {
        "edit" | "read" | "title" => fnv(&[kind, session, text]),
        "prompt" => fnv(&[kind, "", text]),
        _ => fnv(&[kind, ts.get(..16).unwrap_or(ts), text]),
    }
}

pub fn chunks(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0;
    for para in text.split("\n\n") {
        let chars: Vec<char> = para.chars().collect();
        let pieces: Vec<String> = if chars.is_empty() {
            vec![String::new()]
        } else {
            chars.chunks(CHUNK).map(|c| c.iter().collect()).collect()
        };
        for piece in pieces {
            let len = piece.chars().count();
            if !cur.is_empty() && cur_len + len > CHUNK {
                out.push(std::mem::take(&mut cur));
                cur_len = 0;
            }
            if cur.is_empty() {
                cur = piece;
                cur_len = len;
            } else {
                cur.push_str("\n\n");
                cur.push_str(&piece);
                cur_len += len + 2;
            }
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

fn ends_at_boundary(hay: &str, needle: &str) -> bool {
    hay == needle
        || (hay.ends_with(needle)
            && (needle.starts_with('/') || hay[..hay.len() - needle.len()].ends_with('/')))
}

pub fn path_match(path: &str, exact: bool, query: &str) -> bool {
    let query = query.trim_start_matches("./");
    if query.is_empty() || path.is_empty() {
        return false;
    }
    ends_at_boundary(path, query) || (!exact && path.contains('/') && ends_at_boundary(query, path))
}

fn expand_home(path: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", sources::home().display()),
        None => path.to_string(),
    }
}

pub fn fold(text: &str) -> String {
    text.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

fn is_busy(err: &rusqlite::Error) -> bool {
    matches!(err, rusqlite::Error::SqliteFailure(e, _) if matches!(e.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked))
}

#[derive(Debug, Default, Serialize)]
pub struct IndexReport {
    pub files: usize,
    pub events: usize,
    pub pending: usize,
    pub removed: usize,
    pub busy: bool,
    pub ms: u128,
}

#[derive(Debug, Default, Clone)]
pub struct SearchRequest {
    pub words: String,
    pub project: Option<String>,
    pub provider: Option<String>,
    pub kinds: Vec<String>,
    pub since: Option<String>,
    pub file: Option<String>,
    pub session: Option<String>,
    pub exclude_session: Option<String>,
    pub branch: Option<String>,
    pub events: bool,
    pub k: usize,
}

#[derive(Debug, Default, Clone)]
pub struct SessionsRequest {
    pub project: Option<String>,
    pub provider: Option<String>,
    pub since: Option<String>,
    pub branch: Option<String>,
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionRow {
    pub id: String,
    pub provider: String,
    pub path: String,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub title: Option<String>,
    pub first_prompt: Option<String>,
    pub messages: i64,
    pub origin: Option<String>,
    pub thread_source: Option<String>,
    pub root_id: String,
    pub first_ts: Option<String>,
    pub last_ts: Option<String>,
    pub modified: String,
}

impl SearchRequest {
    pub fn has_filters(&self) -> bool {
        self.project.is_some()
            || self.provider.is_some()
            || !self.kinds.is_empty()
            || self.since.is_some()
            || self.file.is_some()
            || self.session.is_some()
            || self.branch.is_some()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    #[serde(rename = "ref")]
    pub reference: String,
    pub session: String,
    pub root: String,
    pub root_ref: String,
    pub provider: String,
    pub agent_type: Option<String>,
    pub ts: String,
    pub kind: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub snippet: String,
    pub score: f64,
    #[serde(skip)]
    pub bm25: f64,
}

#[derive(Debug, Default, Serialize)]
pub struct Status {
    pub db: String,
    pub sources: i64,
    pub sessions: HashMap<String, i64>,
    pub events: i64,
    pub pending: usize,
    pub bytes: u64,
    pub last_index: Option<String>,
}

struct Accum {
    first_ts: Option<String>,
    last_ts: Option<String>,
    cwd: Option<String>,
    branch: Option<String>,
    title: Option<String>,
    custom_title: Option<String>,
    boundary: Option<String>,
    first_prompt: Option<String>,
    opening: Option<String>,
    parent: Option<String>,
    origin: Option<String>,
    thread_source: Option<String>,
    messages: i64,
}

impl Accum {
    fn new() -> Self {
        Accum {
            first_ts: None,
            last_ts: None,
            cwd: None,
            branch: None,
            title: None,
            custom_title: None,
            boundary: None,
            first_prompt: None,
            opening: None,
            parent: None,
            origin: None,
            thread_source: None,
            messages: 0,
        }
    }

    fn absorb(&mut self, p: &Parsed) {
        if p.parent.is_some() {
            self.parent = p.parent.clone();
        }
        if self.origin.is_none() {
            self.origin = p.origin.clone();
        }
        if p.thread_source.is_some() {
            self.thread_source = p.thread_source.clone();
        }
        self.messages += i64::from(p.message);
        if let Some(ts) = &p.ts {
            if self.first_ts.is_none() {
                self.first_ts = Some(ts.clone());
            }
            self.last_ts = Some(ts.clone());
            if p.compact_boundary {
                self.boundary = Some(ts.clone());
            }
        }
        for (slot, value) in [
            (&mut self.cwd, &p.cwd),
            (&mut self.branch, &p.branch),
            (&mut self.title, &p.title),
            (&mut self.custom_title, &p.custom_title),
        ] {
            if value.is_some() {
                *slot = value.clone();
            }
        }
        if self.first_prompt.is_none()
            && let Some(doc) = p
                .docs
                .iter()
                .find(|d| matches!(d.kind, "user" | "prompt" | "task"))
        {
            self.first_prompt = Some(clip(doc.text.lines().next().unwrap_or(""), 80));
            let words: Vec<&str> = doc.text.split_whitespace().collect();
            self.opening = Some(clip(&words.join(" "), 200));
        }
    }
}

pub struct Store {
    conn: Connection,
    path: PathBuf,
    ids: std::cell::OnceCell<Vec<String>>,
}

fn provider_name(source: Source) -> &'static str {
    match source {
        Source::Claude | Source::Subagent => "claude",
        Source::Codex => "codex",
    }
}

fn agent_type(file: &SourceFile) -> Option<String> {
    let meta = file.path.with_extension("meta.json");
    let value: Value = serde_json::from_str(&std::fs::read_to_string(meta).ok()?).ok()?;
    let kind = value.get("agentType").and_then(Value::as_str)?;
    Some(match value.get("description").and_then(Value::as_str) {
        Some(d) if !d.is_empty() => format!("{kind}: {d}"),
        _ => kind.to_string(),
    })
}

#[cfg(unix)]
fn private_index(path: &Path) -> std::io::Result<()> {
    use std::fs::{DirBuilder, OpenOptions, Permissions, set_permissions};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

    if let Some(dir) = path.parent() {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    drop(
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?,
    );
    set_permissions(path, Permissions::from_mode(0o600))?;
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", path.display()));
        match set_permissions(&sidecar, Permissions::from_mode(0o600)) {
            Err(gone) if gone.kind() == std::io::ErrorKind::NotFound => {}
            other => other?,
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn private_index(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    Ok(())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        private_index(path)?;
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(10))?;
        conn.query_row("pragma journal_mode=wal", [], |_| Ok(()))?;
        conn.execute_batch("pragma synchronous=normal;")?;
        conn.execute_batch(SCHEMA)?;
        conn.create_scalar_function(
            "path_match",
            3,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| {
                let path: String = ctx.get(0)?;
                let exact: bool = ctx.get(1)?;
                let query: String = ctx.get(2)?;
                Ok(path_match(&path, exact, &query))
            },
        )?;
        let mut store = Store {
            conn,
            path: path.to_path_buf(),
            ids: std::cell::OnceCell::new(),
        };
        store.rebuild_if_parser_changed()?;
        Ok(store)
    }

    fn rebuild_if_parser_changed(&mut self) -> Result<()> {
        let version = |conn: &Connection| -> rusqlite::Result<Option<String>> {
            conn.query_row(
                "select value from meta where key = 'parser_version'",
                [],
                |r| r.get(0),
            )
            .optional()
        };
        if version(&self.conn)?.as_deref() == Some(PARSER_VERSION) {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rebuilt = version(&tx)?.as_deref() != Some(PARSER_VERSION);
        if rebuilt {
            tx.execute_batch(
                "drop table if exists events_fts; drop table if exists sources; drop table if exists sessions;
                 drop table if exists events; drop table if exists event_files; drop table if exists seen;",
            )?;
            tx.execute_batch(SCHEMA)?;
            tx.execute(
                "insert or replace into meta (key, value) values ('parser_version', ?1)",
                [PARSER_VERSION],
            )?;
        }
        tx.commit()?;
        if rebuilt {
            let _ = self.conn.execute_batch("vacuum");
        }
        Ok(())
    }

    fn purge_missing(&mut self) -> Result<usize> {
        let gone: Vec<(String, String)> = {
            let mut stmt = self.conn.prepare("select path, session_id from sources")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<Vec<(String, String)>>>()?
                .into_iter()
                .filter(|(path, _)| matches!(Path::new(path).try_exists(), Ok(false)))
                .collect()
        };
        for (path, session) in &gone {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            Self::purge_session(&tx, session)?;
            tx.execute("delete from sources where path = ?1", [path])?;
            let others: i64 = tx.query_row(
                "select count(*) from sources where session_id = ?1",
                [session],
                |r| r.get(0),
            )?;
            if others == 0 {
                tx.execute("delete from sessions where id = ?1", [session])?;
            } else {
                tx.execute(
                    "update sources set offset = 0, line = 0, size = -1, state = null where session_id = ?1",
                    [session],
                )?;
            }
            tx.commit()?;
        }
        Ok(gone.len())
    }

    pub fn set_busy_timeout(&self, timeout: Duration) -> Result<()> {
        self.conn.busy_timeout(timeout)?;
        Ok(())
    }

    fn known_sizes(&self) -> Result<HashMap<String, i64>> {
        let mut stmt = self.conn.prepare("select path, size from sources")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn stale(&self, roots: &Roots) -> Result<Vec<SourceFile>> {
        let known = self.known_sizes()?;
        Ok(sources::discover(roots)
            .into_iter()
            .filter(|f| known.get(&f.path.to_string_lossy().into_owned()) != Some(&(f.size as i64)))
            .collect())
    }

    pub fn index(&mut self, roots: &Roots, budget: Option<Duration>) -> Result<IndexReport> {
        let start = Instant::now();
        let mut report = IndexReport::default();
        match self.purge_missing() {
            Ok(n) => report.removed = n,
            Err(err) if err.downcast_ref::<rusqlite::Error>().is_some_and(is_busy) => {
                report.busy = true;
            }
            Err(err) => return Err(err),
        }
        let stale = self.stale(roots)?;
        for (n, file) in stale.iter().enumerate() {
            if budget.is_some_and(|b| start.elapsed() > b) {
                report.pending = stale.len() - n;
                break;
            }
            match self.index_file(file) {
                Ok(added) => {
                    report.files += 1;
                    report.events += added;
                }
                Err(err) if err.downcast_ref::<rusqlite::Error>().is_some_and(is_busy) => {
                    report.busy = true;
                    report.pending = stale.len() - n;
                    break;
                }
                Err(err) if err.downcast_ref::<std::io::Error>().is_some() => continue,
                Err(err) => return Err(err),
            }
        }
        if report.files > 0 {
            let now = format!(
                "{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_secs()
            );
            let _ = self.conn.execute(
                "insert or replace into meta (key, value) values ('last_index', ?1)",
                [now],
            );
        }
        report.ms = start.elapsed().as_millis();
        Ok(report)
    }

    fn purge_session(tx: &rusqlite::Transaction, session: &str) -> Result<()> {
        let mut stmt = tx.prepare("select id, kind, ts, text from events where session_id = ?1")?;
        let rows: Vec<(i64, String, Option<String>, String)> = stmt
            .query_map([session], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (id, kind, ts, text) in rows {
            tx.execute(
                "insert into events_fts (events_fts, rowid, text) values ('delete', ?1, ?2)",
                params![id, text],
            )?;
            tx.execute(
                "delete from seen where hash = ?1",
                [seen_key(&kind, ts.as_deref().unwrap_or(""), &text, session)],
            )?;
            tx.execute("delete from event_files where event_id = ?1", [id])?;
        }
        tx.execute("delete from events where session_id = ?1", [session])?;
        Ok(())
    }

    fn index_file(&mut self, file: &SourceFile) -> Result<usize> {
        let path_key = file.path.to_string_lossy().into_owned();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stored: Option<(i64, i64, i64, Option<String>)> = tx
            .query_row(
                "select offset, line, size, state from sources where path = ?1",
                [&path_key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let compressed = sources::is_compressed(&file.path);
        let mut rewritten = false;
        let (mut offset, mut line, mut state) = match stored {
            Some((o, l, size, s)) => {
                rewritten = compressed && size != file.size as i64 && o > 0;
                (
                    o as u64,
                    l,
                    s.and_then(|s| serde_json::from_str::<State>(&s).ok())
                        .unwrap_or_default(),
                )
            }
            None => (0, 0, State::default()),
        };
        if rewritten || (!compressed && offset > file.size) {
            Self::purge_session(&tx, &file.session_id)?;
            tx.execute(
                "update sessions set messages = 0, first_prompt = null where id = ?1",
                [&file.session_id],
            )?;
            offset = 0;
            line = 0;
            state = State::default();
        }
        let mut reader = sources::reader(&file.path, offset)?;
        let mut acc = Accum::new();
        let mut added = 0;
        let mut buf = Vec::new();
        {
            let mut insert_event = tx.prepare_cached(
                "insert into events (session_id, line, byte_offset, ts, kind, text) values (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            let mut insert_fts =
                tx.prepare_cached("insert into events_fts (rowid, text) values (?1, ?2)")?;
            let mut insert_seen =
                tx.prepare_cached("insert or ignore into seen (hash) values (?1)")?;
            let mut insert_file = tx.prepare_cached(
                "insert into event_files (event_id, path, exact) values (?1, ?2, ?3)",
            )?;
            loop {
                buf.clear();
                let n = reader.read_until(b'\n', &mut buf)?;
                if n == 0 || buf.last() != Some(&b'\n') {
                    break;
                }
                let at = offset;
                offset += n as u64;
                line += 1;
                if n > MAX_LINE {
                    continue;
                }
                let Ok(row) = serde_json::from_slice::<Value>(&buf) else {
                    continue;
                };
                let parsed = match file.source {
                    Source::Codex => parse::codex_row(&row, &mut state),
                    source => parse::claude_row(&row, source, &mut state),
                }
                .masked();
                acc.absorb(&parsed);
                let ts = acc.last_ts.clone().unwrap_or_default();
                let mut put = |kind: &str, text: &str| -> Result<Option<i64>> {
                    if insert_seen.execute([seen_key(kind, &ts, text, &file.session_id)])? == 0 {
                        return Ok(None);
                    }
                    insert_event.execute(params![
                        file.session_id,
                        line,
                        at as i64,
                        ts,
                        kind,
                        text
                    ])?;
                    let id = tx.last_insert_rowid();
                    insert_fts.execute(params![id, text])?;
                    Ok(Some(id))
                };
                for doc in &parsed.docs {
                    let parts = chunks(doc.text.trim());
                    let keep = if doc.kind == "prompt" { 1 } else { parts.len() };
                    for part in parts.into_iter().take(keep) {
                        if put(doc.kind, &part)?.is_some() {
                            added += 1;
                        }
                    }
                }
                for op in &parsed.files {
                    if let Some(id) = put(op.kind, &op.path)? {
                        insert_file.execute(params![id, op.path, op.exact])?;
                        added += 1;
                    }
                }
                for title in [&parsed.title, &parsed.custom_title].into_iter().flatten() {
                    if put("title", title)?.is_some() {
                        added += 1;
                    }
                }
            }
        }
        let provider = provider_name(file.source);
        let path_str = file.path.to_string_lossy();
        tx.execute(
            "insert into sessions (id, provider, path, root_id, agent_type) values (?1, ?2, ?3, ?4, ?5)
             on conflict(id) do update set path = excluded.path",
            params![file.session_id, provider, path_str, file.root_id, if file.source == Source::Subagent { agent_type(file) } else { None }],
        )?;
        let codex_title = if file.source == Source::Codex {
            acc.first_prompt.clone()
        } else {
            None
        };
        tx.execute(
            "update sessions set
                cwd = coalesce(?2, cwd), branch = coalesce(?3, branch),
                title = coalesce(?4, title, ?5), custom_title = coalesce(?6, custom_title),
                first_ts = coalesce(first_ts, ?7), last_ts = coalesce(?8, last_ts), boundary = coalesce(?9, boundary)
             where id = ?1",
            params![file.session_id, acc.cwd, acc.branch, acc.title, codex_title, acc.custom_title, acc.first_ts, acc.last_ts, acc.boundary],
        )?;
        let origin = if file.source == Source::Subagent {
            Some("subagent".to_string())
        } else {
            acc.origin.clone()
        };
        tx.execute(
            "update sessions set
                origin = coalesce(origin, ?2), thread_source = coalesce(?3, thread_source),
                first_prompt = coalesce(first_prompt, ?4), messages = messages + ?5
             where id = ?1",
            params![
                file.session_id,
                origin,
                acc.thread_source,
                acc.opening,
                acc.messages
            ],
        )?;
        if let Some(parent) = &acc.parent {
            tx.execute(
                "update sessions set root_id = ?2 where id = ?1",
                params![file.session_id, parent],
            )?;
        }
        tx.execute(
            "insert or replace into sources (path, provider, session_id, size, mtime, offset, line, state)
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![path_key, provider, file.session_id, file.size as i64, file.mtime, offset as i64, line, serde_json::to_string(&state)?],
        )?;
        tx.commit()?;
        Ok(added)
    }

    fn filters(&self, req: &SearchRequest, sql: &mut String, args: &mut Vec<Sql>) {
        if let Some(project) = &req.project {
            let project = expand_home(project.trim_end_matches('/'));
            sql.push_str(" and (s.cwd = ? or substr(s.cwd, 1, length(?) + 1) = ? || '/')");
            args.extend([
                Sql::Text(project.clone()),
                Sql::Text(project.clone()),
                Sql::Text(project),
            ]);
        }
        if let Some(provider) = &req.provider {
            sql.push_str(" and s.provider = ?");
            args.push(Sql::Text(provider.clone()));
        }
        if let Some(branch) = &req.branch {
            sql.push_str(" and instr(lower(s.branch), lower(?)) > 0");
            args.push(Sql::Text(branch.clone()));
        }
        if !req.kinds.is_empty() {
            sql.push_str(&format!(
                " and e.kind in ({})",
                vec!["?"; req.kinds.len()].join(",")
            ));
            args.extend(req.kinds.iter().map(|k| Sql::Text(k.clone())));
        }
        if let Some(since) = &req.since {
            sql.push_str(" and e.ts >= ?");
            args.push(Sql::Text(since.clone()));
        }
        if let Some(session) = &req.session {
            sql.push_str(
                " and (substr(s.id, 1, length(?)) = ? or substr(s.root_id, 1, length(?)) = ?)",
            );
            args.extend([0, 1, 2, 3].map(|_| Sql::Text(session.clone())));
        }
        if let Some(file) = &req.file {
            sql.push_str(
                " and s.root_id in (select s2.root_id from event_files f join events e2 on e2.id = f.event_id
                  join sessions s2 on s2.id = e2.session_id where path_match(f.path, f.exact, ?))",
            );
            args.push(Sql::Text(expand_home(file)));
        }
        if let Some(current) = &req.exclude_session {
            sql.push_str(
                " and not (s.root_id = ? and coalesce(e.ts, '') >= coalesce((select boundary from sessions where id = ?), ''))",
            );
            args.extend([Sql::Text(current.clone()), Sql::Text(current.clone())]);
        }
    }

    fn total(&self) -> Result<f64> {
        let max: Option<i64> = self
            .conn
            .query_row("select max(id) from events", [], |r| r.get(0))?;
        Ok(max.unwrap_or(1).max(1) as f64)
    }

    fn df(&self, word: &str) -> Result<f64> {
        let n: i64 = self.conn.query_row(
            "select count(*) from events_fts where events_fts match ?1",
            [query::fts(word)],
            |r| r.get(0),
        )?;
        Ok(n as f64)
    }

    fn rows(&self, sql: &str, args: Vec<Sql>) -> Result<Vec<Hit>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params_from_iter(args), |r| {
            let session: String = r.get(0)?;
            let line: i64 = r.get(1)?;
            Ok(Hit {
                reference: line.to_string(),
                root_ref: String::new(),
                session,
                ts: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                kind: r.get(3)?,
                snippet: r.get(4)?,
                bm25: r.get(5)?,
                root: r.get(6)?,
                cwd: r.get(7)?,
                title: r.get(8)?,
                provider: r.get(9)?,
                agent_type: r.get(10)?,
                score: 0.0,
            })
        })?;
        let mut hits: Vec<Hit> = rows.collect::<rusqlite::Result<_>>()?;
        for hit in hits.iter_mut() {
            hit.reference = format!("{}:{}", self.short_id(&hit.session), hit.reference);
            hit.root_ref = self.short_id(&hit.root);
        }
        Ok(hits)
    }

    pub fn short_id(&self, id: &str) -> String {
        let ids = self.ids.get_or_init(|| {
            self.conn
                .prepare("select id from sessions order by id")
                .and_then(|mut stmt| {
                    stmt.query_map([], |r| r.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<String>>>()
                })
                .unwrap_or_default()
        });
        let shared = |other: &String| {
            id.chars()
                .zip(other.chars())
                .take_while(|(a, b)| a == b)
                .count()
        };
        let at = ids.partition_point(|x| x.as_str() < id);
        let neighbours = [at.checked_sub(1), Some(at), Some(at + 1)];
        let longest = neighbours
            .into_iter()
            .flatten()
            .filter_map(|i| ids.get(i))
            .filter(|other| other.as_str() != id)
            .map(shared)
            .max()
            .unwrap_or(0);
        id.chars().take((longest + 1).max(8)).collect()
    }

    pub fn search(&self, req: &SearchRequest) -> Result<Vec<Hit>> {
        let terms = query::terms(&req.words);
        if terms.is_empty() {
            return if req.file.is_some() {
                self.file_sessions(req)
            } else if req.has_filters() {
                self.filter_sessions(req)
            } else {
                Ok(Vec::new())
            };
        }
        let words = query::words(&terms);
        let total = self.total()?;
        let mut idf = HashMap::new();
        for w in &words {
            let df = self.df(w)?;
            idf.insert(w.clone(), (1.0 + (total - df + 0.5) / (df + 0.5)).ln());
        }
        let expr = words
            .iter()
            .map(|w| query::fts(w))
            .collect::<Vec<_>>()
            .join(" OR ");
        let mut sql = String::from(
            "select e.session_id, e.line, e.ts, e.kind, e.text, bm25(events_fts), s.root_id, s.cwd,
                    coalesce(s.custom_title, s.title), s.provider, s.agent_type
             from events_fts join events e on e.id = events_fts.rowid join sessions s on s.id = e.session_id
             where events_fts match ?",
        );
        let mut args = vec![Sql::Text(expr)];
        self.filters(req, &mut sql, &mut args);
        sql.push_str(&format!(" order by bm25(events_fts) limit {CANDIDATES}"));
        let mut hits = self.rows(&sql, args)?;
        let patterns: HashMap<&String, regex::Regex> =
            words.iter().map(|w| (w, query::pattern(w))).collect();
        for hit in hits.iter_mut() {
            let folded = fold(&hit.snippet);
            hit.score = score(&terms, &folded, &patterns, &idf);
            hit.bm25 *= weight(&hit.kind);
            hit.snippet = snippet(&hit.snippet, &folded, patterns.values());
        }
        hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.bm25.total_cmp(&b.bm25)));
        Ok(shape(hits, req))
    }

    fn filter_sessions(&self, req: &SearchRequest) -> Result<Vec<Hit>> {
        let mut sql = String::from(
            "select e.session_id, e.line, e.ts, e.kind, e.text, 0.0, s.root_id, s.cwd,
                    coalesce(s.custom_title, s.title), s.provider, s.agent_type
             from events e join sessions s on s.id = e.session_id where 1 = 1",
        );
        let mut args = Vec::new();
        self.filters(req, &mut sql, &mut args);
        if req.kinds.is_empty() {
            sql.push_str(&format!(
                " and e.kind in ({})",
                LISTED_KINDS.map(|k| format!("'{k}'")).join(",")
            ));
        }
        sql.push_str(" order by s.last_ts desc, e.line asc limit 20000");
        let mut hits = self.rows(&sql, args)?;
        for hit in hits.iter_mut() {
            hit.snippet = clip(
                &hit.snippet.split_whitespace().collect::<Vec<_>>().join(" "),
                SNIPPET,
            );
        }
        Ok(shape(hits, req))
    }

    fn file_sessions(&self, req: &SearchRequest) -> Result<Vec<Hit>> {
        let mut sql = String::from(
            "select e.session_id, e.line, e.ts, e.kind, e.text, 0.0, s.root_id, s.cwd,
                    coalesce(s.custom_title, s.title), s.provider, s.agent_type
             from event_files f join events e on e.id = f.event_id join sessions s on s.id = e.session_id
             where path_match(f.path, f.exact, ?)",
        );
        let file = expand_home(req.file.as_deref().unwrap_or(""));
        let mut args = vec![Sql::Text(file)];
        let without_file = SearchRequest {
            file: None,
            ..req.clone()
        };
        self.filters(&without_file, &mut sql, &mut args);
        sql.push_str(" order by (e.kind = 'edit') desc, e.ts desc limit 2000");
        let mut hits = self.rows(&sql, args)?;
        for hit in hits.iter_mut() {
            hit.score = if hit.kind == "edit" { 2.0 } else { 1.0 };
        }
        Ok(shape(hits, req))
    }

    pub fn sessions(&self, req: &SessionsRequest) -> Result<Vec<SessionRow>> {
        let mut sql = String::from(
            "select s.id, s.provider, s.path, s.cwd, s.branch, coalesce(s.custom_title, s.title), s.first_prompt,
                    s.messages, coalesce(s.origin, case when s.provider = 'claude' and s.root_id = s.id then 'cli' end),
                    s.thread_source, s.root_id, s.first_ts, s.last_ts,
                    strftime('%Y-%m-%dT%H:%M:%SZ', m.mtime, 'unixepoch')
             from sessions s
             join (select session_id, max(mtime) as mtime from sources group by session_id) m on m.session_id = s.id
             where 1 = 1",
        );
        let mut args: Vec<Sql> = Vec::new();
        if let Some(provider) = &req.provider {
            sql.push_str(" and s.provider = ?");
            args.push(Sql::Text(provider.clone()));
        }
        if let Some(branch) = &req.branch {
            sql.push_str(" and instr(lower(s.branch), lower(?)) > 0");
            args.push(Sql::Text(branch.clone()));
        }
        if req.ids.is_empty() {
            if let Some(project) = &req.project {
                let project = expand_home(project.trim_end_matches('/'));
                sql.push_str(" and (s.cwd = ? or substr(s.cwd, 1, length(?) + 1) = ? || '/')");
                args.extend([0, 1, 2].map(|_| Sql::Text(project.clone())));
            }
            if let Some(since) = &req.since {
                sql.push_str(" and strftime('%Y-%m-%dT%H:%M:%S', m.mtime, 'unixepoch') >= ?");
                args.push(Sql::Text(since.clone()));
            }
        } else {
            let any = vec!["substr(s.id, 1, length(?)) = ?"; req.ids.len()].join(" or ");
            sql.push_str(&format!(" and ({any})"));
            for id in &req.ids {
                args.extend([Sql::Text(id.clone()), Sql::Text(id.clone())]);
            }
        }
        sql.push_str(" order by m.mtime desc, s.id");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(args), |r| {
            Ok(SessionRow {
                id: r.get(0)?,
                provider: r.get(1)?,
                path: r.get(2)?,
                cwd: r.get(3)?,
                branch: r.get(4)?,
                title: r.get(5)?,
                first_prompt: r.get(6)?,
                messages: r.get(7)?,
                origin: r.get(8)?,
                thread_source: r.get(9)?,
                root_id: r.get(10)?,
                first_ts: r.get(11)?,
                last_ts: r.get(12)?,
                modified: r.get(13)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn status(&self, roots: &Roots) -> Result<Status> {
        let count = |sql: &str| -> Result<i64> { Ok(self.conn.query_row(sql, [], |r| r.get(0))?) };
        let mut sessions = HashMap::new();
        let mut stmt = self
            .conn
            .prepare("select provider, count(*) from sessions group by provider")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (k, v) = row?;
            sessions.insert(k, v);
        }
        let last: Option<String> = self
            .conn
            .query_row("select value from meta where key = 'last_index'", [], |r| {
                r.get(0)
            })
            .optional()?;
        let bytes = ["", "-wal"]
            .iter()
            .filter_map(|s| std::fs::metadata(format!("{}{s}", self.path.display())).ok())
            .map(|m| m.len())
            .sum();
        Ok(Status {
            db: self.path.display().to_string(),
            sources: count("select count(*) from sources")?,
            sessions,
            events: count("select count(*) from events")?,
            pending: self.stale(roots)?.len(),
            bytes,
            last_index: last,
        })
    }

    pub fn session_info(&self, prefix: &str) -> Result<SessionInfo> {
        let mut stmt = self.conn.prepare(
            "select id, provider, path, root_id, agent_type, cwd, branch, coalesce(custom_title, title), first_ts, last_ts
             from sessions where substr(id, 1, length(?1)) = ?1 limit 5",
        )?;
        let found: Vec<SessionInfo> = stmt
            .query_map([prefix], |r| {
                Ok(SessionInfo {
                    id: r.get(0)?,
                    provider: r.get(1)?,
                    path: r.get(2)?,
                    root_id: r.get(3)?,
                    agent_type: r.get(4)?,
                    cwd: r.get(5)?,
                    branch: r.get(6)?,
                    title: r.get(7)?,
                    first_ts: r.get(8)?,
                    last_ts: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        match found.len() {
            0 => Err(format!("no session starts with {prefix}").into()),
            1 => Ok(found.into_iter().next().unwrap()),
            _ => Err(format!(
                "{prefix} matches several sessions: {}",
                found
                    .iter()
                    .map(|s| s.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .into()),
        }
    }

    pub fn subagents(&self, root: &str) -> Result<Vec<(String, Option<String>)>> {
        let mut stmt = self.conn.prepare(
            "select id, agent_type from sessions where root_id = ?1 and id != ?1 order by first_ts",
        )?;
        let rows = stmt.query_map([root], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[derive(Debug, Clone)]
pub struct SessionInfo {
    pub id: String,
    pub provider: String,
    pub path: String,
    pub root_id: String,
    pub agent_type: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub title: Option<String>,
    pub first_ts: Option<String>,
    pub last_ts: Option<String>,
}

fn score(
    terms: &[Term],
    folded: &str,
    patterns: &HashMap<&String, regex::Regex>,
    idf: &HashMap<String, f64>,
) -> f64 {
    terms
        .iter()
        .map(|t| {
            if patterns[&t.full].is_match(folded) {
                idf[&t.full]
            } else if patterns[&t.stem].is_match(folded) {
                idf[&t.stem]
            } else {
                0.0
            }
        })
        .sum()
}

fn shape(hits: Vec<Hit>, req: &SearchRequest) -> Vec<Hit> {
    let k = if req.k == 0 { 8 } else { req.k };
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for hit in hits {
        let key = if req.events {
            format!(
                "{}\0{}\0{}",
                hit.session,
                hit.ts.get(..16).unwrap_or(&hit.ts),
                hit.kind
            )
        } else {
            hit.root.clone()
        };
        if seen.contains(&key) || seen.contains(&hit.reference) {
            continue;
        }
        seen.insert(key);
        seen.insert(hit.reference.clone());
        out.push(hit);
        if out.len() == k {
            break;
        }
    }
    out
}

pub fn snippet<'a>(
    text: &str,
    folded: &str,
    patterns: impl Iterator<Item = &'a regex::Regex>,
) -> String {
    let chars: Vec<char> = text.chars().collect();
    let byte_to_char: HashMap<usize, usize> = folded
        .char_indices()
        .enumerate()
        .map(|(i, (b, _))| (b, i))
        .collect();
    let mut found: Vec<(usize, usize)> = Vec::new();
    for (id, rx) in patterns.enumerate() {
        for m in rx.find_iter(folded).take(50) {
            if let Some(&at) = byte_to_char.get(&m.start()) {
                found.push((at, id));
            }
        }
    }
    found.sort();
    let mut best = (0usize, 0usize);
    for &(at, _) in &found {
        let start = at.saturating_sub(SNIPPET / 4);
        let distinct: HashSet<usize> = found
            .iter()
            .filter(|(p, _)| *p >= start && *p < start + SNIPPET)
            .map(|(_, i)| *i)
            .collect();
        if distinct.len() > best.1 {
            best = (start, distinct.len());
        }
    }
    let start = best.0.min(chars.len());
    let end = (start + SNIPPET).min(chars.len());
    let body: String = chars[start..end].iter().collect();
    let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
    format!(
        "{}{body}{}",
        if start > 0 { "…" } else { "" },
        if end < chars.len() { "…" } else { "" }
    )
}
