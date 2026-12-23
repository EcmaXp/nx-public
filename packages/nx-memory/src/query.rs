use regex::Regex;
use std::sync::LazyLock;

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\W_]+(?:[_./-][^\W_]+)*").unwrap());
static APOSTROPHE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"['’][^\W_]+").unwrap());
static SEPARATOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[_./-]").unwrap());

const LATIN_STEM: usize = 5;
const STOP: &[&str] = &[
    "the",
    "and",
    "for",
    "how",
    "what",
    "did",
    "was",
    "were",
    "with",
    "that",
    "this",
    "have",
    "has",
    "had",
    "you",
    "we",
    "our",
    "us",
    "is",
    "it",
    "its",
    "of",
    "to",
    "in",
    "on",
    "at",
    "by",
    "as",
    "be",
    "an",
    "or",
    "do",
    "does",
    "are",
    "from",
    "when",
    "where",
    "which",
    "who",
    "why",
    "remember",
    "again",
    "about",
    "into",
    "there",
    "then",
    "py",
    "md",
    "js",
    "ts",
    "json",
    "jsonl",
    "txt",
    "html",
    "그리고",
    "다시",
    "해줘",
    "해서",
    "이거",
    "그거",
    "저거",
    "어떻게",
    "무엇",
    "뭐였",
    "했던",
    "있는",
    "하는",
    "그때",
    "지난번",
    "전에",
    "확인해줘",
    "알려줘",
    "찾아줘",
];
const HANGUL_ENDINGS: &[&str] = &[
    "에서는",
    "되도록",
    "으로",
    "에서",
    "까지",
    "부터",
    "처럼",
    "하고",
    "해서",
    "했던",
    "하는",
    "도록",
    "이랑",
    "에게",
    "한테",
    "했다",
    "한다",
    "을",
    "를",
    "이",
    "가",
    "은",
    "는",
    "에",
    "의",
    "도",
    "로",
    "와",
    "과",
    "만",
    "서",
    "게",
    "고",
    "던",
    "된",
    "한",
    "할",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Term {
    pub stem: String,
    pub full: String,
}

fn is_hangul(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

pub fn is_phrase(term: &str) -> bool {
    term.contains(' ')
}

pub fn is_exact(term: &str) -> bool {
    is_phrase(term) || (term.chars().count() <= 2 && !term.chars().any(is_hangul))
}

pub fn hangul_stem(word: &str) -> String {
    let chars = word.chars().count();
    if chars < 3 {
        return word.to_string();
    }
    for ending in HANGUL_ENDINGS {
        if let Some(rest) = word.strip_suffix(ending)
            && rest.chars().count() >= 2
        {
            return rest.to_string();
        }
    }
    word.to_string()
}

fn latin_stem(word: &str) -> String {
    word.chars().take(LATIN_STEM).collect()
}

fn word_term(word: &str) -> Option<Term> {
    if STOP.contains(&word) {
        return None;
    }
    let hangul = word.chars().filter(|c| is_hangul(*c)).count();
    let total = word.chars().count();
    if hangul == total {
        let stem = hangul_stem(word);
        return (stem.chars().count() >= 2 || total >= 2).then(|| Term {
            stem,
            full: word.to_string(),
        });
    }
    if hangul > 0 {
        let base: String = word.chars().take_while(|c| !is_hangul(*c)).collect();
        if base.chars().count() >= 2 && word.chars().skip(base.chars().count()).all(is_hangul) {
            return Some(Term {
                stem: latin_stem(&base),
                full: base,
            });
        }
        return Some(Term {
            stem: word.to_string(),
            full: word.to_string(),
        });
    }
    (total >= 2).then(|| Term {
        stem: latin_stem(word),
        full: word.to_string(),
    })
}

pub fn terms(query: &str) -> Vec<Term> {
    let lower = query.to_lowercase();
    let mut out: Vec<Term> = Vec::new();
    if lower
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c.is_whitespace() || is_hangul(c))
    {
        for term in lower.split_whitespace().filter_map(word_term) {
            if !out.contains(&term) {
                out.push(term);
            }
        }
        return out;
    }
    let cleaned = APOSTROPHE.replace_all(&lower, "");
    for m in WORD.find_iter(&cleaned) {
        let word = m.as_str();
        let parts: Vec<&str> = SEPARATOR.split(word).filter(|p| !p.is_empty()).collect();
        let term = if parts.len() > 1 {
            let phrase = parts.join(" ");
            Some(Term {
                stem: phrase.clone(),
                full: phrase,
            })
        } else {
            word_term(word)
        };
        if let Some(term) = term
            && !out.contains(&term)
        {
            out.push(term);
        }
    }
    out
}

pub fn words(terms: &[Term]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in terms {
        for w in [&t.stem, &t.full] {
            if !out.contains(w) {
                out.push(w.clone());
            }
        }
    }
    out
}

pub fn fts(term: &str) -> String {
    let quoted = format!("\"{}\"", term.replace('"', "\"\""));
    if is_exact(term) {
        quoted
    } else {
        format!("{quoted}*")
    }
}

pub fn pattern(term: &str) -> Regex {
    let body = term
        .split(' ')
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join(r"[\W_]+");
    let tail = if is_exact(term) { r"\b" } else { "" };
    Regex::new(&format!(r"\b{body}{tail}")).unwrap()
}

pub fn whole(term: &str) -> Regex {
    let body = term
        .split(' ')
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join(r"[\W_]+");
    Regex::new(&format!(r"\b{body}\b")).unwrap()
}
