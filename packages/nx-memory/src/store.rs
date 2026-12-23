use crate::parse::{self, Parsed, Source, State, clip};
use crate::query::{self, Term};
use crate::sources::{self, Roots, SourceFile};
use rusqlite::functions::FunctionFlags;
use rusqlite::types::Value as Sql;
use rusqlite::{
    Connection, ErrorCode, OptionalExtension, TransactionBehavior, named_params, params,
    params_from_iter,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub const MAX_LINE: usize = 32 << 20;
const CHUNK: usize = 1500;
const BATCH_FILES: usize = 32;
const BATCH_TIME: Duration = Duration::from_millis(20);
const CANDIDATES: usize = 400;
const SNIPPET: usize = 200;
const PARSER_VERSION: &str = "6";
const LISTED_KINDS: [&str; 4] = ["user", "prompt", "task", "title"];

const SCHEMA: &str = "
create table if not exists sources (
    path text primary key, provider text not null, session_id text not null,
    size integer not null, mtime integer not null, offset integer not null, line integer not null, state text
);
create index if not exists sources_session_mtime on sources(session_id, mtime);
create table if not exists sessions (
    id text primary key, provider text not null, path text not null, root_id text not null, agent_type text,
    cwd text, branch text, title text, custom_title text, first_ts text, last_ts text, boundary text,
    origin text, thread_source text, first_prompt text, messages integer not null default 0
);
create index if not exists sessions_root on sessions(root_id);
create index if not exists sessions_latest on sessions(last_ts desc);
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
    split_chunks(text, false)
}

fn split_chunks(text: &str, first_only: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0;
    for mut para in text.split("\n\n") {
        loop {
            let (end, len) = if para.len() > CHUNK
                && let Some((at, _)) = para.char_indices().nth(CHUNK)
            {
                (at, CHUNK)
            } else {
                (para.len(), para.chars().count())
            };
            if !cur.is_empty() && cur_len + len > CHUNK {
                out.push(std::mem::take(&mut cur));
                if first_only {
                    return out;
                }
                cur_len = 0;
            }
            if !cur.is_empty() {
                cur.push_str("\n\n");
                cur_len += 2;
            }
            cur.push_str(&para[..end]);
            cur_len += len;
            para = &para[end..];
            if para.is_empty() {
                break;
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

fn id_glob(prefix: &str) -> String {
    let literal = prefix
        .replace('[', "[[]")
        .replace('*', "[*]")
        .replace('?', "[?]");
    format!("{literal}*")
}

fn prefix_end(prefix: &str) -> Option<String> {
    let mut end = prefix.trim_end_matches(char::MAX).to_string();
    let last = end.pop()?;
    end.push(char::from_u32(last as u32 + 1).unwrap_or('\u{e000}'));
    Some(end)
}

pub fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    // Match offsets are character positions in the original, even for İ.
    let mut folded = String::with_capacity(text.len());
    for c in text.chars() {
        folded.push(if c.is_ascii() {
            c.to_ascii_lowercase()
        } else {
            c.to_lowercase().next().unwrap_or(c)
        });
    }
    folded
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
    fn limit(&self) -> usize {
        if self.k == 0 { 8 } else { self.k }
    }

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
                let path = ctx.get_raw(0).as_str()?;
                let exact: bool = ctx.get(1)?;
                let query = ctx.get_raw(2).as_str()?;
                Ok(path_match(path, exact, query))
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

    fn purge_missing(&mut self, gone: &[(String, String)]) -> Result<usize> {
        let mut pending = gone.iter().peekable();
        while pending.peek().is_some() {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let start = Instant::now();
            for (path, session) in pending.by_ref().take(BATCH_FILES) {
                Self::purge_session(&tx, session)?;
                tx.prepare_cached("delete from sources where path = ?1")?
                    .execute([path])?;
                let shared: bool = tx
                    .prepare_cached("select exists(select 1 from sources where session_id = ?1)")?
                    .query_row([session], |r| r.get(0))?;
                if shared {
                    tx.prepare_cached(
                        "update sources set offset = 0, line = 0, size = -1, state = null where session_id = ?1",
                    )?.execute([session])?;
                } else {
                    tx.prepare_cached("delete from sessions where id = ?1")?
                        .execute([session])?;
                }
                if start.elapsed() >= BATCH_TIME {
                    break;
                }
            }
            tx.commit()?;
        }
        Ok(gone.len())
    }

    pub fn set_busy_timeout(&self, timeout: Duration) -> Result<()> {
        self.conn.busy_timeout(timeout)?;
        Ok(())
    }

    fn stale<'a>(
        &self,
        files: &'a [SourceFile],
        mut missing: Option<&mut Vec<(String, String)>>,
    ) -> Result<Vec<&'a SourceFile>> {
        let by_path: HashMap<_, _> = files
            .iter()
            .enumerate()
            .map(|(i, file)| (file.path.as_os_str().as_encoded_bytes(), i))
            .collect();
        let mut stale = vec![true; files.len()];
        let mut stmt = self
            .conn
            .prepare("select path, size, session_id from sources")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let path = row.get_ref(0)?;
            if let Some(&i) = by_path.get(path.as_bytes()?) {
                stale[i] = row.get::<_, i64>(1)? != files[i].size as i64;
            } else if let Some(gone) = &mut missing
                && matches!(Path::new(path.as_str()?).try_exists(), Ok(false))
            {
                gone.push((row.get(0)?, row.get(2)?));
            }
        }
        Ok(files
            .iter()
            .zip(stale)
            .filter_map(|(file, keep)| keep.then_some(file))
            .collect())
    }

    pub fn index(&mut self, roots: &Roots, budget: Option<Duration>) -> Result<IndexReport> {
        let start = Instant::now();
        self.ids.take();
        let mut report = IndexReport::default();
        let files = sources::scan(roots);
        let mut gone = Vec::new();
        let mut stale = self.stale(&files, Some(&mut gone))?;
        if !gone.is_empty() {
            match self.purge_missing(&gone) {
                Ok(n) => report.removed = n,
                Err(err) if err.downcast_ref::<rusqlite::Error>().is_some_and(is_busy) => {
                    report.busy = true;
                }
                Err(err) => return Err(err),
            }
            stale = self.stale(&files, None)?;
        }
        stale.sort_by_key(|file| std::cmp::Reverse(file.mtime));
        let expired = || budget.is_some_and(|b| start.elapsed() > b);
        let mut pending = stale.as_slice();
        while !pending.is_empty() && !expired() {
            match self.index_batch(pending, &mut report, expired) {
                Ok(consumed) => pending = &pending[consumed..],
                Err(err) if err.downcast_ref::<rusqlite::Error>().is_some_and(is_busy) => {
                    report.busy = true;
                    break;
                }
                Err(err) => return Err(err),
            }
        }
        report.pending = pending.len();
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

    fn index_batch(
        &mut self,
        files: &[&SourceFile],
        report: &mut IndexReport,
        expired: impl Fn() -> bool,
    ) -> Result<usize> {
        let mut tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let start = Instant::now();
        let (mut consumed, mut indexed, mut events) = (0, 0, 0);
        for file in files.iter().take(BATCH_FILES) {
            match Self::index_file(&mut tx, file) {
                Ok(added) => {
                    indexed += 1;
                    events += added;
                }
                Err(err) if err.downcast_ref::<std::io::Error>().is_some() => {}
                Err(err) => return Err(err),
            }
            consumed += 1;
            if expired() || start.elapsed() >= BATCH_TIME {
                break;
            }
        }
        tx.commit()?;
        report.files += indexed;
        report.events += events;
        Ok(consumed)
    }

    fn purge_session(tx: &Connection, session: &str) -> Result<()> {
        let mut events =
            tx.prepare_cached("select id, kind, ts, text from events where session_id = ?1")?;
        let mut remove_fts = tx.prepare_cached(
            "insert into events_fts (events_fts, rowid, text) values ('delete', ?1, ?2)",
        )?;
        let mut remove_seen = tx.prepare_cached("delete from seen where hash = ?1")?;
        let mut rows = events.query([session])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let kind = row.get_ref(1)?.as_str()?;
            let ts = row.get_ref(2)?.as_str_or_null()?.unwrap_or("");
            let text = row.get_ref(3)?.as_str()?;
            remove_fts.execute(params![id, text])?;
            remove_seen.execute([seen_key(kind, ts, text, session)])?;
        }
        tx.prepare_cached("delete from event_files where event_id in (select id from events where session_id = ?1)")?.execute([session])?;
        tx.prepare_cached("delete from events where session_id = ?1")?
            .execute([session])?;
        Ok(())
    }

    fn index_file(tx: &mut rusqlite::Transaction<'_>, file: &SourceFile) -> Result<usize> {
        let path_key = file.path.to_string_lossy();
        let stored: Option<(i64, i64, i64, Option<String>)> = tx
            .prepare_cached("select offset, line, size, state from sources where path = ?1")?
            .query_row([&path_key], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?;
        let compressed = sources::is_compressed(&file.path);
        let (offset, line, state, rewritten) = match stored {
            Some((o, _, size, _))
                if (compressed && size != file.size as i64 && o > 0)
                    || (!compressed && o as u64 > file.size) =>
            {
                (0, 0, State::default(), true)
            }
            Some((o, l, _, s)) => (
                o as u64,
                l,
                s.and_then(|s| serde_json::from_str::<State>(&s).ok())
                    .unwrap_or_default(),
                false,
            ),
            None => (0, 0, State::default(), false),
        };
        let mut reader = sources::reader(&file.path, offset)?;
        const MAX_BUFFER: usize = 64 << 10;
        let mut buffer = Vec::new();
        let remaining = file.size.saturating_sub(offset);
        if !compressed && remaining < MAX_BUFFER as u64 {
            buffer.reserve(remaining as usize + 1);
            if reader
                .by_ref()
                .take(MAX_BUFFER as u64)
                .read_to_end(&mut buffer)?
                < MAX_BUFFER
            {
                return Self::write_file(
                    tx,
                    file,
                    &mut buffer.as_slice(),
                    offset,
                    line,
                    state,
                    rewritten,
                );
            }
        }
        let save = tx.savepoint()?;
        let mut stream = buffer.as_slice().chain(reader);
        let result = Self::write_file(&save, file, &mut stream, offset, line, state, rewritten);
        if result.is_ok() {
            save.commit()?;
        } else {
            save.finish()?;
        }
        result
    }

    fn write_file(
        tx: &Connection,
        file: &SourceFile,
        reader: &mut dyn BufRead,
        mut offset: u64,
        mut line: i64,
        mut state: State,
        rewritten: bool,
    ) -> Result<usize> {
        if rewritten {
            Self::purge_session(tx, &file.session_id)?;
            tx.prepare_cached(
                "update sessions set messages = 0, first_prompt = null where id = ?1",
            )?
            .execute([&file.session_id])?;
        }
        let path_key = file.path.to_string_lossy();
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
                let ts = acc.last_ts.as_deref().unwrap_or_default();
                let mut put = |kind: &str, text: &str| -> Result<Option<i64>> {
                    if insert_seen.execute([seen_key(kind, ts, text, &file.session_id)])? == 0 {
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
                    let text = doc.text.trim();
                    if text.len() <= CHUNK {
                        if !text.is_empty() && put(doc.kind, text)?.is_some() {
                            added += 1;
                        }
                    } else {
                        for part in split_chunks(text, doc.kind == "prompt") {
                            if put(doc.kind, &part)?.is_some() {
                                added += 1;
                            }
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
        let codex_title = (file.source == Source::Codex)
            .then_some(acc.first_prompt.as_deref())
            .flatten();
        let origin = if file.source == Source::Subagent {
            Some("subagent")
        } else {
            acc.origin.as_deref()
        };
        tx.prepare_cached(
            "insert into sessions (id, provider, path, root_id, agent_type, cwd, branch, title, custom_title,
                                  first_ts, last_ts, boundary, origin, thread_source, first_prompt, messages)
             values (:id, :provider, :path, coalesce(:parent, :root), :agent, :cwd, :branch, coalesce(:title, :codex),
                     :custom, :first, :last, :boundary, :origin, :thread, :opening, :messages)
             on conflict(id) do update set
                path = excluded.path, root_id = coalesce(:parent, root_id),
                cwd = coalesce(excluded.cwd, cwd), branch = coalesce(excluded.branch, branch),
                title = coalesce(:title, title, :codex), custom_title = coalesce(excluded.custom_title, custom_title),
                first_ts = coalesce(first_ts, excluded.first_ts), last_ts = coalesce(excluded.last_ts, last_ts),
                boundary = coalesce(excluded.boundary, boundary), origin = coalesce(origin, excluded.origin),
                thread_source = coalesce(excluded.thread_source, thread_source),
                first_prompt = coalesce(first_prompt, excluded.first_prompt), messages = messages + excluded.messages"
        )?.execute(named_params! {
            ":id": file.session_id,
            ":provider": provider,
            ":path": path_key,
            ":root": file.root_id,
            ":agent": if file.source == Source::Subagent { agent_type(file) } else { None },
            ":cwd": acc.cwd,
            ":branch": acc.branch,
            ":title": acc.title,
            ":codex": codex_title,
            ":custom": acc.custom_title,
            ":first": acc.first_ts,
            ":last": acc.last_ts,
            ":boundary": acc.boundary,
            ":origin": origin,
            ":thread": acc.thread_source,
            ":opening": acc.opening,
            ":messages": acc.messages,
            ":parent": acc.parent,
        })?;
        tx.prepare_cached(
            "insert or replace into sources (path, provider, session_id, size, mtime, offset, line, state)
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
        )?.execute(params![path_key, provider, file.session_id, file.size as i64, file.mtime, offset as i64, line, serde_json::to_string(&state)?])?;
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

    fn ordered_hits(
        &self,
        req: &SearchRequest,
        sql: &str,
        args: &[Sql],
        on_tie: Option<&str>,
    ) -> Result<Vec<Hit>> {
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query(params_from_iter(args))?;
        let mut details = self.conn.prepare(
            "select e.text, s.cwd, coalesce(s.custom_title, s.title), s.provider, s.agent_type
             from events e join sessions s on s.id = e.session_id where e.id = ?1",
        )?;
        let mut hits = Vec::new();
        let mut seen = HashSet::new();
        while let Some(row) = rows.next()? {
            if let Some(original) = on_tie
                && row.get::<_, bool>(6)?
            {
                return self.ordered_hits(req, original, args, None);
            }
            if !req.events && seen.contains(row.get_ref(4)?.as_str()?) {
                continue;
            }
            let Some(hit) = self.select_hit(req, &mut seen, candidate(row)?) else {
                continue;
            };
            hits.push(details.query_row([row.get::<_, i64>(5)?], |r| {
                Ok(Hit {
                    snippet: r.get(0)?,
                    cwd: r.get(1)?,
                    title: r.get(2)?,
                    provider: r.get(3)?,
                    agent_type: r.get(4)?,
                    ..hit
                })
            })?);
            if hits.len() == req.limit() {
                break;
            }
        }
        Ok(hits)
    }

    fn select_hit(
        &self,
        req: &SearchRequest,
        seen: &mut HashSet<String>,
        mut hit: Hit,
    ) -> Option<Hit> {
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
        if seen.contains(&key) {
            return None;
        }
        let short_id = |id: &str| {
            if req.limit() <= 32 {
                self.indexed_short_id(id)
            } else {
                self.short_id(id)
            }
        };
        let short = short_id(&hit.session);
        let reference = format!("{short}:{}", hit.reference);
        if !seen.insert(reference.clone()) {
            return None;
        }
        seen.insert(key);
        hit.reference = reference;
        hit.root_ref = if hit.session == hit.root {
            short
        } else {
            short_id(&hit.root)
        };
        Some(hit)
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
        let at = ids.partition_point(|x| x.as_str() < id);
        let neighbours = [at.checked_sub(1), Some(at), Some(at + 1)];
        Self::shortest_prefix(
            id,
            neighbours.into_iter().flatten().filter_map(|i| ids.get(i)),
        )
    }

    fn indexed_short_id(&self, id: &str) -> String {
        let neighbours = self
            .conn
            .prepare_cached(
                "select (select id from sessions where id < ?1 order by id desc limit 1),
                    (select id from sessions where id > ?1 order by id limit 1)",
            )
            .and_then(|mut stmt| {
                stmt.query_row([id], |row| {
                    let left: Option<String> = row.get(0)?;
                    let right: Option<String> = row.get(1)?;
                    Ok([left, right])
                })
            })
            .unwrap_or_default();
        Self::shortest_prefix(id, neighbours.iter().flatten())
    }

    fn shortest_prefix<'a>(id: &str, others: impl Iterator<Item = &'a String>) -> String {
        let longest = others
            .filter(|other| other.as_str() != id)
            .map(|other| {
                id.chars()
                    .zip(other.chars())
                    .take_while(|(a, b)| a == b)
                    .count()
            })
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
        let ascii_prefix =
            |word: &str| word.len() > 2 && word.bytes().all(|b| b.is_ascii_alphanumeric());
        if words.iter().any(|word| ascii_prefix(word)) {
            self.conn.execute_batch(
                "create virtual table if not exists temp.vocabulary using fts5vocab(main, events_fts, 'instance')",
            )?;
        }
        let snapshot = self.conn.unchecked_transaction()?;
        let total = self.total()?;
        let mut idf = HashMap::new();
        let mut expressions = Vec::with_capacity(words.len());
        let mut frequency =
            snapshot.prepare("select count(*) from events_fts where events_fts match ?1")?;
        let mut frequent = false;
        for w in &words {
            let mut expression = query::fts(w);
            if ascii_prefix(w) {
                let longer: bool = snapshot.prepare_cached(
                    "select exists(select 1 from temp.vocabulary where term >= ?1 and term < ?2)",
                )?.query_row(params![format!("{w}\u{1}"), prefix_end(w)], |r| r.get(0))?;
                if !longer {
                    expression.pop();
                }
            }
            let df = frequency.query_row([&expression], |r| r.get::<_, i64>(0))? as f64;
            frequent |= df > CANDIDATES as f64;
            idf.insert(w.clone(), (1.0 + (total - df + 0.5) / (df + 0.5)).ln());
            expressions.push(expression);
        }
        let mut filters = String::new();
        let mut args = vec![Sql::Text(expressions.join(" OR "))];
        self.filters(req, &mut filters, &mut args);
        // Rank only rowids, joining before the cutoff only when a filter needs it.
        // A rowid tie-break preserves FTS scan order across the outer join.
        let joins = if filters.is_empty() {
            ""
        } else if frequent && req.session.as_ref().is_some_and(|id| id.len() >= 8) {
            filters = format!(
                " and +events_fts.rowid in (
                    select e.id from sessions s cross join events e on e.session_id = s.id where 1 = 1 {filters}
                )"
            );
            ""
        } else {
            "join events e on e.id = events_fts.rowid join sessions s on s.id = e.session_id"
        };
        let sql = format!(
            "with ranked as (
                select events_fts.rowid as id, bm25(events_fts) as score
                from events_fts {joins} where events_fts match ? {filters}
                order by score, events_fts.rowid limit {CANDIDATES}
             )
             select r.id, r.score, e.kind from ranked r join events e on e.id = r.id
             order by r.score, r.id"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut candidates = stmt
            .query_map(params_from_iter(args), |r| {
                let bm25 = r.get::<_, f64>(1)? * weight(r.get_ref(2)?.as_str()?);
                Ok((r.get::<_, i64>(0)?, bm25))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let mut details = snapshot.prepare(
            "select e.session_id, e.line, e.ts, e.kind, s.root_id, e.text, s.cwd,
                    coalesce(s.custom_title, s.title), s.provider, s.agent_type
             from events e join sessions s on s.id = e.session_id where e.id = ?1",
        )?;
        let patterns: HashMap<&String, regex::Regex> =
            words.iter().map(|w| (w, query::pattern(w))).collect();
        let max_score: f64 = terms
            .iter()
            .map(|t| idf[&t.full].max(idf[&t.stem]).max(0.0))
            .sum();
        candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
        let mut seen = HashSet::new();
        let mut hits = Vec::new();
        let mut partial = Vec::new();
        for (id, bm25) in candidates {
            let mut rows = details.query([id])?;
            let Some(row) = rows.next()? else {
                continue;
            };
            if !req.events && seen.contains(row.get_ref(4)?.as_str()?) {
                continue;
            }
            let mut hit = Hit {
                snippet: row.get(5)?,
                bm25,
                cwd: row.get(6)?,
                title: row.get(7)?,
                provider: row.get(8)?,
                agent_type: row.get(9)?,
                ..candidate(row)?
            };
            hit.score = score(&terms, &fold(&hit.snippet), &patterns, &idf);
            if hit.score != max_score {
                partial.push(hit);
            } else if let Some(winner) = self.select_hit(req, &mut seen, hit) {
                hits.push(winner);
                if hits.len() == req.limit() {
                    break;
                }
            }
        }
        if hits.len() < req.limit() {
            partial.sort_by(|a, b| b.score.total_cmp(&a.score));
            hits.extend(
                partial
                    .into_iter()
                    .filter_map(|hit| self.select_hit(req, &mut seen, hit))
                    .take(req.limit() - hits.len()),
            );
        }
        for hit in &mut hits {
            hit.snippet = snippet(&hit.snippet, &fold(&hit.snippet), patterns.values());
        }
        Ok(hits)
    }

    fn filter_sessions(&self, req: &SearchRequest) -> Result<Vec<Hit>> {
        let mut filters = String::new();
        let mut args = Vec::new();
        self.filters(req, &mut filters, &mut args);
        if req.kinds.is_empty() {
            filters.push_str(&format!(
                " and e.kind in ({})",
                LISTED_KINDS.map(|k| format!("'{k}'")).join(",")
            ));
        }
        let fields = "e.session_id, e.line, e.ts, e.kind, s.root_id, e.id";
        let sql = format!(
            "select {fields}, exists(select 1 from sessions t where t.last_ts is s.last_ts and t.rowid != s.rowid)
             from sessions s indexed by sessions_latest cross join events e on e.session_id = s.id
             where 1 = 1 {filters} order by s.last_ts desc, e.line asc limit 20000"
        );
        let original = format!(
            "select {fields} from events e join sessions s on s.id = e.session_id
             where 1 = 1 {filters} order by +s.last_ts desc, e.line asc limit 20000"
        );
        let mut hits = self.ordered_hits(req, &sql, &args, Some(&original))?;
        for hit in &mut hits {
            hit.snippet = clip(
                &hit.snippet.split_whitespace().collect::<Vec<_>>().join(" "),
                SNIPPET,
            );
        }
        Ok(hits)
    }

    fn file_sessions(&self, req: &SearchRequest) -> Result<Vec<Hit>> {
        let mut sql = String::from(
            "select e.session_id, e.line, e.ts, e.kind, s.root_id, e.id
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
        let mut hits = self.ordered_hits(req, &sql, &args, None)?;
        for hit in hits.iter_mut() {
            hit.score = if hit.kind == "edit" { 2.0 } else { 1.0 };
        }
        Ok(hits)
    }

    pub fn sessions(&self, req: &SessionsRequest) -> Result<Vec<SessionRow>> {
        let since = req.since.as_ref().filter(|_| req.ids.is_empty());
        let cutoff: Option<i64> = match since {
            Some(value) => self.conn.query_row(
                "select case when ?1 in (date(t, 'unixepoch'), strftime('%Y-%m-%dT%H:%M:%S', t, 'unixepoch'))
                        then t end from (select unixepoch(?1) as t)",
                [value],
                |r| r.get(0),
            )?,
            None => None,
        };
        let mut sql = String::from(
            "select s.id, s.provider, s.path, s.cwd, s.branch, coalesce(s.custom_title, s.title), s.first_prompt,
                    s.messages, coalesce(s.origin, case when s.provider = 'claude' and s.root_id = s.id then 'cli' end),
                    s.thread_source, s.root_id, s.first_ts, s.last_ts,
                    strftime('%Y-%m-%dT%H:%M:%SZ', max(m.mtime), 'unixepoch')",
        );
        let mut args: Vec<Sql> = Vec::new();
        if let Some(t) = cutoff {
            sql.push_str(
                " from sources m cross join sessions s on s.id = m.session_id where m.mtime >= ?",
            );
            args.push(Sql::Integer(t));
        } else {
            sql.push_str(" from sessions s join sources m on m.session_id = s.id where 1 = 1");
        }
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
        } else if let [prefix] = req.ids.as_slice() {
            sql.push_str(" and s.id glob ?");
            args.push(Sql::Text(id_glob(prefix)));
        } else {
            let mut prefixes: Vec<_> = req.ids.iter().map(String::as_str).collect();
            prefixes.sort_unstable();
            prefixes.dedup_by(|current, prior| current.starts_with(*prior));
            let ranges: Vec<_> = prefixes.into_iter().map(|p| (p, prefix_end(p))).collect();
            sql.push_str(
                " and s.id in (
                    select v.id from json_each(?) p cross join sessions v
                    where v.id >= (p.value ->> 0) and v.id < coalesce(p.value ->> 1, x'')
                )",
            );
            args.push(Sql::Text(serde_json::to_string(&ranges)?));
        }
        sql.push_str(" group by s.rowid");
        if let Some(since) = since {
            sql.push_str(" having strftime('%Y-%m-%dT%H:%M:%S', max(m.mtime), 'unixepoch') >= ?");
            args.push(Sql::Text(since.clone()));
        }
        sql.push_str(" order by max(m.mtime) desc, s.id");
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
            pending: self.stale(&sources::scan(roots), None)?.len(),
            bytes,
            last_index: last,
        })
    }

    pub fn session_info(&self, prefix: &str) -> Result<SessionInfo> {
        let mut stmt = self.conn.prepare(
            "select id, provider, path, root_id, agent_type, cwd, branch, coalesce(custom_title, title), first_ts, last_ts
             from sessions where id glob ?1 order by rowid limit 5",
        )?;
        let found: Vec<SessionInfo> = stmt
            .query_map([id_glob(prefix)], |r| {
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
            } else if t.stem != t.full && patterns[&t.stem].is_match(folded) {
                idf[&t.stem]
            } else {
                0.0
            }
        })
        .sum()
}

fn candidate(row: &rusqlite::Row<'_>) -> rusqlite::Result<Hit> {
    Ok(Hit {
        session: row.get(0)?,
        reference: row.get::<_, i64>(1)?.to_string(),
        ts: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
        kind: row.get(3)?,
        root: row.get(4)?,
        root_ref: String::new(),
        snippet: String::new(),
        cwd: None,
        title: None,
        provider: String::new(),
        agent_type: None,
        score: 0.0,
        bm25: 0.0,
    })
}

pub fn snippet<'a>(
    text: &str,
    folded: &str,
    patterns: impl Iterator<Item = &'a regex::Regex>,
) -> String {
    let chars: Vec<char> = text.chars().collect();
    let offsets: Vec<usize> = folded.char_indices().map(|(byte, _)| byte).collect();
    let mut found: Vec<(usize, usize)> = Vec::new();
    let mut counts = Vec::new();
    for (id, rx) in patterns.enumerate() {
        counts.push(0usize);
        for m in rx.find_iter(folded).take(50) {
            if let Ok(at) = offsets.binary_search(&m.start()) {
                found.push((at, id));
            }
        }
    }
    found.sort_unstable();
    // Both ends of the candidate window move forward through the matches.
    let (mut left, mut right, mut distinct) = (0, 0, 0);
    let mut best = (0usize, 0usize);
    for &(at, _) in &found {
        let start = at.saturating_sub(SNIPPET / 4);
        while right < found.len() && found[right].0 < start + SNIPPET {
            let id = found[right].1;
            if counts[id] == 0 {
                distinct += 1;
            }
            counts[id] += 1;
            right += 1;
        }
        while found[left].0 < start {
            let id = found[left].1;
            counts[id] -= 1;
            if counts[id] == 0 {
                distinct -= 1;
            }
            left += 1;
        }
        if distinct > best.1 {
            best = (start, distinct);
            if distinct == counts.len() {
                break;
            }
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
