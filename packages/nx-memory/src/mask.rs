use regex::Regex;
use std::borrow::Cow;
use std::sync::LazyLock;

pub const MARK: &str = "[secret]";

static PREFILTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"sk-ant-|sk-proj-|sk-[A-Za-z0-9_-]{32}|AKIA[0-9A-Z]|gh[pousr]_|github_pat_|AIza|xox[abprs]-|hf_[A-Za-z0-9]|PRIVATE KEY-----|AGE-SECRET-KEY-1|ops_[A-Za-z0-9]|tskey-",
    )
    .unwrap()
});

static PRIVATE_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)")
        .unwrap()
});

static PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"sk-ant-[A-Za-z0-9_\-]{20,}",
        r"\bsk-(?:proj-)?[A-Za-z0-9_\-]{32,}",
        r"\bgh[pousr]_[A-Za-z0-9]{36,}|\bgithub_pat_[A-Za-z0-9_]{60,}",
        r"\bAKIA[0-9A-Z]{16}\b",
        r"\bAIza[0-9A-Za-z_\-]{35}\b",
        r"\bxox[abprs]-[A-Za-z0-9\-]{10,}",
        r"\bhf_[A-Za-z0-9]{30,}",
        r"\bAGE-SECRET-KEY-1[0-9A-Z]{20,}",
        r"\bops_[A-Za-z0-9_\-=+/]{40,}",
        r"\btskey-[a-z]+-[A-Za-z0-9\-]{20,}",
    ]
    .iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});

pub fn mask(text: &str) -> Cow<'_, str> {
    if !PREFILTER.is_match(text) {
        return Cow::Borrowed(text);
    }
    let mut out = PRIVATE_BLOCK.replace_all(text, MARK).into_owned();
    for rx in PATTERNS.iter() {
        out = rx.replace_all(&out, MARK).into_owned();
    }
    Cow::Owned(out)
}
