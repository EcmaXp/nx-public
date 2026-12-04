use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::env;
use crate::policy::load::{self, Content, Entry, MAX_BYTES, MAX_FILES, Snapshot, Source};

/// Baked in by the packaging so the baseline can be found in the store.
const BAKED_POLICY_DIR: Option<&str> = option_env!("NX_BASH_SAFE_POLICY_DIR");

/// The layer order, declared by the `home.layers` nix option: one absolute
/// directory per line, lowest precedence first.
const MANIFEST_SUBPATH: &str = ".nx/manifest/layers/bash-safe";

const MANIFEST_OVERRIDE: &str = "NX_BASH_SAFE_LAYERS";
const EXTRA_SOURCES: &str = "NX_BASH_SAFE_POLICY";
const IMMUTABLE_STORE: &str = "/nix/store/";
const COMPARE_RESOLVED_PATH: &str = "realpath";
const COMPARE_LISTING: &str = "list";

struct Sources {
    manifest: Option<PathBuf>,
    declared: Vec<PathBuf>,
    layers: Vec<PathBuf>,
    baseline: Option<PathBuf>,
    extra: Vec<PathBuf>,
}

impl Sources {
    fn discover(explicit: &[String]) -> Self {
        let manifest = manifest_path();
        let declared = manifest
            .as_deref()
            .and_then(declared_layers)
            .unwrap_or_default();
        let layers: Vec<PathBuf> = declared
            .iter()
            .filter(|dir| dir.is_dir())
            .cloned()
            .collect();
        let baseline = if layers.is_empty() {
            baseline_dir()
        } else {
            None
        };
        let mut extra = Vec::new();
        if let Some(from_env) = std::env::var_os(EXTRA_SOURCES) {
            extra.extend(
                from_env
                    .to_string_lossy()
                    .split(':')
                    .filter(|part| !part.is_empty())
                    .map(PathBuf::from),
            );
        }
        extra.extend(explicit.iter().map(PathBuf::from));
        Self {
            manifest,
            declared,
            layers,
            baseline,
            extra,
        }
    }

    fn source(&self) -> Source {
        if self.layers.is_empty() {
            Source::Baseline
        } else {
            Source::Manifest
        }
    }

    fn files_in_load_order(&self) -> Vec<PathBuf> {
        let sources = self.layers.iter().chain(&self.baseline).chain(&self.extra);
        first_of_each_resolved_path(sources.flat_map(|path| toml_files(path)).collect())
    }

    fn watch(&self) -> Vec<Value> {
        let mut entries: Vec<(String, &str)> = Vec::new();
        if let Some(manifest) = &self.manifest {
            let path = manifest.display().to_string();
            entries.push((path.clone(), COMPARE_RESOLVED_PATH));
            entries.push((path, COMPARE_LISTING));
        }
        let every_source = self
            .declared
            .iter()
            .chain(&self.baseline)
            .chain(&self.extra);
        for source in every_source {
            let path = source.display().to_string();
            let is_immutable = path.starts_with(IMMUTABLE_STORE);
            if !is_immutable {
                entries.push((path, COMPARE_LISTING));
            }
        }
        for var in env::TMP_VARS {
            let value = std::env::var(var).unwrap_or_default();
            if !value.is_empty() {
                entries.extend(
                    paths_its_resolution_depends_on(&value)
                        .into_iter()
                        .map(|path| (path, COMPARE_RESOLVED_PATH)),
                );
            }
        }
        let mut unique: Vec<(String, &str)> = Vec::with_capacity(entries.len());
        for entry in entries {
            if !unique.contains(&entry) {
                unique.push(entry);
            }
        }
        unique
            .into_iter()
            .map(|(path, how)| json!({"path": path, "how": how}))
            .collect()
    }
}

fn manifest_path() -> Option<PathBuf> {
    match std::env::var_os(MANIFEST_OVERRIDE) {
        Some(value) => Some(PathBuf::from(value)),
        None => Some(PathBuf::from(std::env::var_os("HOME")?).join(MANIFEST_SUBPATH)),
    }
}

/// The declared layers, in load order.
///
/// `None` means there is no manifest at all, which is what a packaged build and
/// a checkout that has not been switched both look like. That is why
/// `baseline_dir` still exists: without it, the tests that run before the
/// install step would classify against an empty policy.
fn declared_layers(manifest: &Path) -> Option<Vec<PathBuf>> {
    let text = std::fs::read_to_string(manifest).ok()?;
    Some(
        text.lines()
            .map(str::trim)
            .filter(|line| line.starts_with('/'))
            .map(PathBuf::from)
            .collect(),
    )
}

/// Where the baseline policy lives: next to the binary, or wherever packaging
/// put it.
fn baseline_dir() -> Option<PathBuf> {
    // Existence is checked, not assumed: during a packaged build the tests run
    // before the install step that creates this path, and a baked path that is
    // not there yet must fall through rather than silently disable the policy.
    let baked_and_already_installed = BAKED_POLICY_DIR
        .map(PathBuf::from)
        .filter(|dir| dir.is_dir());
    if let Some(dir) = baked_and_already_installed {
        return Some(dir);
    }
    let exe = std::env::current_exe().ok()?;
    let root = exe.parent()?.parent()?;
    let shipped = root.join("share/nx-bash-safe/policy");
    if shipped.is_dir() {
        return Some(shipped);
    }
    // Running from a checkout.
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("policy");
    checkout.is_dir().then_some(checkout)
}

fn toml_files(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_owned()];
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    files.sort();
    files
}

/// Keep the first occurrence of each file, comparing resolved paths.
///
/// Naming the same directory twice is not hypothetical: it is what `--policy`
/// against the baseline does while comparing two policies. Without this, every
/// rule in the second copy is reported as a collision and `validate` fails on a
/// perfectly good policy.
fn first_of_each_resolved_path(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen: Vec<PathBuf> = Vec::with_capacity(paths.len());
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(path);
    }
    out
}

fn paths_its_resolution_depends_on(value: &str) -> Vec<String> {
    let mut paths = vec![value.to_owned()];
    let mut path = Path::new(value);
    while std::fs::canonicalize(path).is_err() {
        let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        else {
            break;
        };
        paths.push(parent.display().to_string());
        path = parent;
    }
    paths
}

fn read(path: &Path) -> Content {
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > MAX_BYTES => return Content::Problem(load::too_large()),
        Ok(_) => {}
        Err(error) => return Content::Problem(error.to_string()),
    }
    match std::fs::read_to_string(path) {
        Ok(text) => Content::Text(text),
        Err(_) => Content::Problem("unreadable".to_owned()),
    }
}

fn gather(sources: &Sources) -> Snapshot {
    let mut files = sources.files_in_load_order();
    let mut problems: Vec<String> = sources
        .declared
        .iter()
        .filter(|dir| !sources.layers.contains(dir))
        .map(|dir| format!("{}: declared layer is not a directory", dir.display()))
        .collect();
    if files.len() > MAX_FILES {
        problems.push(load::too_many_files(files.len()));
        files.truncate(MAX_FILES);
    }
    Snapshot {
        source: sources.source(),
        files: files
            .iter()
            .map(|path| Entry {
                path: path.display().to_string(),
                content: read(path),
            })
            .collect(),
        problems,
    }
}

pub fn collect(explicit: &[String]) -> Snapshot {
    gather(&Sources::discover(explicit))
}

pub fn snapshot(explicit: &[String]) -> Value {
    let sources = Sources::discover(explicit);
    let gathered = gather(&sources);
    let (_, report) = load::assemble(&gathered);
    let mut document = gathered.to_json();
    document["watch"] = Value::Array(sources.watch());
    document["facts"] = env::ambient_facts().to_json();
    document["rules"] = json!(report.rules);
    document
}
