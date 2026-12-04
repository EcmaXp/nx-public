//! Which paths count as tmp, and therefore which writes are containable.
//!
//! The allow surface is pure reads plus writes provably confined to tmp. That
//! second half rests on this file, so it resolves symlinks rather than trusting
//! a prefix: `$TMPDIR` is an environment variable, and a hostile one pointing at
//! the repo would otherwise turn "write to tmp" into "write anywhere".

use std::cell::RefCell;
use std::collections::BTreeMap;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

pub const TMP_VARS: &[&str] = &["TMPDIR", "SCRATCHPAD"];

const SCRATCH_PREFIXES: &[&str] = &["/tmp/", "/private/tmp/"];

const SCRATCH_ENV_PREFIXES: &[(&str, &str)] = &[
    ("$TMPDIR/", "TMPDIR"),
    ("${TMPDIR}/", "TMPDIR"),
    ("$SCRATCHPAD/", "SCRATCHPAD"),
    ("${SCRATCHPAD}/", "SCRATCHPAD"),
];

/// Where a *resolved* path must live for the variable to be trusted. The
/// `/private` twins are macOS: /tmp and /var are symlinks into it.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
const REAL_TMP_PREFIXES: &[&str] = &[
    "/tmp/",
    "/private/tmp/",
    "/var/folders/",
    "/private/var/folders/",
];

/// Resolve symlinks as far as the path exists, keeping the rest verbatim.
///
/// `std::fs::canonicalize` fails outright on a missing path, but python's
/// `os.path.realpath` resolves the existing prefix and appends the remainder,
/// and the prefix is the part that matters: on macOS it is what turns `/tmp`
/// into `/private/tmp`.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn realpath(value: &str) -> PathBuf {
    let path = Path::new(value);
    if let Ok(resolved) = std::fs::canonicalize(path) {
        return resolved;
    }
    for ancestor in path.ancestors().skip(1) {
        if let Ok(resolved) = std::fs::canonicalize(ancestor)
            && let Ok(rest) = path.strip_prefix(ancestor)
        {
            return resolved.join(rest);
        }
    }
    path.to_path_buf()
}

/// Trust `$TMPDIR`/`$SCRATCHPAD` only if their live value resolves into tmp.
///
/// An unset variable is trusted: there is then nothing to expand, so no write
/// can land through it.
pub fn env_tmp_ok(var: &str) -> bool {
    match injected(|facts| facts.trusts(var)) {
        Some(trusted) => trusted,
        None => ambient_tmp_ok(var),
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn ambient_tmp_ok(_var: &str) -> bool {
    false
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn ambient_tmp_ok(var: &str) -> bool {
    let Some(value) = std::env::var_os(var) else {
        return true;
    };
    let Some(value) = value.to_str() else {
        return false;
    };
    if value.is_empty() {
        return true;
    }
    let resolved = realpath(value);
    let Some(resolved) = resolved.to_str() else {
        return false;
    };
    REAL_TMP_PREFIXES
        .iter()
        .any(|prefix| resolved.starts_with(prefix))
}

pub fn home() -> Option<String> {
    match injected(|facts| facts.home.clone()) {
        Some(home) => home,
        None => ambient_home(),
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn ambient_home() -> Option<String> {
    None
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn ambient_home() -> Option<String> {
    std::env::var("HOME").ok()
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub fn ambient_facts() -> Facts {
    Facts {
        home: ambient_home(),
        tmp_ok: TMP_VARS
            .iter()
            .map(|var| ((*var).to_owned(), ambient_tmp_ok(var)))
            .collect(),
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Facts {
    pub home: Option<String>,
    pub tmp_ok: BTreeMap<String, bool>,
}

impl Facts {
    fn trusts(&self, var: &str) -> bool {
        self.tmp_ok.get(var).copied().unwrap_or(false)
    }

    pub fn to_json(&self) -> Value {
        let tmp_ok: Map<String, Value> = self
            .tmp_ok
            .iter()
            .map(|(name, trusted)| (name.clone(), Value::Bool(*trusted)))
            .collect();
        json!({"home": self.home, "tmp_ok": tmp_ok})
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let home = match value.get("home")? {
            Value::Null => None,
            Value::String(home) => Some(home.clone()),
            _ => return None,
        };
        let tmp_ok = value
            .get("tmp_ok")?
            .as_object()?
            .iter()
            .map(|(name, trusted)| Some((name.clone(), trusted.as_bool()?)))
            .collect::<Option<BTreeMap<_, _>>>()?;
        Some(Self { home, tmp_ok })
    }
}

thread_local! {
    static INJECTED: RefCell<Option<Facts>> = const { RefCell::new(None) };
}

pub fn inject(facts: Facts) {
    INJECTED.with(|slot| *slot.borrow_mut() = Some(facts));
}

fn injected<T>(read: impl FnOnce(&Facts) -> T) -> Option<T> {
    INJECTED.with(|slot| slot.borrow().as_ref().map(read))
}

/// True when a write to this path is confined to tmp.
pub fn scratch_path(path: &str) -> bool {
    // `..` anywhere defeats the prefix test, so reject it outright rather than
    // trying to normalize a path that may not exist yet.
    if path.split('/').any(|part| part == "..") {
        return false;
    }
    if SCRATCH_PREFIXES.iter().any(|p| path.starts_with(p)) {
        return true;
    }
    for (prefix, var) in SCRATCH_ENV_PREFIXES {
        if path.starts_with(prefix) {
            return env_tmp_ok(var);
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{SCRATCH_ENV_PREFIXES, TMP_VARS};

    #[test]
    fn every_scratch_prefix_variable_has_a_fact_in_the_snapshot() {
        for (prefix, var) in SCRATCH_ENV_PREFIXES {
            assert!(TMP_VARS.contains(var), "{prefix} reads {var}");
        }
    }
}
