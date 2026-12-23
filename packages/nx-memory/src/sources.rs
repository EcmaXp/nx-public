use crate::parse::Source;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone)]
pub struct Roots {
    pub claude: PathBuf,
    pub codex: PathBuf,
}

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: PathBuf,
    pub source: Source,
    pub session_id: String,
    pub root_id: String,
    pub size: u64,
    pub mtime: i64,
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

impl Roots {
    pub fn from_env() -> Self {
        let env_dir = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Roots {
            claude: env_dir("CLAUDE_CONFIG_DIR")
                .unwrap_or_else(|| home().join(".claude"))
                .join("projects"),
            codex: env_dir("CODEX_HOME").unwrap_or_else(|| home().join(".codex")),
        }
    }
}

fn entries(dir: &Path) -> impl Iterator<Item = fs::DirEntry> {
    fs::read_dir(dir).into_iter().flatten().flatten()
}

fn metadata(entry: &fs::DirEntry) -> io::Result<fs::Metadata> {
    let meta = entry.metadata()?;
    if meta.is_symlink() {
        entry.path().metadata()
    } else {
        Ok(meta)
    }
}

fn stem(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    for ext in [".jsonl.zst", ".jsonl", ".json"] {
        if let Some(base) = name.strip_suffix(ext) {
            return base.to_string();
        }
    }
    match name.rfind('.') {
        Some(at) if at > 0 => name[..at].to_string(),
        _ => name.into_owned(),
    }
}

pub fn is_compressed(path: &Path) -> bool {
    path.to_string_lossy().ends_with(".jsonl.zst")
}

pub fn reader(path: &Path, offset: u64) -> io::Result<Box<dyn BufRead>> {
    let file = File::open(path)?;
    if is_compressed(path) {
        let decoder = ruzstd::decoding::StreamingDecoder::new(file).map_err(io::Error::other)?;
        let mut reader = BufReader::with_capacity(1 << 16, decoder);
        io::copy(&mut (&mut reader).take(offset), &mut io::sink())?;
        return Ok(Box::new(reader));
    }
    let mut reader = BufReader::with_capacity(1 << 16, file);
    reader.seek(SeekFrom::Start(offset))?;
    Ok(Box::new(reader))
}

fn is_jsonl(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "jsonl")
}

fn source_file(
    path: PathBuf,
    meta: fs::Metadata,
    source: Source,
    session_id: String,
    root_id: String,
) -> Option<SourceFile> {
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    Some(SourceFile {
        path,
        source,
        session_id,
        root_id,
        size: meta.len(),
        mtime,
    })
}

fn claude(root: &Path, out: &mut Vec<SourceFile>) {
    for project in entries(root) {
        for entry in entries(&project.path()) {
            let path = entry.path();
            let Ok(meta) = metadata(&entry) else {
                continue;
            };
            if meta.is_dir() {
                let parent = stem(&path);
                for agent in entries(&path.join("subagents")) {
                    let file = agent.path();
                    let name = stem(&file);
                    if let Some(id) = name.strip_prefix("agent-").filter(|_| is_jsonl(&file))
                        && let Ok(meta) = metadata(&agent)
                    {
                        out.extend(source_file(
                            file,
                            meta,
                            Source::Subagent,
                            id.to_string(),
                            parent.clone(),
                        ));
                    }
                }
            } else if is_jsonl(&path) {
                let id = stem(&path);
                out.extend(source_file(path, meta, Source::Claude, id.clone(), id));
            }
        }
    }
}

pub fn codex_id(path: &Path) -> Option<String> {
    let name = stem(path);
    (name.starts_with("rollout-") && name.len() >= 36).then(|| name[name.len() - 36..].to_string())
}

fn codex_walk(dir: &Path, depth: usize, out: &mut Vec<SourceFile>) {
    for entry in entries(dir) {
        let path = entry.path();
        let Ok(meta) = metadata(&entry) else {
            continue;
        };
        if meta.is_dir() && depth > 0 {
            codex_walk(&path, depth - 1, out);
        } else if (is_jsonl(&path) || is_compressed(&path))
            && let Some(id) = codex_id(&path)
        {
            out.extend(source_file(path, meta, Source::Codex, id.clone(), id));
        }
    }
}

pub(crate) fn scan(roots: &Roots) -> Vec<SourceFile> {
    let mut out = Vec::new();
    claude(&roots.claude, &mut out);
    codex_walk(&roots.codex.join("sessions"), 3, &mut out);
    codex_walk(&roots.codex.join("archived_sessions"), 0, &mut out);
    out
}

pub fn discover(roots: &Roots) -> Vec<SourceFile> {
    let mut out = scan(roots);
    out.sort_by_key(|file| std::cmp::Reverse(file.mtime));
    out
}
