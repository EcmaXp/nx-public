use std::collections::HashMap;

const GLOBAL_SPEC: &str = "2CDlNuvVc:f:L:S:T:";

const ALIASES: &[(&str, &str)] = &[
    ("a", "attach-session"),
    ("attach", "attach-session"),
    ("display", "display-message"),
    ("has", "has-session"),
    ("killp", "kill-pane"),
    ("lsp", "list-panes"),
    ("lsw", "list-windows"),
    ("new", "new-session"),
    ("neww", "new-window"),
    ("resizep", "resize-pane"),
    ("respawnp", "respawn-pane"),
    ("selectl", "select-layout"),
    ("selectp", "select-pane"),
    ("set", "set-option"),
    ("show", "show-options"),
    ("splitw", "split-window"),
];

const SPECS: &[(&str, &str)] = &[
    ("attach-session", "dErxc:f:t:"),
    ("display-message", "aCIlNpvc:d:F:t:"),
    ("has-session", "t:"),
    ("kill-pane", "at:"),
    ("kill-server", ""),
    ("kill-session", "aCt:"),
    ("list-panes", "asF:f:t:"),
    ("list-windows", "aF:f:t:"),
    ("new-session", "AdDEPXc:e:F:f:n:s:t:x:y:"),
    ("new-window", "abdkPSc:e:F:n:t:"),
    ("resize-pane", "DLMRTUZt:x:y:"),
    ("respawn-pane", "kc:e:t:"),
    ("select-layout", "Enopt:"),
    ("select-pane", "DdegLlMmRUZP:T:t:"),
    ("set-option", "aFgopqsuUwt:"),
    ("show-options", "AgHpqsvwt:"),
    ("split-window", "bdfhIPvZc:e:F:l:p:t:"),
];

pub struct Global {
    pub socket: Option<String>,
    pub words: Vec<String>,
}

pub fn split_global(argv: &[String]) -> Global {
    match parse_options(GLOBAL_SPEC, argv) {
        Ok((opts, words)) if !opts.has('S') && !opts.has('V') => Global {
            socket: opts.value('L').map(str::to_string),
            words,
        },
        _ => Global {
            socket: None,
            words: Vec::new(),
        },
    }
}

pub fn canonical(word: &str) -> &str {
    ALIASES
        .iter()
        .find(|(alias, _)| *alias == word)
        .map_or(word, |(_, full)| full)
}

pub fn spec(sub: &str) -> Option<&'static str> {
    SPECS
        .iter()
        .find(|(name, _)| *name == sub)
        .map(|(_, spec)| *spec)
}

#[derive(Default)]
pub struct Opts(HashMap<char, Option<String>>);

impl Opts {
    pub fn has(&self, flag: char) -> bool {
        self.0.contains_key(&flag)
    }

    pub fn value(&self, flag: char) -> Option<&str> {
        self.0.get(&flag).and_then(|value| value.as_deref())
    }
}

pub fn parse_options(spec: &str, args: &[String]) -> Result<(Opts, Vec<String>), String> {
    let spec: Vec<char> = spec.chars().collect();
    let takes_value = |flag: char| {
        spec.windows(2)
            .any(|pair| pair[0] == flag && pair[1] == ':')
    };
    let known = |flag: char| flag != ':' && spec.contains(&flag);
    let mut opts = Opts::default();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            i += 1;
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            break;
        }
        let chars: Vec<char> = arg.chars().collect();
        let mut j = 1;
        while j < chars.len() {
            let flag = chars[j];
            if !known(flag) {
                return Err(format!("unknown flag -{flag}"));
            }
            if takes_value(flag) {
                let mut value: String = chars[j + 1..].iter().collect();
                if value.is_empty() {
                    i += 1;
                    value = args
                        .get(i)
                        .cloned()
                        .ok_or_else(|| format!("-{flag} needs a value"))?;
                }
                opts.0.insert(flag, Some(value));
                break;
            }
            opts.0.insert(flag, None);
            j += 1;
        }
        i += 1;
    }
    Ok((opts, args[i..].to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(String::from).collect()
    }

    #[test]
    fn the_socket_name_comes_from_a_separate_or_attached_l_flag() {
        assert_eq!(
            split_global(&words("-L claude-swarm-1 has-session"))
                .socket
                .as_deref(),
            Some("claude-swarm-1")
        );
        assert_eq!(
            split_global(&words("-Lclaude-swarm-2 has-session"))
                .socket
                .as_deref(),
            Some("claude-swarm-2")
        );
        assert_eq!(
            split_global(&words("-L x has-session -t s")).words,
            words("has-session -t s")
        );
    }

    #[test]
    fn version_explicit_socket_paths_and_unknown_global_flags_belong_to_real_tmux() {
        assert!(split_global(&words("-V")).socket.is_none());
        assert!(
            split_global(&words("-S /tmp/sock -L x ls"))
                .socket
                .is_none()
        );
        assert!(split_global(&words("-Q -L x ls")).socket.is_none());
    }

    #[test]
    fn a_valued_flag_takes_the_next_word_or_its_attached_rest() {
        let (opts, rest) =
            parse_options("dPt:F:", &words("-dP -t %0 -F#{pane_id} -- cat")).unwrap();
        assert!(opts.has('d') && opts.has('P'));
        assert_eq!(opts.value('t'), Some("%0"));
        assert_eq!(opts.value('F'), Some("#{pane_id}"));
        assert_eq!(rest, words("cat"));
    }

    #[test]
    fn an_unknown_flag_is_refused_rather_than_skipped() {
        assert_eq!(
            parse_options("t:", &words("-Q -t %0")).err().as_deref(),
            Some("unknown flag -Q")
        );
        assert_eq!(
            parse_options("t:", &words("-t")).err().as_deref(),
            Some("-t needs a value")
        );
    }

    #[test]
    fn aliases_resolve_to_full_command_names() {
        assert_eq!(canonical("show"), "show-options");
        assert_eq!(canonical("split-window"), "split-window");
        assert!(spec("capture-pane").is_none());
    }
}
