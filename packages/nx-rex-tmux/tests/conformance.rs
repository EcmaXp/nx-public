use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_nx-rex-tmux");
const FIXTURE: &str = include_str!("fixtures/claude-2.1.340-external.jsonl");
const SENTINEL: &str = "SENTINEL-VERIFY-KEY";
const FAKE_REX: &str = r#"#!/bin/sh
d=$(dirname "$0")
line=""
sep=""
for a in "$@"; do line="$line$sep$a"; sep=$(printf '\037'); done
printf '%s\036' "$line" >> "$d/rex-calls"
case "$1" in
run|split)
  n=$(cat "$d/rex-next" 2>/dev/null || echo 1)
  echo $((n + 1)) > "$d/rex-next"
  echo "block:fake-$n" >> "$d/rex-live"
  if [ "$1" = run ]; then w="window:fake-$n"; else w="window:fake-split"; fi
  printf '{"window_id":"%s","block_ids":["block:fake-%s"]}\n' "$w" "$n"
  ;;
block)
  case "$2" in
  ls)
    printf '{"blocks":['
    comma=""
    if [ -f "$d/rex-live" ]; then
      while read -r b; do printf '%s{"block_id":"%s"}' "$comma" "$b"; comma=","; done < "$d/rex-live"
    fi
    printf ']}\n'
    ;;
  close)
    shift 2
    rc=0
    for b in "$@"; do
      if [ -f "$d/rex-live" ] && grep -qx "$b" "$d/rex-live"; then
        grep -vx "$b" "$d/rex-live" > "$d/rex-live.tmp"
        mv "$d/rex-live.tmp" "$d/rex-live"
      else
        echo "Error: block target \"$b\" not found" >&2
        rc=1
      fi
    done
    exit $rc
    ;;
  esac
  ;;
esac
exit 0
"#;
const STUB_TMUX: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$(dirname "$0")/tmux-calls"
[ "$1" = -V ] && { echo 'tmux stub'; exit 0; }
exit 1
"#;

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Harness {
    dir: PathBuf,
    fakebin: PathBuf,
    root: PathBuf,
    socket: String,
}

impl Harness {
    fn new() -> Self {
        let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("nx-rex-tmux-{}-{unique}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fakebin = dir.join("fakebin");
        let root = dir.join("state");
        std::fs::create_dir_all(&fakebin).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        for (name, body) in [("rex", FAKE_REX), ("tmux", STUB_TMUX)] {
            let path = fakebin.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let socket = format!("claude-swarm-{}", std::process::id());
        Harness {
            dir,
            fakebin,
            root,
            socket,
        }
    }

    fn run_with(&self, argv: &[&str], env: &[(&str, &str)]) -> Output {
        let path = format!(
            "{}:{}",
            self.fakebin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut command = Command::new(BIN);
        command
            .args(argv)
            .env_remove("TMUX")
            .env_remove("NX_REX_TMUX")
            .env("PATH", path)
            .env("REX_BLOCK", "block:leader")
            .env("NX_REX_TMUX_STATE", &self.root)
            .env("NX_REX_TMUX_TRACE", "1");
        for (key, value) in env {
            command.env(key, value);
        }
        command.output().unwrap()
    }

    fn run(&self, argv: &[&str]) -> Output {
        self.run_with(argv, &[])
    }

    fn swarm<'a>(&'a self, words: &[&'a str]) -> Vec<&'a str> {
        [&["-L", self.socket.as_str()][..], words].concat()
    }

    fn rex_calls(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.fakebin.join("rex-calls"))
            .unwrap_or_default()
            .split('\x1e')
            .filter(|call| !call.is_empty())
            .map(|call| call.split('\x1f').map(str::to_string).collect())
            .collect()
    }

    fn state_file(&self) -> PathBuf {
        self.root.join(format!("{}.json", self.socket))
    }

    fn replay(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for line in FIXTURE.lines() {
            let row: Value = serde_json::from_str(line).unwrap();
            let argv: Vec<String> = row["argv"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| {
                    a.as_str()
                        .unwrap()
                        .replace("claude-swarm-{LEADER}", &self.socket)
                })
                .collect();
            let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
            let out = self.run(&refs);
            let label = argv.get(2).cloned().unwrap_or_else(|| argv[0].clone());
            let rc = out.status.code().unwrap_or(-1);
            let stdout = String::from_utf8_lossy(&out.stdout);
            if Some(i64::from(rc)) != row["rc"].as_i64() {
                let stderr = String::from_utf8_lossy(&out.stderr);
                problems.push(format!(
                    "{label}: rc {rc} != {} ({})",
                    row["rc"],
                    stderr.trim()
                ));
            }
            if let Some(expected) = row["stdout"].as_str().filter(|e| stdout != *e) {
                problems.push(format!("{label}: stdout {stdout:?} != {expected:?}"));
            }
            if let Some(prefix) = row["stdout_prefix"]
                .as_str()
                .filter(|p| !stdout.starts_with(*p))
            {
                problems.push(format!("{label}: stdout {stdout:?} lacks {prefix:?}"));
            }
        }
        problems
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn read_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|t| t.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

fn shape(call: &[String]) -> Value {
    let Some(dash) = call.iter().position(|a| a == "--") else {
        return json!(call);
    };
    let head = &call[..dash];
    let body = &call[dash + 1..];
    let label = &head[head.iter().position(|a| a == "--label").unwrap() + 1];
    let names_itself = body[4].contains(&format!("--agent-name {label}"));
    json!([
        head,
        [
            &body[0],
            &body[1],
            &body[3],
            names_itself,
            &body[5],
            &body[6]
        ]
    ])
}

#[test]
fn replays_the_recorded_claude_2_1_340_session() {
    let h = Harness::new();
    let problems = h.replay();
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn the_first_teammate_splits_beside_the_leader_and_the_rest_beside_their_anchor() {
    let h = Harness::new();
    assert!(h.replay().is_empty());
    let ops: Vec<Value> = h
        .rex_calls()
        .iter()
        .filter(|c| c[..2] != ["block", "ls"])
        .map(|c| shape(c))
        .collect();
    let expected = vec![
        json!([
            [
                "split",
                "-b",
                "block:leader",
                "--split",
                "right",
                "--ratio",
                "70",
                "--focus=false",
                "--json",
                "--label",
                "gamma"
            ],
            ["sh", "-c", "sh", true, "gamma", "/tmp/rex-tmux-work"]
        ]),
        json!([
            [
                "split",
                "-b",
                "block:fake-1",
                "--split",
                "below",
                "--focus=false",
                "--json",
                "--label",
                "delta"
            ],
            ["sh", "-c", "sh", true, "delta", "/tmp/rex-tmux-work"]
        ]),
        json!(["block", "close", "block:fake-1"]),
        json!(["block", "close", "block:fake-2"]),
    ];
    assert_eq!(ops, expected);
    assert!(!h.state_file().exists());
}

#[test]
fn keeps_the_verify_key_out_of_every_log() {
    let h = Harness::new();
    assert!(h.replay().is_empty());
    let logs: String = std::fs::read_dir(&h.root)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .collect();
    assert!(!logs.contains(SENTINEL));
    assert!(logs.contains("--agent-id"));
}

#[test]
fn concurrent_splits_get_unique_pane_ids() {
    let h = Harness::new();
    let first = h.run(&h.swarm(&[
        "new-session",
        "-d",
        "-s",
        "claude-swarm",
        "-n",
        "swarm-view",
        "-P",
        "-F",
        "#{pane_id}",
    ]));
    assert_eq!(String::from_utf8_lossy(&first.stdout), "%0\n");
    let split = h.swarm(&[
        "split-window",
        "-d",
        "-t",
        "%0",
        "-v",
        "-P",
        "-F",
        "#{pane_id}",
        "--",
        "cat",
    ]);
    let mut ids: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8).map(|_| scope.spawn(|| h.run(&split))).collect();
        handles
            .into_iter()
            .map(|t| {
                String::from_utf8_lossy(&t.join().unwrap().stdout)
                    .trim()
                    .to_string()
            })
            .collect()
    });
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 8, "{ids:?}");
    assert!(h.run(&h.swarm(&["kill-server"])).status.success());
    assert!(!h.state_file().exists());
}

#[test]
fn a_dead_leaders_blocks_close_at_the_next_has_session() {
    let h = Harness::new();
    std::fs::write(h.fakebin.join("rex-live"), "block:fake-dead\n").unwrap();
    std::fs::write(h.fakebin.join("rex-next"), "100\n").unwrap();
    let dead = json!({
        "sessions": ["claude-swarm"],
        "windows": [{"id": "@0", "name": "swarm-view", "session": "claude-swarm"}],
        "panes": [{"id": "%0", "window": "@0", "block": "block:fake-dead"}]
    });
    let dead_file = h.root.join("claude-swarm-999999.json");
    std::fs::write(&dead_file, dead.to_string()).unwrap();
    std::fs::write(h.root.join("claude-swarm-999999.lock"), "").unwrap();
    let stale_lock = h.root.join("claude-swarm-999998.lock");
    std::fs::write(&stale_lock, "").unwrap();
    let out = h.run(&h.swarm(&["has-session", "-t", "claude-swarm"]));
    assert_eq!(out.status.code(), Some(1));
    let close = vec![
        "block".to_string(),
        "close".to_string(),
        "block:fake-dead".to_string(),
    ];
    assert!(h.rex_calls().contains(&close));
    assert!(!dead_file.exists());
    assert!(!stale_lock.exists());
    assert!(!h.root.join("claude-swarm-999999.lock").exists());
}

#[test]
fn other_sockets_and_calls_outside_rex_reach_the_real_tmux() {
    let h = Harness::new();
    let version = h.run(&["-V"]);
    assert_eq!(String::from_utf8_lossy(&version.stdout), "tmux stub\n");
    let has = h.swarm(&["has-session", "-t", "claude-swarm"]);
    h.run_with(&has, &[("REX_BLOCK", "")]);
    h.run_with(&has, &[("NX_REX_TMUX", "off")]);
    h.run_with(&has, &[("TMUX", "/tmp/tmux-1/default,1,0")]);
    h.run(&["-L", "probe", "has-session", "-t", "x"]);
    h.run(&["-S", "/tmp/elsewhere", "-L", &h.socket, "ls"]);
    let calls = read_lines(&h.fakebin.join("tmux-calls"));
    let expected = [
        "-V".to_string(),
        format!("-L {} has-session -t claude-swarm", h.socket),
        format!("-L {} has-session -t claude-swarm", h.socket),
        format!("-L {} has-session -t claude-swarm", h.socket),
        "-L probe has-session -t x".to_string(),
        format!("-S /tmp/elsewhere -L {} ls", h.socket),
    ];
    assert_eq!(calls, expected);
    assert!(h.rex_calls().is_empty());
    assert!(!h.state_file().exists());
}

#[test]
fn unknown_commands_and_flags_are_refused_and_logged() {
    let h = Harness::new();
    let capture = h.run(&h.swarm(&["capture-pane", "-p"]));
    assert_eq!(capture.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&capture.stderr).contains("unsupported"));
    let flag = h.run(&h.swarm(&["split-window", "-Q", "-t", "%0"]));
    assert!(String::from_utf8_lossy(&flag.stderr).contains("unknown flag -Q"));
    let log = read_lines(&h.root.join("unsupported.log"));
    assert_eq!(log.len(), 2);
    assert!(log[0].contains("capture-pane") && log[1].contains("-Q"));
}

#[test]
fn a_second_shim_build_on_path_is_skipped_instead_of_looping() {
    let h = Harness::new();
    let other = h.dir.join("other-shim");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::copy(BIN, other.join("tmux")).unwrap();
    let itself = h.dir.join("self-shim");
    std::fs::create_dir_all(&itself).unwrap();
    std::os::unix::fs::symlink(BIN, itself.join("tmux")).unwrap();
    let path = format!(
        "{}:{}:{}:{}",
        other.display(),
        itself.display(),
        h.fakebin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut child = Command::new(BIN)
        .arg("-V")
        .env("PATH", path)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("the shims kept exec'ing each other");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "tmux stub\n");
}

#[test]
fn a_swarm_socket_owned_by_another_process_reaches_the_real_tmux() {
    let h = Harness::new();
    let out = h.run(&["-L", "claude-swarm-1", "has-session", "-t", "claude-swarm"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        read_lines(&h.fakebin.join("tmux-calls")),
        ["-L claude-swarm-1 has-session -t claude-swarm"]
    );
    assert!(h.rex_calls().is_empty());
    let log = read_lines(&h.root.join("unsupported.log"));
    assert!(log.len() == 1 && log[0].contains("does not own"), "{log:?}");
}
