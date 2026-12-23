use nx_memory::mask::mask;
use nx_memory::parse::{FileOp, repl_files};
use nx_memory::query::{hangul_stem, pattern, terms};
use nx_memory::sources::Roots;
use nx_memory::store::{
    Hit, SearchRequest, SessionRow, SessionsRequest, Store, chunks, fold, path_match, snippet,
};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions, Permissions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const MAIN: &str = "11111111-1111-4111-8111-111111111111";
const OTHER: &str = "22222222-2222-4222-8222-222222222222";
const CODEX: &str = "33333333-3333-4333-8333-333333333333";

struct Fixture {
    _dir: tempfile::TempDir,
    roots: Roots,
    store: Store,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let roots = Roots {
            claude: root.join("claude/projects"),
            codex: root.join("codex"),
        };
        fs::create_dir_all(roots.claude.join("-repo")).unwrap();
        let store = Store::open(&root.join("index.sqlite3")).unwrap();
        Fixture {
            _dir: dir,
            roots,
            store,
        }
    }

    fn claude_path(&self, session: &str) -> PathBuf {
        self.roots
            .claude
            .join("-repo")
            .join(format!("{session}.jsonl"))
    }

    fn append(&self, path: &Path, rows: &[Value]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        for row in rows {
            writeln!(f, "{row}").unwrap();
        }
    }

    fn index(&mut self) -> usize {
        self.store.index(&self.roots, None).unwrap().events
    }

    fn find(&self, req: SearchRequest) -> Vec<Hit> {
        self.store.search(&SearchRequest { k: 8, ..req }).unwrap()
    }

    fn search(&self, words: &str) -> Vec<Hit> {
        self.find(SearchRequest {
            words: words.into(),
            ..Default::default()
        })
    }
}

fn user(session: &str, ts: &str, text: &str) -> Value {
    json!({"type": "user", "sessionId": session, "timestamp": ts, "cwd": "/repo", "gitBranch": "main",
           "message": {"role": "user", "content": text}})
}

fn assistant(ts: &str, content: Value) -> Value {
    json!({"type": "assistant", "timestamp": ts, "cwd": "/repo", "message": {"role": "assistant", "content": content}})
}

fn tool_result(ts: &str, id: &str, text: &str) -> Value {
    json!({"type": "user", "timestamp": ts, "cwd": "/repo",
           "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "content": text}]}})
}

#[test]
fn a_user_prompt_is_found_with_its_session_and_line() {
    let mut fx = Fixture::new();
    let path = fx.claude_path(MAIN);
    fx.append(
        &path,
        &[
            json!({"type": "mode"}),
            user(
                MAIN,
                "2026-11-01T10:00:00Z",
                "set promptCacheTtl to one hour",
            ),
        ],
    );
    fx.index();
    let hits = fx.search("promptCacheTtl");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].reference, "11111111:2");
    assert_eq!(hits[0].kind, "user");
    assert_eq!(hits[0].cwd.as_deref(), Some("/repo"));
}

#[test]
fn snippets_follow_the_winning_event_after_ranking_and_grouping() {
    let mut fx = Fixture::new();
    let first = format!("walrus   note\n{}", "나".repeat(240));
    let second = format!("{} WALRUS  quokka", "가".repeat(240));
    fx.append(
        &fx.claude_path(MAIN),
        &[
            user(MAIN, "2026-11-01T10:00:00Z", &first),
            user(MAIN, "2026-11-01T10:01:00Z", &second),
        ],
    );
    fx.index();

    let query = SearchRequest {
        words: "walrus quokka".into(),
        ..Default::default()
    };
    let grouped = fx.store.search(&query).unwrap();
    assert_eq!(grouped.len(), 1);
    assert_eq!(grouped[0].reference, "11111111:2");
    assert!(grouped[0].snippet.starts_with('…'));
    assert!(grouped[0].snippet.ends_with("WALRUS quokka"));

    let events = fx.find(SearchRequest {
        events: true,
        ..query
    });
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].snippet, grouped[0].snippet);
    assert_eq!(events[1].reference, "11111111:1");

    let listed = fx.find(SearchRequest {
        provider: Some("claude".into()),
        ..Default::default()
    });
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].reference, "11111111:1");
    assert_eq!(
        listed[0].snippet,
        format!("walrus note {}…", "나".repeat(188))
    );
}

#[test]
fn snippets_keep_the_first_densest_window_in_original_characters() {
    assert_eq!(fold("ASCII İΣ K 설정"), "ascii iσ k 설정");
    let text = format!(
        "{}{} ALPHA ALPHA BETA {} ALPHA BETA",
        "alpha ".repeat(30),
        "İ".repeat(240),
        "끝".repeat(210),
    );
    let patterns = [pattern("alpha"), pattern("beta"), pattern("absent")];
    assert_eq!(
        snippet(&text, &fold(&text), patterns.iter()),
        format!("…{} ALPHA ALPHA BETA {}…", "İ".repeat(49), "끝".repeat(133))
    );
}

#[test]
fn fts_breaks_ties_in_row_order_and_filters_before_the_candidate_limit() {
    let fx = Fixture::new();
    let db = rusqlite::Connection::open(fx._dir.path().join("index.sqlite3")).unwrap();
    db.execute_batch(
        "insert into sessions (id, provider, path, root_id)
         values ('first', 'claude', 'first', 'first'), ('last', 'codex', 'last', 'last');
         with recursive lines(n) as (values(1) union all select n+1 from lines where n < 400)
         insert into events (session_id, line, byte_offset, kind, text)
         select 'first', 401 - n, 0, 'user', 'walrus' from lines;
         insert into events (session_id, line, byte_offset, kind, text)
         values ('last', 1, 0, 'user', 'walrus');
         insert into events_fts(events_fts) values('rebuild');",
    )
    .unwrap();
    let hits = fx.search("walrus");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].reference, "first:400");
    let hits = fx.find(SearchRequest {
        words: "walrus".into(),
        exclude_session: Some("first".into()),
        ..Default::default()
    });
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].reference, "last:1");

    db.execute(
        "update sessions set root_id='parentabc' where id='last'",
        [],
    )
    .unwrap();
    let scoped = fx.find(SearchRequest {
        words: "walrus".into(),
        session: Some("parentab".into()),
        provider: Some("codex".into()),
        kinds: vec!["user".into()],
        ..Default::default()
    });
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0].reference, "last:1");
}

#[test]
fn prefix_ranking_tracks_new_suffixes_and_unicode_normalization() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[user(MAIN, "2026-11-01T10:00:00Z", "ALPHA CAFÉ")],
    );
    fx.index();
    assert_eq!(fx.search("alpha").len(), 1);
    fx.append(
        &fx.claude_path(OTHER),
        &[user(
            OTHER,
            "2026-11-01T10:01:00Z",
            "alpha0 alpha설정 cafeteria",
        )],
    );
    fx.index();
    let db = rusqlite::Connection::open(fx._dir.path().join("index.sqlite3")).unwrap();
    for term in ["alpha", "café", "cafe"] {
        let hits = fx.search(term);
        assert_eq!(hits.len(), 2);
        for hit in hits {
            let raw: f64 = db.query_row(
                "select bm25(events_fts) from events_fts join events e on e.id = events_fts.rowid
                 where events_fts match ?1 and e.session_id = ?2",
                rusqlite::params![format!("\"{term}\"*"), hit.session],
                |r| r.get(0),
            ).unwrap();
            assert_eq!(hit.bm25, raw * 1.1);
        }
    }
}

#[test]
fn a_complete_match_beats_a_stronger_partial_match_at_the_cutoff() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[user(MAIN, "2026-11-01T10:00:00Z", &"zebra ".repeat(80))],
    );
    fx.append(
        &fx.claude_path(OTHER),
        &[user(
            OTHER,
            "2026-11-01T10:01:00Z",
            &format!("zebra lynx {}", "dense ".repeat(120)),
        )],
    );
    fx.index();
    let req = SearchRequest {
        words: "zebra lynx".into(),
        k: 1,
        ..Default::default()
    };
    let both = fx.find(req.clone());
    assert_eq!(both[0].session, OTHER);
    assert_eq!(both[1].session, MAIN);
    assert!(both[1].bm25 < both[0].bm25);
    assert_eq!(fx.store.search(&req).unwrap()[0].session, OTHER);
}

#[test]
fn a_subagent_hit_reports_its_parent_session_as_root() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[user(MAIN, "2026-11-01T10:00:00Z", "review the patch")],
    );
    let agent = fx
        .roots
        .claude
        .join("-repo")
        .join(MAIN)
        .join("subagents/agent-a1b2c3d4e5f6a7b8c.jsonl");
    fx.append(&agent, &[
        json!({"type": "user", "isSidechain": true, "timestamp": "2026-11-01T10:01:00Z", "message": {"content": "find the zebrafish regression"}}),
        assistant("2026-11-01T10:02:00Z", json!([{"type": "text", "text": "The zebrafish regression comes from the cache key change, which dropped the account id from the hash input."}])),
    ]);
    fs::write(
        agent.with_extension("meta.json"),
        r#"{"agentType":"Explore","description":"find regression"}"#,
    )
    .unwrap();
    fx.index();
    let hits = fx.search("zebrafish");
    assert_eq!(hits.len(), 1, "one hit per root session");
    assert_eq!(hits[0].root, MAIN);
    assert_eq!(hits[0].session, "a1b2c3d4e5f6a7b8c");
    assert_eq!(
        hits[0].agent_type.as_deref(),
        Some("Explore: find regression")
    );
}

#[test]
fn a_compaction_summary_is_indexed_as_summary() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[
            json!({"type": "user", "isCompactSummary": true, "timestamp": "2026-11-01T10:00:00Z",
        "message": {"content": "This session is being continued. The quokka migration finished."}}),
        ],
    );
    fx.index();
    assert_eq!(fx.search("quokka")[0].kind, "summary");
}

#[test]
fn codex_prompts_and_apply_patch_files_are_indexed() {
    let mut fx = Fixture::new();
    let path = fx.roots.codex.join(format!(
        "sessions/2026/11/02/rollout-2026-11-02T10-00-00-{CODEX}.jsonl"
    ));
    fx.append(&path, &[
        json!({"type": "session_meta", "timestamp": "2026-11-02T10:00:00Z", "payload": {"id": CODEX, "cwd": "/repo"}}),
        json!({"type": "response_item", "timestamp": "2026-11-02T10:00:01Z", "payload": {"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "<environment_context>x</environment_context>rename the walrus helper"}]}}),
        json!({"type": "response_item", "timestamp": "2026-11-02T10:00:02Z", "payload": {"type": "custom_tool_call", "name": "apply_patch",
            "call_id": "c1", "input": "*** Begin Patch\n*** Update File: src/walrus.rs\n@@\n*** End Patch"}}),
    ]);
    fx.index();
    let hits = fx.search("walrus helper");
    assert_eq!(hits[0].provider, "codex");
    assert_eq!(hits[0].kind, "user");
    assert_eq!(hits[0].title.as_deref(), Some("rename the walrus helper"));
    let by_file = fx.find(SearchRequest {
        file: Some("src/walrus.rs".into()),
        ..Default::default()
    });
    assert_eq!(by_file.len(), 1);
    assert_eq!(by_file[0].kind, "edit");
}

#[test]
fn an_append_is_indexed_from_the_stored_offset() {
    let mut fx = Fixture::new();
    let path = fx.claude_path(MAIN);
    fx.append(
        &path,
        &[user(
            MAIN,
            "2026-11-01T10:00:00Z",
            "first prompt about ocelots",
        )],
    );
    assert_eq!(fx.index(), 1);
    fx.append(
        &path,
        &[user(
            MAIN,
            "2026-11-01T10:05:00Z",
            "second prompt about pangolins",
        )],
    );
    assert_eq!(fx.index(), 1, "only the appended row");
    assert_eq!(fx.search("pangolins")[0].reference, "11111111:2");
    assert_eq!(fx.index(), 0, "an unchanged file is skipped");
}

#[test]
fn a_small_append_after_a_streamed_file_keeps_the_original_line_numbers() {
    let mut fx = Fixture::new();
    let path = fx.claude_path(MAIN);
    fx.append(
        &path,
        &[
            json!({"type": "mode", "padding": "x".repeat(65_536)}),
            user(MAIN, "2026-11-01T10:00:00Z", "first prompt about otters"),
        ],
    );
    assert_eq!(fx.index(), 1);
    fx.append(
        &path,
        &[user(MAIN, "2026-11-01T10:01:00Z", "a second otter")],
    );
    assert_eq!(fx.index(), 1);
    let hits = fx.find(SearchRequest {
        words: "otter".into(),
        events: true,
        ..Default::default()
    });
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].reference, "11111111:3");
    assert_eq!(hits[1].reference, "11111111:2");
}

#[test]
fn a_half_written_last_line_waits_for_the_next_run() {
    let mut fx = Fixture::new();
    let path = fx.claude_path(MAIN);
    fx.append(
        &path,
        &[user(
            MAIN,
            "2026-11-01T10:00:00Z",
            "complete line about ibis",
        )],
    );
    let mut f = OpenOptions::new().append(true).open(&path).unwrap();
    write!(
        f,
        "{}",
        user(MAIN, "2026-11-01T10:01:00Z", "partial line about tapirs")
    )
    .unwrap();
    fx.index();
    assert!(fx.search("tapirs").is_empty());
    writeln!(f).unwrap();
    fx.index();
    assert_eq!(fx.search("tapirs")[0].reference, "11111111:2");
}

#[test]
fn a_file_that_shrank_is_indexed_again_without_duplicates() {
    let mut fx = Fixture::new();
    let path = fx.claude_path(MAIN);
    fx.append(
        &path,
        &[
            user(MAIN, "2026-11-01T10:00:00Z", "keep the axolotl note"),
            user(
                MAIN,
                "2026-11-01T10:01:00Z",
                "a long line that will be dropped when the file is rewritten shorter",
            ),
        ],
    );
    fx.index();
    fs::write(
        &path,
        format!(
            "{}\n",
            user(MAIN, "2026-11-01T10:00:00Z", "keep the axolotl note")
        ),
    )
    .unwrap();
    fx.index();
    assert_eq!(fx.search("axolotl").len(), 1);
    assert!(fx.search("rewritten").is_empty());
}

#[test]
fn key_shaped_strings_never_reach_the_index() {
    let mut fx = Fixture::new();
    let key = format!("sk-ant-api03-{}", "x".repeat(40));
    fx.append(
        &fx.claude_path(MAIN),
        &[
            user(
                MAIN,
                "2026-11-01T10:00:00Z",
                &format!("use key {key} for the lemur job"),
            ),
            json!({"type": "ai-title", "aiTitle": format!("Lemur job with {key}")}),
        ],
    );
    fx.index();
    let hits = fx.search("lemur");
    assert!(!hits[0].snippet.contains("sk-ant"));
    assert!(hits[0].snippet.contains("[secret]"));
    assert!(fx.search("api03").is_empty());
    let row = fx.session(MAIN);
    for field in [&row.first_prompt, &row.title] {
        let text = field.as_deref().unwrap();
        assert!(!text.contains("sk-ant"), "{text}");
        assert!(text.contains("[secret]"), "{text}");
    }
}

#[test]
fn a_key_in_a_codex_first_prompt_never_becomes_the_title() {
    let mut fx = Fixture::new();
    let key = format!("sk-ant-api03-{}", "x".repeat(40));
    codex_session(
        &fx,
        CODEX,
        json!("cli"),
        &format!("deploy with {key} for the tapir job"),
    );
    fx.index();
    let masked = Some("deploy with [secret] for the tapir job");
    let row = fx.session(CODEX);
    assert_eq!(row.title.as_deref(), masked);
    assert_eq!(row.first_prompt.as_deref(), masked);
    assert_eq!(fx.search("tapir")[0].title.as_deref(), masked);
}

fn github_token() -> String {
    format!("ghp_{}", "a".repeat(40))
}

fn line_with_token_at(at: usize, word: &str, token: &str) -> String {
    let fill = at - word.chars().count() - 2;
    format!("{} {word} {token}", "x".repeat(fill))
}

fn codex_call(fx: &Fixture, id: &str, arguments: Value) {
    let path = fx.roots.codex.join(format!(
        "sessions/2026/05/16/rollout-2026-05-16T10-00-00-{id}.jsonl"
    ));
    fx.append(&path, &[
        json!({"type": "response_item", "timestamp": "2026-05-16T10:00:03Z", "payload": {"type": "function_call", "name": "shell",
            "call_id": "c1", "arguments": arguments.to_string()}}),
    ]);
}

#[test]
fn a_key_cut_by_a_clip_is_still_masked() {
    let mut fx = Fixture::new();
    let token = github_token();
    let command = line_with_token_at(290, "quokka", &token);
    assert_eq!(command.find(&token), Some(290));
    fx.append(&fx.claude_path(MAIN), &[
        assistant("2026-11-01T10:00:00Z", json!([{"type": "tool_use", "id": "t1", "name": "Bash",
            "input": {"command": command, "description": "Run the nightly job"}}])),
        json!({"type": "user", "timestamp": "2026-11-01T10:00:01Z", "cwd": "/repo", "message": {"role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "t1", "is_error": true,
                "content": line_with_token_at(290, "numbat", &token)}]}}),
    ]);
    codex_session(&fx, CODEX, json!("cli"), "run the nightly job");
    codex_call(
        &fx,
        CODEX,
        json!({"command": ["bash", "-lc", line_with_token_at(290, "wombat", &token)]}),
    );
    fx.index();
    for word in ["quokka", "numbat", "wombat"] {
        let hits = fx.find(SearchRequest {
            words: word.into(),
            events: true,
            ..Default::default()
        });
        assert_eq!(hits.len(), 1, "{word}");
        assert!(!hits[0].snippet.contains("ghp_"), "{}", hits[0].snippet);
        assert!(hits[0].snippet.contains("[secret]"), "{}", hits[0].snippet);
    }
    for shown in [
        nx_memory::show::show_ref(&fx.store, "11111111", 1, 3, true),
        nx_memory::show::show_session(&fx.store, "11111111"),
        nx_memory::show::show_ref(&fx.store, "33333333", 3, 3, true),
    ] {
        let shown = shown.unwrap();
        assert!(!shown.contains("ghp_"), "{shown}");
    }
}

#[test]
fn a_key_cut_by_a_show_clip_is_still_masked() {
    let mut fx = Fixture::new();
    let token = github_token();
    let tool_use = json!([{"type": "tool_use", "id": "t1", "name": "Bash",
        "input": {"command": line_with_token_at(190, "ocelot", &token)}}]);
    fx.append(
        &fx.claude_path(MAIN),
        &[
            user(
                MAIN,
                "2026-11-01T10:00:00Z",
                &line_with_token_at(390, "ocelot", &token),
            ),
            assistant("2026-11-01T10:00:05Z", tool_use),
        ],
    );
    codex_session(&fx, CODEX, json!("cli"), "run the nightly job");
    codex_call(
        &fx,
        CODEX,
        json!({"cmd": line_with_token_at(180, "ocelot", &token)}),
    );
    fx.index();
    let session = nx_memory::show::show_session(&fx.store, "11111111").unwrap();
    assert!(!session.contains("ghp_"), "{session}");
    assert!(session.contains("ocelot [secret]"), "{session}");
    for (prefix, line) in [("11111111", 2), ("33333333", 3)] {
        let shown = nx_memory::show::show_ref(&fx.store, prefix, line, 0, false).unwrap();
        assert!(!shown.contains("ghp_"), "{shown}");
        assert!(shown.contains("ocelot [secret]"), "{shown}");
    }
}

#[test]
fn an_earlier_memory_search_is_not_found_by_a_later_one() {
    let mut fx = Fixture::new();
    fx.append(&fx.claude_path(MAIN), &[
        assistant("2026-11-01T10:00:00Z", json!([
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "nx-memory search narwhal", "description": "Search narwhal history"}},
            {"type": "tool_use", "id": "t2", "name": "mcp__nx__memory_search", "input": {"query": "narwhal"}},
            {"type": "tool_use", "id": "t3", "name": "Bash", "input": {"command": "nxm show 1f20edfe:12 # narwhal", "description": "Open the narwhal hit"}},
        ])),
        tool_result("2026-11-01T10:00:01Z", "t1", "[main abc1234] narwhal commit in old output"),
    ]);
    fx.index();
    assert!(fx.search("narwhal").is_empty());
}

#[test]
fn a_commit_in_tool_output_is_indexed_once() {
    let mut fx = Fixture::new();
    fx.append(&fx.claude_path(MAIN), &[
        assistant("2026-11-01T10:00:00Z", json!([{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "git commit -m x", "description": "Commit"}}])),
        tool_result("2026-11-01T10:00:01Z", "t1", "[main 0a1b2c3d] feat(nx): add capybara mode\n 1 file changed"),
        tool_result("2026-11-01T10:00:02Z", "t1", "[main 0a1b2c3d] feat(nx): add capybara mode"),
    ]);
    fx.index();
    let hits = fx.find(SearchRequest {
        words: "capybara".into(),
        events: true,
        ..Default::default()
    });
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, "commit");
}

#[test]
fn a_hangul_word_with_another_particle_still_matches() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[user(
            MAIN,
            "2026-11-01T10:00:00Z",
            "프롬프트 캐시 설정이 적용되는지 봐줘",
        )],
    );
    fx.index();
    assert_eq!(fx.search("설정을 바꿨던").len(), 1);
}

#[test]
fn a_repl_edit_on_a_template_path_matches_the_full_path() {
    let mut fx = Fixture::new();
    fx.append(&fx.claude_path(MAIN), &[assistant("2026-11-01T10:00:00Z", json!([{"type": "tool_use", "id": "t1", "name": "REPL",
        "input": {"code": "await edit(\x60\x24{PL}/hooks/memory.ts\x60, 'a', 'b')", "description": "Edit the mod"}}]))]);
    fx.append(
        &fx.claude_path(OTHER),
        &[user(OTHER, "2026-11-01T11:00:00Z", "unrelated")],
    );
    fx.index();
    let found = fx.find(SearchRequest {
        file: Some("plugins/nx/hooks/memory.ts".into()),
        ..Default::default()
    });
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].root, MAIN);
}

#[test]
fn file_hits_keep_the_winning_event_for_each_group_and_reference() {
    let mut fx = Fixture::new();
    let tool = |name: &str, path: &str| json!({"type": "tool_use", "name": name, "input": {"file_path": path}});
    fx.append(
        &fx.claude_path(MAIN),
        &[
            assistant(
                "2026-11-01T10:00:00Z",
                json!([tool("Read", "/old/main.rs")]),
            ),
            assistant(
                "2026-11-01T10:00:10Z",
                json!([tool("Read", "/next/main.rs")]),
            ),
            assistant(
                "2026-11-01T10:00:20Z",
                json!([tool("Edit", "/edit/main.rs"), tool("Read", "/same/main.rs"),]),
            ),
            json!({"type": "custom-title", "customTitle": "read and edit"}),
        ],
    );
    fx.append(
        &fx.claude_path(OTHER),
        &[assistant(
            "2026-11-01T11:00:00Z",
            json!([tool("Read", "/new/main.rs")]),
        )],
    );
    fx.index();
    let by_file = SearchRequest {
        file: Some("main.rs".into()),
        ..Default::default()
    };
    let hits = fx.store.search(&by_file).unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].snippet, "/edit/main.rs");
    assert_eq!(hits[0].score, 2.0);
    assert_eq!(hits[0].title.as_deref(), Some("read and edit"));
    assert_eq!(hits[0].root_ref, "11111111");
    assert_eq!(hits[1].snippet, "/new/main.rs");
    assert_eq!(hits[1].score, 1.0);

    let events = fx.find(SearchRequest {
        events: true,
        ..by_file
    });
    let refs: Vec<_> = events.iter().map(|hit| hit.reference.as_str()).collect();
    assert_eq!(refs, ["11111111:3", "22222222:1", "11111111:2"]);
    assert_eq!(events[2].snippet, "/next/main.rs");
}

#[test]
fn excluding_a_session_hides_only_rows_after_its_last_compaction() {
    let mut fx = Fixture::new();
    fx.append(&fx.claude_path(MAIN), &[
        user(MAIN, "2026-11-01T10:00:00Z", "before compaction: heron plan"),
        json!({"type": "system", "subtype": "compact_boundary", "timestamp": "2026-11-01T11:00:00Z"}),
        user(MAIN, "2026-11-01T12:00:00Z", "after compaction: heron again"),
    ]);
    fx.index();
    let hits = fx.find(SearchRequest {
        words: "heron".into(),
        exclude_session: Some(MAIN.into()),
        events: true,
        ..Default::default()
    });
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].reference, "11111111:1");
}

#[test]
fn the_newest_custom_title_wins() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[
            user(MAIN, "2026-11-01T10:00:00Z", "flamingo setup"),
            json!({"type": "ai-title", "aiTitle": "AI title"}),
            json!({"type": "custom-title", "customTitle": "My flamingo title"}),
        ],
    );
    fx.index();
    let hits = fx.search("flamingo");
    assert_eq!(hits[0].title.as_deref(), Some("My flamingo title"));
    let title = fx.find(SearchRequest {
        words: "flamingo".into(),
        kinds: vec!["title".into()],
        ..Default::default()
    });
    assert_eq!(
        title[0].ts, "2026-11-01T10:00:00Z",
        "a title row takes the session's latest time"
    );
}

#[test]
fn plain_and_punctuated_terms_agree_on_mixed_scripts_and_whitespace() {
    for text in [
        "",
        "a the",
        "github GitHub github",
        "yaml설정　변경사항",
        "테스트\u{b}two",
        "İstanbul 1234 한글",
    ] {
        assert_eq!(terms(text), terms(&format!("!{text}!")));
    }
}

#[test]
fn query_terms_cut_latin_to_five_letters_and_keep_names_whole() {
    let got = terms("Comparator collie_patches.py the db");
    let pairs: Vec<(&str, &str)> = got
        .iter()
        .map(|t| (t.stem.as_str(), t.full.as_str()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("compa", "comparator"),
            ("collie patches py", "collie patches py"),
            ("db", "db")
        ]
    );
}

#[test]
fn hangul_stems_drop_one_particle_but_keep_two_syllables() {
    assert_eq!(hangul_stem("밝기를"), "밝기");
    assert_eq!(hangul_stem("싱크되도록"), "싱크");
    assert_eq!(hangul_stem("설치"), "설치");
    assert_eq!(hangul_stem("터미널과"), "터미널");
}

#[test]
fn a_latin_name_with_a_hangul_particle_searches_the_name() {
    let got = terms("collie를");
    assert_eq!(
        (got[0].stem.as_str(), got[0].full.as_str()),
        ("colli", "collie")
    );
}

#[test]
fn path_match_needs_a_folder_boundary() {
    assert!(path_match(
        "/u/nx/modules/a/collie_patches.py",
        true,
        "collie_patches.py"
    ));
    assert!(path_match(
        "/u/nx/modules/a/collie_patches.py",
        true,
        "modules/a/collie_patches.py"
    ));
    assert!(!path_match(
        "/u/nx/modules/a/xcollie_patches.py",
        true,
        "collie_patches.py"
    ));
    assert!(path_match(
        "/a/collie_patches.py",
        false,
        "modules/a/collie_patches.py"
    ));
    assert!(!path_match(
        "/a/collie_patches.py",
        true,
        "modules/a/collie_patches.py"
    ));
}

#[test]
fn repl_code_yields_edit_and_read_paths() {
    let mut out = Vec::new();
    repl_files(
        "await write('/tmp/x/out.md', s); const t = await file(\x60\x24{D}/in.toml\x60).text()",
        &mut out,
    );
    assert_eq!(
        out,
        vec![
            FileOp {
                kind: "edit",
                path: "/tmp/x/out.md".into(),
                exact: true
            },
            FileOp {
                kind: "read",
                path: "/in.toml".into(),
                exact: false
            },
        ]
    );
}

#[test]
fn long_text_is_cut_into_parts_of_at_most_1500_characters() {
    let text = format!("{}\n\n{}", "a".repeat(1000), "b".repeat(2000));
    let parts = chunks(&text);
    assert!(parts.iter().all(|p| p.chars().count() <= 1500));
    assert_eq!(
        parts
            .iter()
            .map(|p| p.chars().filter(|c| *c != '\n').count())
            .sum::<usize>(),
        3000
    );
}

#[test]
fn chunk_boundaries_count_characters_and_preserve_paragraph_breaks() {
    let full = "한😄".repeat(750);
    let partial = "í".repeat(1498);
    assert_eq!(chunks(&format!("{full}끝")), [full.clone(), "끝".into()]);
    assert_eq!(
        chunks(&format!("{partial}\n\n세상\n\n{full}")),
        [format!("{partial}\n\n세상"), full]
    );
    assert_eq!(chunks("\n\na\n\n\n\nb"), ["a\n\n\n\nb"]);
    assert!(chunks("  \n\n\t").is_empty());
}

#[test]
fn a_private_key_block_is_masked_whole() {
    let text = concat!(
        "before\n-----BEGIN OPENSSH ",
        "PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----\nafter"
    );
    assert_eq!(mask(text), "before\n[secret]\nafter");
}

#[test]
fn age_one_password_and_tailscale_keys_are_masked() {
    let age = format!("AGE-SECRET-KEY-1{}", "Q".repeat(58));
    let service_account = format!("ops_{}", "e".repeat(60));
    let tailnet = format!("tskey-auth-{}", "k".repeat(24));
    for key in [age, service_account, tailnet] {
        assert_eq!(
            mask(&format!("export TOKEN={key} now")),
            "export TOKEN=[secret] now"
        );
    }
    for plain in ["ask the ops_team channel", "a tskey- prefix alone"] {
        assert_eq!(mask(plain), plain);
    }
}

#[test]
fn show_prints_the_turn_around_a_ref() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[
            user(
                MAIN,
                "2026-11-01T10:00:00Z",
                "how do we rotate the gecko token",
            ),
            assistant(
                "2026-11-01T10:00:05Z",
                json!([{"type": "text", "text": "Rotate it with the vault CLI."}]),
            ),
        ],
    );
    fx.index();
    let out = nx_memory::show::show_ref(&fx.store, "11111111", 1, 3, false).unwrap();
    assert!(
        out.contains("▶ 11111111:1 user\nhow do we rotate the gecko token"),
        "{out}"
    );
    assert!(
        out.contains("- 11111111:2 assistant\nRotate it with the vault CLI."),
        "{out}"
    );
}

fn codex_rows(id: &str, prompt: &str) -> Vec<Value> {
    vec![
        json!({"type": "session_meta", "timestamp": "2026-05-16T10:00:00Z", "payload": {"id": id, "cwd": "/repo"}}),
        json!({"type": "response_item", "timestamp": "2026-05-16T10:00:01Z", "payload": {"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "# AGENTS.md instructions\n\n<INSTRUCTIONS>be brief</INSTRUCTIONS>"}]}}),
        json!({"type": "response_item", "timestamp": "2026-05-16T10:00:02Z", "payload": {"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": prompt}]}}),
    ]
}

#[test]
fn an_archived_compressed_codex_session_is_indexed_and_shown() {
    let mut fx = Fixture::new();
    let body: String = codex_rows(CODEX, "revoke every session in this chrome page")
        .iter()
        .map(|r| format!("{r}\n"))
        .collect();
    let packed = ruzstd::encoding::compress_to_vec(
        body.as_bytes(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    let path = fx.roots.codex.join(format!(
        "archived_sessions/rollout-2026-05-16T10-00-00-{CODEX}.jsonl.zst"
    ));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, packed).unwrap();
    fx.index();
    let hits = fx.search("revoke chrome");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session, CODEX);
    assert_eq!(fx.index(), 0, "an unchanged archive is not read again");
    let shown = nx_memory::show::show_ref(&fx.store, "33333333", 3, 1, false).unwrap();
    assert!(
        shown.contains("revoke every session in this chrome page"),
        "{shown}"
    );
}

#[test]
fn a_bad_archive_rolls_back_its_own_changes_and_other_files_still_commit() {
    let mut fx = Fixture::new();
    let path = fx
        .roots
        .codex
        .join(format!("archived_sessions/rollout-demo-{CODEX}.jsonl.zst"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body: String = codex_rows(CODEX, "archive the alpaca")
        .iter()
        .map(|row| format!("{row}\n"))
        .collect();
    fs::write(
        &path,
        ruzstd::encoding::compress_to_vec(
            body.as_bytes(),
            ruzstd::encoding::CompressionLevel::Fastest,
        ),
    )
    .unwrap();
    fx.index();
    fs::write(&path, "malformed archive").unwrap();
    for id in [MAIN, OTHER] {
        fx.append(&fx.claude_path(id), &[user(id, "2026-11-01T10:00:00Z", id)]);
    }
    let report = fx
        .store
        .index(&fx.roots, Some(std::time::Duration::ZERO))
        .unwrap();
    assert_eq!((report.pending, report.files), (3, 0));
    let report = fx.store.index(&fx.roots, None).unwrap();
    assert_eq!((report.pending, report.files), (0, 2));
    assert_eq!(fx.search("alpaca")[0].session, CODEX);
    assert_eq!(fx.sessions(SessionsRequest::default()).len(), 3);
}

#[test]
fn a_codex_agents_md_message_is_neither_a_prompt_nor_the_title() {
    let mut fx = Fixture::new();
    let path = fx.roots.codex.join(format!(
        "sessions/2026/05/16/rollout-2026-05-16T10-00-00-{CODEX}.jsonl"
    ));
    fx.append(&path, &codex_rows(CODEX, "say hello in one short sentence"));
    fx.index();
    assert!(fx.search("INSTRUCTIONS brief").is_empty());
    assert_eq!(
        fx.search("hello sentence")[0].title.as_deref(),
        Some("say hello in one short sentence")
    );
}

#[test]
fn a_filter_without_words_lists_sessions_newest_first() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[user(MAIN, "2026-11-01T10:00:00Z", "older claude prompt")],
    );
    fx.append(
        &fx.claude_path(OTHER),
        &[user(OTHER, "2026-11-03T10:00:00Z", "newer claude prompt")],
    );
    let codex = fx.roots.codex.join(format!(
        "sessions/2026/05/16/rollout-2026-05-16T10-00-00-{CODEX}.jsonl"
    ));
    fx.append(&codex, &codex_rows(CODEX, "a codex prompt"));
    fx.index();
    let claude = fx.find(SearchRequest {
        provider: Some("claude".into()),
        ..Default::default()
    });
    assert_eq!(
        claude.iter().map(|h| h.root.as_str()).collect::<Vec<_>>(),
        vec![OTHER, MAIN]
    );
    let only_codex = fx.find(SearchRequest {
        words: "the".into(),
        provider: Some("codex".into()),
        ..Default::default()
    });
    assert_eq!(
        only_codex.len(),
        1,
        "a query of only common words falls back to listing"
    );
    assert_eq!(only_codex[0].snippet, "a codex prompt");
    assert!(
        fx.search("the").is_empty(),
        "no filter and no searchable word lists nothing"
    );
}

#[test]
fn tied_timestamps_keep_each_filters_original_order() {
    let fx = Fixture::new();
    let db = rusqlite::Connection::open(fx._dir.path().join("index.sqlite3")).unwrap();
    for id in [MAIN, OTHER] {
        db.execute(
            "insert into sessions (id, provider, path, root_id, last_ts)
             values (?1, 'claude', ?1, ?1, '2026-11-01T10:00:00Z')",
            [id],
        )
        .unwrap();
    }
    for id in [OTHER, MAIN] {
        db.execute(
            "insert into events (session_id, line, byte_offset, kind, text)
             values (?1, 1, 0, 'user', ?1)",
            [id],
        )
        .unwrap();
    }
    let request = SearchRequest {
        k: 1,
        ..Default::default()
    };
    let by_provider = fx
        .store
        .search(&SearchRequest {
            provider: Some("claude".into()),
            ..request.clone()
        })
        .unwrap();
    assert_eq!(by_provider[0].root, MAIN);
    let by_kind = fx
        .store
        .search(&SearchRequest {
            kinds: vec!["user".into()],
            ..request
        })
        .unwrap();
    assert_eq!(by_kind[0].root, OTHER);
}

#[test]
fn the_filter_limit_counts_candidates_before_grouping() {
    let fx = Fixture::new();
    let db = rusqlite::Connection::open(fx._dir.path().join("index.sqlite3")).unwrap();
    db.execute_batch(
        "insert into sessions (id, provider, path, root_id, last_ts)
         values ('old', 'claude', 'old', 'old', '2026-11-01'),
                ('new', 'claude', 'new', 'new', '2026-11-02');
         insert into events (session_id, line, byte_offset, kind, text)
         values ('old', 1, 0, 'user', 'outside the limit');
         with recursive lines(n) as (values(1) union all select n+1 from lines where n < 20000)
         insert into events (session_id, line, byte_offset, kind, text)
         select 'new', n, 0, 'user', 'new prompt' from lines;",
    )
    .unwrap();
    let hits = fx.find(SearchRequest {
        provider: Some("claude".into()),
        ..Default::default()
    });
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].reference, "new:1");
}

#[test]
fn a_deleted_transcript_leaves_the_index() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[user(MAIN, "2026-11-01T10:00:00Z", "a test about wombats")],
    );
    fx.index();
    assert_eq!(fx.search("wombats").len(), 1);
    fs::remove_file(fx.claude_path(MAIN)).unwrap();
    let report = fx.store.index(&fx.roots, None).unwrap();
    assert_eq!(report.removed, 1);
    assert!(fx.search("wombats").is_empty());
    assert!(fx.store.session_info("11111111").is_err());
}

#[test]
fn discovery_follows_transcript_links_and_status_does_not_index_changes() {
    let mut fx = Fixture::new();
    let target = fx._dir.path().join("target");
    fx.append(&target, &[user(MAIN, "2026-11-01T10:00:00Z", "first newt")]);
    std::os::unix::fs::symlink(&target, fx.claude_path(MAIN)).unwrap();
    assert_eq!(fx.index(), 1);
    assert_eq!(fx.store.status(&fx.roots).unwrap().pending, 0);
    fx.append(
        &target,
        &[user(MAIN, "2026-11-01T10:10:00Z", "a salamander")],
    );
    assert_eq!(fx.store.status(&fx.roots).unwrap().pending, 1);
    assert!(fx.search("salamander").is_empty());
    assert_eq!(fx.index(), 1);
    assert_eq!(fx.search("salamander").len(), 1);
    fs::remove_file(target).unwrap();
    assert_eq!(fx.store.index(&fx.roots, None).unwrap().removed, 1);
}

#[test]
fn an_unchanged_copy_is_reindexed_when_the_other_source_disappears() {
    let mut fx = Fixture::new();
    let first = fx.claude_path(MAIN);
    let copy = fx.roots.claude.join(format!("-copy/{MAIN}.jsonl"));
    for (path, seconds) in [(&first, 180), (&copy, 60)] {
        fx.append(
            path,
            &[user(MAIN, "2026-11-01T10:00:00Z", "a test about swifts")],
        );
        fs::File::open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
            .unwrap();
    }
    fx.index();
    let recent = SessionsRequest {
        since: Some("1970-01-01T00:03:00".into()),
        ..Default::default()
    };
    let rows = fx.sessions(recent.clone());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].modified, "1970-01-01T00:03:00Z");
    fs::remove_file(first).unwrap();
    let report = fx.store.index(&fx.roots, None).unwrap();
    assert_eq!((report.removed, report.files), (1, 1));
    assert_eq!(fx.search("swifts").len(), 1);
    assert!(fx.sessions(recent).is_empty());
    assert_eq!(fx.session(MAIN).modified, "1970-01-01T00:01:00Z");
}

#[test]
fn an_unreadable_transcript_stays_in_the_index() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[user(MAIN, "2026-11-01T10:00:00Z", "a test about numbats")],
    );
    fx.index();
    assert_eq!(fx.search("numbats").len(), 1);
    let project = fx.roots.claude.join("-repo");
    fs::set_permissions(&project, Permissions::from_mode(0o000)).unwrap();
    let report = fx.store.index(&fx.roots, None);
    fs::set_permissions(&project, Permissions::from_mode(0o755)).unwrap();
    assert_eq!(report.unwrap().removed, 0);
    assert_eq!(fx.search("numbats").len(), 1);
}

#[test]
fn a_user_row_over_one_mebibyte_keeps_its_text() {
    let mut fx = Fixture::new();
    let screenshot = "A".repeat(2 << 20);
    fx.append(
        &fx.claude_path(MAIN),
        &[
            json!({"type": "user", "sessionId": MAIN, "timestamp": "2026-11-01T10:00:00Z", "cwd": "/repo", "gitBranch": "main",
               "message": {"role": "user", "content": [
                   {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": screenshot}},
                   {"type": "text", "text": "a note about quokkas"},
               ]}}),
        ],
    );
    fx.index();
    assert_eq!(fx.search("quokkas").len(), 1);
    let out = nx_memory::show::show_ref(&fx.store, "11111111", 1, 0, false).unwrap();
    assert!(out.contains("a note about quokkas"), "{}", out.len());
}

#[test]
fn a_codex_session_moved_to_the_archive_keeps_its_events() {
    let mut fx = Fixture::new();
    let live = fx.roots.codex.join(format!(
        "sessions/2026/05/16/rollout-2026-05-16T10-00-00-{CODEX}.jsonl"
    ));
    fx.append(&live, &codex_rows(CODEX, "migrate the yak shaving script"));
    fx.index();
    let archived = fx.roots.codex.join(format!(
        "archived_sessions/rollout-2026-05-16T10-00-00-{CODEX}.jsonl"
    ));
    fs::create_dir_all(archived.parent().unwrap()).unwrap();
    fs::rename(&live, &archived).unwrap();
    fx.index();
    let hits = fx.search("yak shaving");
    assert_eq!(hits.len(), 1);
    assert!(
        nx_memory::show::show_ref(&fx.store, "33333333", 3, 0, false)
            .unwrap()
            .contains("yak shaving")
    );
}

#[test]
fn an_index_from_an_older_parser_is_rebuilt_on_open() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[user(MAIN, "2026-11-01T10:00:00Z", "remember the okapi")],
    );
    fx.index();
    let db = fx._dir.path().join("index.sqlite3");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "update meta set value = '0' where key = 'parser_version'",
            [],
        )
        .unwrap();
    fx.store = Store::open(&db).unwrap();
    assert!(fx.search("okapi").is_empty(), "the old rows are dropped");
    fx.index();
    assert_eq!(fx.search("okapi").len(), 1);
}

fn codex_session(fx: &Fixture, id: &str, source: Value, prompt: &str) {
    let path = fx.roots.codex.join(format!(
        "sessions/2026/05/16/rollout-2026-05-16T10-00-00-{id}.jsonl"
    ));
    fx.append(&path, &[
        json!({"type": "session_meta", "timestamp": "2026-05-16T10:00:00Z", "payload": {"id": id, "cwd": "/repo", "source": source}}),
        json!({"type": "response_item", "timestamp": "2026-05-16T10:00:02Z", "payload": {"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": prompt}]}}),
    ]);
}

#[test]
fn a_scripted_codex_prompt_keeps_only_its_opening_part() {
    let mut fx = Fixture::new();
    let diff = format!(
        "Review this diff.\n\n{}\n\ndiff --git a/src/marmot.rs b/src/marmot.rs",
        "context line\n".repeat(200)
    );
    codex_session(&fx, CODEX, json!("exec"), &diff);
    fx.index();
    let opening = fx.search("Review this diff");
    assert_eq!(opening.len(), 1);
    assert_eq!(opening[0].kind, "prompt");
    assert!(
        fx.search("marmot").is_empty(),
        "the pasted diff past the first part is left out"
    );
}

#[test]
fn a_spawned_codex_subagent_reports_its_parent_as_root() {
    let mut fx = Fixture::new();
    let child = "44444444-4444-4444-8444-444444444444";
    codex_session(&fx, CODEX, json!("cli"), "plan the capybara migration");
    codex_session(
        &fx,
        child,
        json!({"subagent": {"thread_spawn": {"parent_thread_id": CODEX, "depth": 1}}}),
        "review the capybara plan for risks",
    );
    fx.index();
    let hits = fx.find(SearchRequest {
        words: "capybara".into(),
        events: true,
        ..Default::default()
    });
    assert!(hits.iter().all(|h| h.root == CODEX), "{hits:?}");
    let task = hits.iter().find(|h| h.session == child).unwrap();
    assert_eq!(task.kind, "task");
}

#[test]
fn a_ref_grows_past_eight_characters_until_it_names_one_session() {
    let mut fx = Fixture::new();
    let a = "019e30b6-ac1b-7661-a581-29464700f139";
    let b = "019e30b6-ae5d-78d1-b793-3f3dabf2f336";
    codex_session(
        &fx,
        a,
        json!("cli"),
        "cleanup brewpkgs with the aardvark tool",
    );
    codex_session(&fx, b, json!("cli"), "brew at user level for the aardvark");
    fx.index();
    let refs: Vec<String> = fx
        .find(SearchRequest {
            words: "aardvark".into(),
            ..Default::default()
        })
        .into_iter()
        .map(|h| h.reference)
        .collect();
    assert_eq!(refs.len(), 2);
    assert!(refs.contains(&"019e30b6-ac:2".to_string()), "{refs:?}");
    assert!(refs.contains(&"019e30b6-ae:2".to_string()), "{refs:?}");
    let shown = nx_memory::show::show_ref(&fx.store, "019e30b6-ac", 2, 0, false).unwrap();
    assert!(shown.contains("▶ 019e30b6-ac:2 user"), "{shown}");
    assert_eq!(fx.store.short_id(MAIN), "11111111");
    for k in [1, 32, 33, 100] {
        let hits = fx
            .store
            .search(&SearchRequest {
                words: "aardvark".into(),
                k,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(hits.len(), k.min(2));
        for hit in hits {
            assert_eq!(hit.root_ref, fx.store.short_id(&hit.root));
        }
    }
}

impl Fixture {
    fn sessions(&self, req: SessionsRequest) -> Vec<SessionRow> {
        self.store.sessions(&req).unwrap()
    }

    fn session(&self, id: &str) -> SessionRow {
        self.sessions(SessionsRequest::default())
            .into_iter()
            .find(|s| s.id == id)
            .unwrap()
    }
}

#[test]
fn each_session_records_where_it_came_from() {
    let mut fx = Fixture::new();
    let guardian = "55555555-5555-4555-8555-555555555555";
    let child = "44444444-4444-4444-8444-444444444444";
    let mut typed = user(MAIN, "2026-11-01T10:00:00Z", "plan the walrus");
    typed["entrypoint"] = json!("sdk-cli");
    fx.append(&fx.claude_path(MAIN), &[typed]);
    fx.append(
        &fx.claude_path(OTHER),
        &[user(OTHER, "2026-11-01T10:00:00Z", "no entrypoint here")],
    );
    let agent = fx
        .roots
        .claude
        .join(format!("-repo/{MAIN}/subagents/agent-a1.jsonl"));
    fx.append(
        &agent,
        &[user("a1", "2026-11-01T10:01:00Z", "look for walrus")],
    );
    codex_session(&fx, CODEX, json!("exec"), "review the walrus diff");
    codex_session(
        &fx,
        guardian,
        json!({"subagent": {"other": "guardian"}}),
        "approve this command",
    );
    codex_session(
        &fx,
        child,
        json!({"subagent": {"thread_spawn": {"parent_thread_id": CODEX, "depth": 1}}}),
        "check the walrus plan",
    );
    fx.index();
    let origin = |id: &str| fx.session(id).origin;
    assert_eq!(origin(MAIN).as_deref(), Some("sdk-cli"));
    assert_eq!(origin(OTHER).as_deref(), Some("cli"));
    assert_eq!(origin("a1").as_deref(), Some("subagent"));
    assert_eq!(fx.session("a1").root_id, MAIN);
    assert_eq!(origin(CODEX).as_deref(), Some("exec"));
    assert_eq!(origin(guardian).as_deref(), Some("guardian"));
    assert_eq!(origin(child).as_deref(), Some("subagent"));
}

#[test]
fn a_codex_thread_source_is_kept() {
    let mut fx = Fixture::new();
    let path = fx.roots.codex.join(format!(
        "sessions/2026/05/16/rollout-2026-05-16T10-00-00-{CODEX}.jsonl"
    ));
    fx.append(&path, &[json!({"type": "session_meta", "timestamp": "2026-05-16T10:00:00Z",
        "payload": {"id": CODEX, "cwd": "/repo", "source": "vscode", "thread_source": "automation"}})]);
    fx.index();
    assert_eq!(
        fx.session(CODEX).thread_source.as_deref(),
        Some("automation")
    );
}

#[test]
fn a_session_keeps_its_opening_prompt_and_counts_messages_across_appends() {
    let mut fx = Fixture::new();
    let path = fx.claude_path(MAIN);
    fx.append(
        &path,
        &[
            json!({"type": "mode"}),
            user(
                MAIN,
                "2026-11-01T10:00:00Z",
                "rename the\n\n   okapi    module",
            ),
            assistant(
                "2026-11-01T10:00:05Z",
                json!([{"type": "text", "text": "ok"}]),
            ),
        ],
    );
    fx.index();
    fx.append(
        &path,
        &[
            tool_result("2026-11-01T10:00:06Z", "t1", "done"),
            user(MAIN, "2026-11-01T10:01:00Z", "now the zebra module"),
        ],
    );
    fx.index();
    let row = fx.session(MAIN);
    assert_eq!(row.first_prompt.as_deref(), Some("rename the okapi module"));
    assert_eq!(row.messages, 4);
    assert_eq!(row.branch.as_deref(), Some("main"));
    assert!(row.modified.ends_with('Z'), "{}", row.modified);
}

#[test]
fn listing_by_id_prefix_ignores_the_folder_and_age_filters() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[user(
            MAIN,
            "2020-01-01T10:00:00Z",
            "an old capybara session",
        )],
    );
    fx.index();
    let narrow = SessionsRequest {
        project: Some("/elsewhere".into()),
        since: Some("2999-01-01".into()),
        ..Default::default()
    };
    assert!(fx.sessions(narrow.clone()).is_empty());
    let by_id = fx.sessions(SessionsRequest {
        ids: vec!["1111".into()],
        ..narrow
    });
    assert_eq!(by_id.len(), 1);
    assert_eq!(by_id[0].id, MAIN);
    assert!(by_id[0].path.ends_with(&format!("{MAIN}.jsonl")));
}

#[test]
fn session_prefixes_match_literally_and_overlapping_prefixes_list_each_id_once() {
    let mut fx = Fixture::new();
    for id in ["A?[*]a", "AX*", "other"] {
        fx.append(&fx.claude_path(id), &[user(id, "2026-11-01T10:00:00Z", id)]);
    }
    fx.index();
    let rows = fx.sessions(SessionsRequest {
        ids: vec!["A?[*]".into(), "A?[*]a".into(), "ax".into()],
        ..Default::default()
    });
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "A?[*]a");
    assert_eq!(fx.store.session_info("A?[*]").unwrap().id, "A?[*]a");
    assert!(fx.store.session_info("A").is_err());
}

#[test]
fn many_literal_prefixes_share_one_ordered_listing() {
    let fx = Fixture::new();
    let db = rusqlite::Connection::open(fx._dir.path().join("index.sqlite3")).unwrap();
    let ids = [
        "0",
        "1",
        "2",
        "Z",
        "z",
        "z*",
        "z☃",
        "\u{d7ff}",
        "\u{e000}",
        "\u{10ffff}x",
    ];
    for (i, id) in ids.into_iter().enumerate() {
        db.execute(
            "insert into sessions (id, provider, path, root_id) values (?1, 'claude', ?1, ?1)",
            [id],
        )
        .unwrap();
        db.execute(
            "insert into sources(path, provider, session_id, size, mtime, offset, line)
             values (?1, 'claude', ?1, 0, ?2, 0, 0)",
            rusqlite::params![id, i as i64 / 3],
        )
        .unwrap();
    }
    let all = fx.sessions(SessionsRequest::default());
    let mut prefixes: Vec<String> = (0..3200).map(|i| format!("p{i:04}")).collect();
    prefixes.extend(["1", "z☃", "z", "z", "\u{d7ff}", "\u{10ffff}"].map(String::from));
    for prefix in [None, Some("")] {
        prefixes.extend(prefix.map(String::from));
        let expected: Vec<_> = all
            .iter()
            .filter(|s| prefixes.iter().any(|p| s.id.starts_with(p)))
            .map(|s| s.id.as_str())
            .collect();
        let rows = fx.sessions(SessionsRequest {
            ids: prefixes.clone(),
            project: Some("/elsewhere".into()),
            since: Some("2999-01-01".into()),
            provider: Some("claude".into()),
            ..Default::default()
        });
        assert_eq!(
            rows.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn recent_sessions_use_the_latest_source_and_inclusive_utc_cutoffs() {
    let fx = Fixture::new();
    let db = rusqlite::Connection::open(fx._dir.path().join("index.sqlite3")).unwrap();
    db.execute_batch(
        "insert into sessions (id, provider, path, root_id) values
           ('a','claude','one','a'), ('b','codex','two','b');
         insert into sources(path, provider, session_id, size, mtime, offset, line) values
           ('one','claude','a',0,0,0,0), ('copy','claude','a',0,86400,0,0),
           ('two','codex','b',0,86399,0,0);",
    )
    .unwrap();
    let ids = |since: &str| {
        fx.sessions(SessionsRequest {
            since: Some(since.into()),
            ..Default::default()
        })
        .into_iter()
        .map(|row| row.id)
        .collect::<Vec<_>>()
    };
    assert_eq!(ids("1970-01-01T23:59:59"), ["a", "b"]);
    assert_eq!(ids("1970-01-02"), ["a"]);
    assert_eq!(ids("1970-01-02T00:00:00"), ["a"]);
    assert!(ids("1970-01-02T00:00:01").is_empty());
    assert_eq!(ids("1970-01-01T23:59:59Z"), ["a"]);
    assert_eq!(ids("1970-01"), ["a", "b"]);
}

#[test]
fn listing_filters_by_folder_and_provider() {
    let mut fx = Fixture::new();
    fx.append(
        &fx.claude_path(MAIN),
        &[user(MAIN, "2026-11-01T10:00:00Z", "a repo session")],
    );
    codex_session(&fx, CODEX, json!("cli"), "a codex session");
    fx.index();
    let ids = |req: SessionsRequest| -> Vec<String> {
        fx.sessions(req).into_iter().map(|s| s.id).collect()
    };
    assert_eq!(
        ids(SessionsRequest {
            provider: Some("codex".into()),
            ..Default::default()
        }),
        vec![CODEX]
    );
    assert_eq!(
        ids(SessionsRequest {
            project: Some("/repo/".into()),
            ..Default::default()
        })
        .len(),
        2
    );
    assert!(
        ids(SessionsRequest {
            project: Some("/rep".into()),
            ..Default::default()
        })
        .is_empty()
    );
}

#[test]
fn the_branch_filter_matches_part_of_the_branch_name() {
    let mut fx = Fixture::new();
    let mut row = user(MAIN, "2026-11-01T10:00:00Z", "tune the narwhal cache");
    row["gitBranch"] = json!("user/narwhal-cache");
    fx.append(&fx.claude_path(MAIN), &[row]);
    fx.append(
        &fx.claude_path(OTHER),
        &[user(
            OTHER,
            "2026-11-01T10:00:00Z",
            "tune the narwhal cache too",
        )],
    );
    fx.index();
    let hits = fx.find(SearchRequest {
        words: "narwhal".into(),
        branch: Some("NARWHAL".into()),
        ..Default::default()
    });
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session, MAIN);
    let listed = fx.sessions(SessionsRequest {
        branch: Some("narwhal".into()),
        ..Default::default()
    });
    assert_eq!(listed.len(), 1);
}

#[test]
fn an_index_without_the_session_columns_is_rebuilt_with_them() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.sqlite3");
    let old = rusqlite::Connection::open(&db).unwrap();
    old.execute_batch(
        "create table sessions (id text primary key, provider text not null, path text not null, root_id text not null,
            agent_type text, cwd text, branch text, title text, custom_title text, first_ts text, last_ts text, boundary text);
         create table meta (key text primary key, value text);
         insert into meta values ('parser_version', '3');",
    )
    .unwrap();
    drop(old);
    let mut store = Store::open(&db).unwrap();
    let root = dir.path().join("claude/projects/-repo");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join(format!("{MAIN}.jsonl")),
        format!(
            "{}\n",
            user(MAIN, "2026-11-01T10:00:00Z", "rebuild the ibex")
        ),
    )
    .unwrap();
    let roots = Roots {
        claude: dir.path().join("claude/projects"),
        codex: dir.path().join("codex"),
    };
    store.index(&roots, None).unwrap();
    let rows = store.sessions(&SessionsRequest::default()).unwrap();
    assert_eq!(rows[0].first_prompt.as_deref(), Some("rebuild the ibex"));
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn the_index_file_is_private_to_its_owner() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("state");
    let db = folder.join("index.sqlite3");
    let _store = Store::open(&db).unwrap();
    assert_eq!(mode(&db) & 0o077, 0, "{:o}", mode(&db));
    assert_eq!(mode(&folder), 0o700, "{:o}", mode(&folder));
}

#[test]
fn an_index_that_others_could_read_is_tightened_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.sqlite3");
    fs::write(&db, "").unwrap();
    fs::set_permissions(&db, Permissions::from_mode(0o644)).unwrap();
    let _store = Store::open(&db).unwrap();
    assert_eq!(mode(&db), 0o600, "{:o}", mode(&db));
}

#[test]
fn the_wal_and_shm_files_of_a_readable_index_are_tightened_too() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.sqlite3");
    let held = rusqlite::Connection::open(&db).unwrap();
    held.query_row("pragma journal_mode=wal", [], |_| Ok(()))
        .unwrap();
    held.execute_batch("create table kept (id integer)")
        .unwrap();
    let files = ["", "-wal", "-shm"].map(|s| PathBuf::from(format!("{}{s}", db.display())));
    for file in &files {
        fs::set_permissions(file, Permissions::from_mode(0o644)).unwrap();
    }
    let _store = Store::open(&db).unwrap();
    for file in &files {
        assert_eq!(mode(file), 0o600, "{} {:o}", file.display(), mode(file));
    }
}

#[test]
fn an_existing_parent_folder_keeps_its_mode() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("shared");
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, Permissions::from_mode(0o755)).unwrap();
    let _store = Store::open(&folder.join("index.sqlite3")).unwrap();
    assert_eq!(mode(&folder), 0o755, "{:o}", mode(&folder));
}
