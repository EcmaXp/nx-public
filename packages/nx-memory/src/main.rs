use clap::{Parser, Subcommand};
use nx_memory::show;
use nx_memory::sources::{Roots, home};
use nx_memory::store::{
    Hit, IndexReport, SearchRequest, SessionRow, SessionsRequest, Store, default_db,
};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(
    name = "nx-memory",
    about = "Search past Claude Code and Codex sessions"
)]
struct Cli {
    #[arg(
        long,
        global = true,
        help = "index file (default: $NX_MEMORY_DB or ~/.local/state/nx/memory/index.sqlite3)"
    )]
    db: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Index what was appended since the last run, newest files first")]
    Index {
        #[arg(
            long,
            help = "stop after this many milliseconds and leave the rest pending"
        )]
        budget_ms: Option<u64>,
        #[arg(long)]
        json: bool,
    },
    #[command(
        about = "Search past sessions; prints one best hit per session. With no words, a filter lists sessions newest first"
    )]
    Search {
        words: Vec<String>,
        #[arg(long, help = "only sessions whose cwd is this folder or below it")]
        project: Option<String>,
        #[arg(long, value_parser = ["claude", "codex"])]
        provider: Option<String>,
        #[arg(
            long,
            value_delimiter = ',',
            help = "user, assistant, summary, report, step, commit, title, edit, read, error, task, paste, prompt"
        )]
        kind: Vec<String>,
        #[arg(long, help = "YYYY-MM-DD or Nd (days ago)")]
        since: Option<String>,
        #[arg(
            long,
            help = "only sessions that edited or read this path (suffix match)"
        )]
        file: Option<String>,
        #[arg(long, help = "only this session (id prefix) and its subagents")]
        session: Option<String>,
        #[arg(long, help = "leave out this session's rows since its last compaction")]
        exclude_session: Option<String>,
        #[arg(long, help = "only sessions whose git branch contains this text")]
        branch: Option<String>,
        #[arg(long, help = "list single events instead of one hit per session")]
        events: bool,
        #[arg(short, default_value_t = 8)]
        k: usize,
        #[arg(long)]
        json: bool,
        #[arg(long, help = "search without indexing first")]
        no_index: bool,
    },
    #[command(
        about = "Show the turn around a ref (<session>:<line>), or a whole session (<session>)"
    )]
    Show {
        reference: String,
        #[arg(long, default_value_t = 3)]
        window: usize,
        #[arg(long)]
        with_output: bool,
    },
    #[command(
        about = "List sessions newest first by file time, one per line (JSON lines with --json)"
    )]
    Sessions {
        #[arg(long, help = "only sessions whose cwd is this folder or below it")]
        project: Option<String>,
        #[arg(long, value_parser = ["claude", "codex"])]
        provider: Option<String>,
        #[arg(
            long,
            help = "YYYY-MM-DD, YYYY-MM-DDTHH:MM:SS (UTC) or Nd (days ago), against the file time"
        )]
        since: Option<String>,
        #[arg(long, help = "only sessions whose git branch contains this text")]
        branch: Option<String>,
        #[arg(
            long = "id",
            help = "only these sessions (id or prefix), at any age and in any folder; repeatable"
        )]
        ids: Vec<String>,
        #[arg(long)]
        json: bool,
        #[arg(long, help = "list without indexing first")]
        no_index: bool,
        #[arg(long, default_value_t = 2000, help = "indexing budget before listing")]
        budget_ms: u64,
    },
    #[command(about = "Index size, counts and pending files")]
    Status {
        #[arg(long)]
        json: bool,
    },
}

fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn since_date(value: &str) -> Result<String, String> {
    if let Some(days) = value.strip_suffix('d') {
        let days: i64 = days.parse().map_err(|_| format!("bad --since {value}"))?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs() as i64
            / 86_400;
        let (y, m, d) = civil(now - days);
        return Ok(format!("{y:04}-{m:02}-{d:02}"));
    }
    Ok(value.to_string())
}

fn tilde(path: &str) -> String {
    let home = home().display().to_string();
    match path.strip_prefix(&home) {
        Some(rest) if !home.is_empty() && home != "/" => format!("~{rest}"),
        _ => path.to_string(),
    }
}

fn render_hit(hit: &Hit) -> String {
    let when = hit.ts.get(..16).unwrap_or(&hit.ts).replace('T', " ");
    let mut head = format!(
        "{}  {when}  {}  {}",
        hit.reference,
        hit.kind,
        tilde(hit.cwd.as_deref().unwrap_or("?"))
    );
    if let Some(title) = &hit.title {
        head.push_str(&format!("  \"{title}\""));
    }
    if hit.root != hit.session {
        head.push_str(&format!("  (subagent of {}", hit.root_ref));
        if let Some(a) = &hit.agent_type {
            head.push_str(&format!(", {a}"));
        }
        head.push(')');
    }
    if hit.provider != "claude" {
        head.push_str(&format!("  [{}]", hit.provider));
    }
    format!("{head}\n  {}", hit.snippet)
}

fn render_session(store: &Store, row: &SessionRow) -> String {
    let when = row
        .modified
        .get(..16)
        .unwrap_or(&row.modified)
        .replace('T', " ");
    let mut line = format!(
        "{}  {when}  {}",
        store.short_id(&row.id),
        tilde(row.cwd.as_deref().unwrap_or("?"))
    );
    if let Some(title) = row.title.as_ref().or(row.first_prompt.as_ref()) {
        line.push_str(&format!("  \"{title}\""));
    }
    if row.root_id != row.id {
        line.push_str(&format!("  (subagent of {})", store.short_id(&row.root_id)));
    }
    if row.provider != "claude" {
        line.push_str(&format!("  [{}]", row.provider));
    }
    line
}

fn index_quietly(
    store: &mut Store,
    roots: &Roots,
    budget: Duration,
) -> Result<IndexReport, Box<dyn std::error::Error>> {
    store.set_busy_timeout(Duration::from_millis(100))?;
    let report = store.index(roots, Some(budget))?;
    store.set_busy_timeout(Duration::from_secs(10))?;
    Ok(report)
}

fn pending_note(report: &IndexReport) -> Option<String> {
    (report.pending > 0).then(|| {
        format!(
            "({} session files are not indexed yet; search again later to cover them)",
            report.pending
        )
    })
}

fn run(cli: Cli) -> Result<String, Box<dyn std::error::Error>> {
    let db = cli.db.unwrap_or_else(default_db);
    let roots = Roots::from_env();
    match cli.command {
        Command::Index { budget_ms, json } => {
            let mut store = Store::open(&db)?;
            let report = store.index(&roots, budget_ms.map(Duration::from_millis))?;
            Ok(if json {
                serde_json::to_string(&report)?
            } else {
                format!(
                    "indexed {} files, {} events in {} ms; {} pending",
                    report.files, report.events, report.ms, report.pending
                )
            })
        }
        Command::Search {
            words,
            project,
            provider,
            kind,
            since,
            file,
            session,
            exclude_session,
            branch,
            events,
            k,
            json,
            no_index,
        } => {
            let mut store = Store::open(&db)?;
            let mut report = IndexReport::default();
            if !no_index {
                report = index_quietly(&mut store, &roots, Duration::from_millis(2000))?;
            }
            let req = SearchRequest {
                words: words.join(" "),
                project,
                provider,
                kinds: kind,
                since: since.as_deref().map(since_date).transpose()?,
                file,
                session,
                exclude_session,
                branch,
                events,
                k,
            };
            if nx_memory::query::terms(&req.words).is_empty() && !req.has_filters() {
                return Err(if req.words.trim().is_empty() {
                    "give search words, a filter (--file, --provider, --project, --since, --session, --kind, --branch), or both"
                } else {
                    "every search word is too common or too short to search; use rarer words, or add a filter"
                }
                .into());
            }
            let hits = store.search(&req)?;
            if json {
                return Ok(serde_json::to_string(
                    &serde_json::json!({ "hits": hits, "pending": report.pending }),
                )?);
            }
            let mut out: Vec<String> = hits.iter().map(render_hit).collect();
            if out.is_empty() {
                out.push("nothing found. Search again with other words: a synonym, the other language, a file, function or error name. Do not guess.".into());
            }
            out.extend(pending_note(&report));
            Ok(out.join("\n"))
        }
        Command::Show {
            reference,
            window,
            with_output,
        } => {
            let store = Store::open(&db)?;
            match reference.rsplit_once(':') {
                Some((prefix, line)) => {
                    let line: i64 = line
                        .parse()
                        .map_err(|_| format!("bad ref {reference}: expected <session>:<line>"))?;
                    show::show_ref(&store, prefix, line, window, with_output)
                }
                None => show::show_session(&store, &reference),
            }
        }
        Command::Sessions {
            project,
            provider,
            since,
            branch,
            ids,
            json,
            no_index,
            budget_ms,
        } => {
            let mut store = Store::open(&db)?;
            let mut report = IndexReport::default();
            if !no_index {
                report = index_quietly(&mut store, &roots, Duration::from_millis(budget_ms))?;
            }
            let rows = store.sessions(&SessionsRequest {
                project,
                provider,
                since: since.as_deref().map(since_date).transpose()?,
                branch,
                ids,
            })?;
            if json {
                let lines: Vec<String> = rows
                    .iter()
                    .map(serde_json::to_string)
                    .collect::<Result<_, _>>()?;
                return Ok(lines.join("\n"));
            }
            let mut out: Vec<String> = rows.iter().map(|r| render_session(&store, r)).collect();
            if out.is_empty() {
                out.push("no sessions match".into());
            }
            out.extend(pending_note(&report));
            Ok(out.join("\n"))
        }
        Command::Status { json } => {
            let store = Store::open(&db)?;
            let status = store.status(&roots)?;
            Ok(if json {
                serde_json::to_string(&status)?
            } else {
                let mut providers: Vec<_> = status
                    .sessions
                    .iter()
                    .map(|(k, v)| format!("{k} {v}"))
                    .collect();
                providers.sort();
                format!(
                    "db {} ({} MB)\nsources {}  sessions {}  events {}  pending {}",
                    status.db,
                    status.bytes / 1_000_000,
                    status.sources,
                    providers.join(", "),
                    status.events,
                    status.pending
                )
            })
        }
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(out) => match emit(&mut io::stdout().lock(), &out) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("nx-memory: {err}");
                ExitCode::FAILURE
            }
        },
        Err(err) => {
            let program = std::env::args()
                .next()
                .and_then(|a| a.rsplit('/').next().map(str::to_string))
                .unwrap_or_else(|| "nx-memory".into());
            eprintln!("{program}: {err}");
            ExitCode::FAILURE
        }
    }
}

fn emit(w: &mut impl Write, out: &str) -> io::Result<()> {
    match writeln!(w, "{out}").and_then(|()| w.flush()) {
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::emit;
    use std::io::{self, Write};

    struct Failing(io::ErrorKind);

    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_closed_reader_is_not_an_error() {
        assert!(emit(&mut Failing(io::ErrorKind::BrokenPipe), "x").is_ok());
    }

    #[test]
    fn other_write_errors_still_fail() {
        assert!(emit(&mut Failing(io::ErrorKind::PermissionDenied), "x").is_err());
    }

    #[test]
    fn output_ends_with_a_newline() {
        let mut buf = Vec::new();
        emit(&mut buf, "a").unwrap();
        assert_eq!(buf, b"a\n");
    }
}
