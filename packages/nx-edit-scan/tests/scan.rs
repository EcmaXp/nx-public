use std::io::Write;
use std::process::{Command, Output, Stdio};

use nx_edit_scan::{Kind, Report, respond, scan, unterminated};
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_nx-edit-scan");
const COMMAND_OVERRIDE: &str = "NX_EDIT_SCAN_CMD";

fn edit(path: &str, old: &str, new: &str) -> Value {
    json!({"tool_name": "Edit", "tool_input": {"file_path": path, "old_string": old, "new_string": new}})
}

fn write(path: &str, content: &str) -> Value {
    json!({"tool_name": "Write", "tool_input": {"file_path": path, "content": content}})
}

fn bash(command: &str) -> Value {
    json!({"tool_name": "Bash", "tool_input": {"command": command}})
}

fn added(payload: &Value) -> usize {
    printed_like_the_library(payload);
    scan(payload).iter().map(|report| report.added).sum()
}

fn only(payload: &Value) -> Report {
    printed_like_the_library(payload);
    let mut reports = scan(payload);
    assert_eq!(reports.len(), 1, "expected exactly one report");
    reports.pop().expect("report")
}

fn command() -> Command {
    let line = std::env::var(COMMAND_OVERRIDE).unwrap_or_default();
    let mut words = line.split_whitespace();
    let mut command = Command::new(words.next().unwrap_or(BIN));
    command.args(words);
    command
}

fn printed_by(line: Option<String>) -> Vec<u8> {
    line.map(|line| format!("{line}\n"))
        .unwrap_or_default()
        .into_bytes()
}

fn run(stdin: &str) -> Output {
    #[cfg(unix)]
    if let Some(socket) = std::env::var_os("NX_EDIT_SCAN_SOCKET") {
        use std::net::Shutdown;
        use std::os::unix::{net::UnixStream, process::ExitStatusExt};

        let mut stream = UnixStream::connect(socket).expect("connect to Wasm runner");
        stream.write_all(stdin.as_bytes()).expect("write");
        stream.shutdown(Shutdown::Write).expect("end request");
        let (code, stdout, stderr): (u8, String, String) =
            serde_json::from_reader(std::io::BufReader::new(stream))
                .expect("read Wasm runner output");
        return Output {
            status: std::process::ExitStatus::from_raw(i32::from(code) << 8),
            stdout: stdout.into_bytes(),
            stderr: stderr.into_bytes(),
        };
    }
    let mut child = command()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(stdin.as_bytes())
        .expect("write");
    child.wait_with_output().expect("wait")
}

fn assert_silent(stdin: &str, what: &str) {
    let out = run(stdin);
    assert_eq!(out.status.code(), Some(0), "{what}: exit code");
    assert!(out.stdout.is_empty(), "{what}: stdout");
    assert!(out.stderr.is_empty(), "{what}: stderr");
}

fn printed_like_the_library(payload: &Value) {
    let stdin = payload.to_string();
    let out = run(&stdin);
    assert_eq!(out.status.code(), Some(0), "{stdin}: exit code");
    assert!(out.stderr.is_empty(), "{stdin}: stderr");
    assert_eq!(out.stdout, printed_by(respond(&stdin)), "{stdin}: stdout");
}

#[test]
fn the_helpers_send_each_payload_through_the_command() {
    let payload = edit("/tmp/x.py", "a = 1", "# set a\na = 1");
    assert_eq!(added(&payload), 1);
    assert!(!run(&payload.to_string()).stdout.is_empty());
}

#[test]
fn one_added_python_comment_counts() {
    assert_eq!(added(&edit("/tmp/x.py", "a = 1", "# set a\na = 1")), 1);
}

#[test]
fn removing_a_comment_counts_nothing() {
    assert_eq!(added(&edit("/tmp/x.py", "# set a\na = 1", "a = 1")), 0);
}

#[test]
fn reindenting_a_commented_block_counts_nothing() {
    let payload = edit(
        "/tmp/x.py",
        "# c\nif x:\n  y",
        "    # c\n    if x:\n        y",
    );
    assert_eq!(added(&payload), 0);
}

#[test]
fn every_line_of_a_block_comment_counts() {
    let payload = edit(
        "/tmp/l.rs",
        "let a = 1;",
        "/* why\n * because\n */\nlet a = 1;",
    );
    assert_eq!(added(&payload), 3);
}

#[test]
fn a_url_inside_a_string_is_not_a_comment() {
    let payload = edit("/tmp/a.ts", "x", "const u = \"https://x.dev\";");
    assert_eq!(added(&payload), 0);
}

#[test]
fn a_trailing_yaml_comment_counts() {
    let payload = write(
        "/tmp/a.yml",
        "paths-ignore:\n  - \".*\" # root dotfiles only\n",
    );
    assert_eq!(added(&payload), 1);
}

#[test]
fn a_yaml_block_scalar_of_javascript_counts_only_the_yaml_comments() {
    let content = concat!(
        "# A review that starts before the plan lands is a review of nothing.\n",
        "on:\n",
        "  pull_request:\n",
        "    # Everything else here is Terraform.\n",
        "    paths-ignore:\n",
        "      - \".*\" # root dotfiles only: `*` does not cross `/`\n",
        "      - \"intune/**\" # no Terraform root\n",
        "jobs:\n",
        "  gate:\n",
        "    steps:\n",
        "      - uses: actions/github-script@373c709 # v9.0.0\n",
        "        with:\n",
        "          script: |\n",
        "            // Author and position too: \"Quote reply\" copies raw markdown.\n",
        "            const body = [\n",
        "              '## Terraform plan을 확인한 뒤에 리뷰를 요청해 주세요',\n",
        "              '### What happened',\n",
        "            ].join('\\n');\n",
    );
    assert_eq!(added(&write("/tmp/gate.yml", content)), 5);
}

#[test]
fn a_quoted_markdown_heading_is_not_a_yaml_comment() {
    let payload = write("/tmp/a.yml", "body: |\n  const h = '## What happened';\n");
    assert_eq!(added(&payload), 0);
}

#[test]
fn a_url_fragment_is_not_a_trailing_comment() {
    let payload = write("/tmp/a.yml", "url: \"https://x.dev/a#frag\"\n");
    assert_eq!(added(&payload), 0);
}

#[test]
fn a_multiplication_is_not_a_block_comment_continuation() {
    assert_eq!(added(&write("/tmp/a.ts", "const area = w * h;\n")), 0);
}

#[test]
fn a_vim_string_is_not_a_trailing_comment() {
    assert_eq!(added(&write("/tmp/.vimrc", "let g:x = \"abc\"\n")), 0);
}

#[test]
fn an_unknown_extension_never_counts_a_trailing_comment() {
    assert_eq!(added(&write("/tmp/a.zzz", "attrs // { x = 1; }\n")), 0);
    assert_eq!(added(&write("/tmp/a.zzz", "// why\nattrs\n")), 1);
}

#[test]
fn a_nix_update_operator_is_not_a_comment() {
    assert_eq!(added(&write("/tmp/a.nix", "old // { x = 1; }\n")), 0);
    assert_eq!(added(&write("/tmp/a.nix", "x = 1; # why\n")), 1);
}

#[test]
fn a_trailing_comment_counts_in_every_family() {
    assert_eq!(
        added(&write("/tmp/a.py", "a = 1  # why this constant\n")),
        1
    );
    assert_eq!(added(&write("/tmp/a.ts", "let a = 1; // why\n")), 1);
    assert_eq!(added(&write("/tmp/a.sql", "SELECT 1 -- why\n")), 1);
    assert_eq!(added(&write("/tmp/a.tf", "count = 1 # why\n")), 1);
}

#[test]
fn css_counts_blocks_but_not_custom_properties() {
    assert_eq!(
        added(&write("/tmp/a.css", "/* palette */\n:root{--gap:1}")),
        1
    );
}

#[test]
fn markup_and_sql_and_makefile_are_covered() {
    assert_eq!(added(&write("/tmp/a.html", "<!-- nav -->\n<div/>")), 1);
    assert_eq!(
        added(&edit("/tmp/q.sql", "select 1", "-- rows\nselect 1")),
        1
    );
    assert_eq!(added(&write("/tmp/Makefile", "# build\nall:")), 1);
}

#[test]
fn prose_files_are_out_of_scope() {
    assert_eq!(added(&write("/tmp/a.md", "# heading\ntext")), 0);
    assert_eq!(added(&write("/tmp/a.json", "{\"a\": 1}")), 0);
}

#[test]
fn multiedit_sums_its_edits() {
    let payload = json!({"tool_name": "MultiEdit", "tool_input": {"file_path": "/tmp/x.py", "edits": [
        {"old_string": "a", "new_string": "# one\na"},
        {"old_string": "b", "new_string": "# two\nb"},
    ]}});
    assert_eq!(added(&payload), 2);
}

#[test]
fn a_reported_edit_prints_both_channels() {
    let out = run(&edit("/tmp/x.py", "a = 1", "# set a\na = 1").to_string());
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let printed: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(
        printed["systemMessage"],
        json!("edit-scan: +1 comment line(s) in x.py")
    );
    let hook = &printed["hookSpecificOutput"];
    assert_eq!(hook["hookEventName"], json!("PostToolUse"));
    let context = hook["additionalContext"].as_str().expect("context");
    assert!(context.contains("# set a"), "{context}");
}

#[test]
fn an_overwrite_that_adds_nothing_counts_nothing() {
    let body = "# first comment\n# second comment\na = 1\n";
    let payload = json!({"tool_name": "Write",
        "tool_input": {"file_path": "/tmp/demo.py", "content": body},
        "tool_response": {"type": "update", "originalFile": body, "structuredPatch": []}});
    assert_eq!(added(&payload), 0);
}

#[test]
fn an_overwrite_counts_only_the_surplus() {
    let payload = json!({"tool_name": "Write",
        "tool_input": {"file_path": "/tmp/demo.py", "content": "# one\n# two\na = 1\n"},
        "tool_response": {"type": "update", "originalFile": "# one\na = 1\n", "structuredPatch": []}});
    assert_eq!(added(&payload), 1);
}

#[test]
fn a_new_file_counts_all_of_its_comments() {
    let payload = json!({"tool_name": "Write",
        "tool_input": {"file_path": "/tmp/demo.py", "content": "# one\n# two\na = 1\n"},
        "tool_response": {"type": "create", "originalFile": null, "structuredPatch": []}});
    assert_eq!(added(&payload), 2);
}

#[test]
fn a_patch_counts_only_its_added_lines() {
    let payload = json!({"tool_name": "Edit",
    "tool_input": {"file_path": "/tmp/demo.py", "old_string": "a = 1", "new_string": "# second\na = 1"},
    "tool_response": {"originalFile": "# first\na = 1\n", "structuredPatch": [
        {"oldStart": 1, "oldLines": 2, "newStart": 1, "newLines": 3,
         "lines": [" # first", "+# second", " a = 1"]}
    ]}});
    let report = only(&payload);
    assert_eq!(report.added, 1);
    assert_eq!(report.samples, vec!["# second".to_string()]);
}

fn patched(path: &str, original: &str, lines: &[&str]) -> Value {
    json!({"tool_name": "Edit",
    "tool_input": {"file_path": path, "old_string": "", "new_string": ""},
    "tool_response": {"originalFile": original, "structuredPatch": [
        {"oldStart": 1, "oldLines": original.lines().count(), "newStart": 1,
         "newLines": lines.iter().filter(|line| !line.starts_with('-')).count(), "lines": lines}
    ]}})
}

#[test]
fn resolving_a_conflict_keeps_a_comment_from_the_replaced_side() {
    let original = "type Mirror struct {\n<<<<<<< HEAD\n\tlocks   map[string]*sync.Mutex\n\tpins    map[string]map[string]int // repo -> sha -> reviews still reading it\n=======\n\tlocks   map[string]repoLock\n>>>>>>> e057788 (fix)\n}\n";
    let payload = patched(
        "/tmp/mirror.go",
        original,
        &[
            " type Mirror struct {",
            "-<<<<<<< HEAD",
            "-\tlocks   map[string]*sync.Mutex",
            "-\tpins    map[string]map[string]int // repo -> sha -> reviews still reading it",
            "-=======",
            " \tlocks   map[string]repoLock",
            "->>>>>>> e057788 (fix)",
            "+\tpins    map[string]map[string]int // repo -> sha -> reviews still reading it",
            " }",
        ],
    );
    assert_eq!(added(&payload), 0);
}

#[test]
fn rewording_an_existing_comment_counts_nothing() {
    let payload = patched(
        "/tmp/demo.py",
        "# old wording\na = 1\n",
        &["-# old wording", "+# new wording", " a = 1"],
    );
    assert_eq!(added(&payload), 0);
}

#[test]
fn editing_code_beside_a_trailing_comment_counts_nothing() {
    let payload = patched(
        "/tmp/demo.go",
        "x := 1 // why one\n",
        &["-x := 1 // why one", "+x := 2 // why one"],
    );
    assert_eq!(added(&payload), 0);
}

#[test]
fn reindenting_a_commented_block_in_a_patch_counts_nothing() {
    let payload = patched(
        "/tmp/demo.py",
        "# c\nif x:\n  y\n",
        &[
            "-# c",
            "-if x:",
            "-  y",
            "+    # c",
            "+    if x:",
            "+        y",
        ],
    );
    assert_eq!(added(&payload), 0);
}

#[test]
fn a_new_comment_beside_a_reworded_one_still_counts() {
    let payload = patched(
        "/tmp/demo.py",
        "# old wording\na = 1\n",
        &["-# old wording", "+# new wording", "+# brand new", " a = 1"],
    );
    assert_eq!(added(&payload), 1);
}

#[test]
fn a_kept_comment_is_not_quoted() {
    let payload = patched(
        "/tmp/demo.py",
        "a = 1  # kept\n",
        &["-a = 1  # kept", "+a = 2  # kept", "+# added"],
    );
    let report = only(&payload);
    assert_eq!(report.added, 1);
    assert_eq!(report.samples, vec!["# added".to_string()]);
}

#[test]
fn an_edit_without_a_patch_quotes_only_its_new_comments() {
    let report = only(&edit(
        "/tmp/x.py",
        "# kept\na = 1",
        "# kept\n# added\na = 2",
    ));
    assert_eq!(report.added, 1);
    assert_eq!(report.samples, vec!["# added".to_string()]);
}

#[test]
fn dockerfile_variants_are_covered() {
    assert_eq!(added(&write("/tmp/Dockerfile", "# base\nFROM x")), 1);
    assert_eq!(added(&write("/tmp/Dockerfile.proxy", "# base\nFROM x")), 1);
}

#[test]
fn extensionless_files_default_to_hash() {
    assert_eq!(added(&write("/tmp/nx-lock", "#!/bin/sh\n# why\ntrue")), 1);
    assert_eq!(added(&write("/tmp/CODEOWNERS", "# owners\n* @me")), 1);
}

#[test]
fn a_shebang_is_never_a_comment() {
    assert_eq!(added(&write("/tmp/run.sh", "#!/usr/bin/env bash\ntrue")), 0);
    assert_eq!(added(&write("/tmp/run", "#!/bin/sh\ntrue")), 0);
}

const INLINE_METADATA: &str = concat!(
    "#!/usr/bin/env -S uv run --script\n",
    "# /// script\n",
    "# requires-python = \">=3.14\"\n",
    "# dependencies = [\n",
    "#     \"duckdb\",\n",
    "# ]\n",
    "#\n",
    "# [tool.uv]\n",
    "# exclude-newer = \"2026-09-21T00:00:00Z\"\n",
    "#\n",
    "# [tool.uv.sources]\n",
    "# nx = { path = \"../tools/nx\", editable = true }\n",
    "# ///\n",
);

#[test]
fn inline_script_metadata_is_read_by_uv_not_by_people() {
    let body = format!("{INLINE_METADATA}x = 1\n");
    assert!(scan(&bash(&format!("cat > q.py <<'PY'\n{body}PY"))).is_empty());
    assert_eq!(added(&write("/tmp/q.py", &body)), 0);
}

#[test]
fn a_comment_after_the_metadata_block_still_counts() {
    let body = format!("{INLINE_METADATA}# why\nx = 1\n");
    assert_eq!(added(&write("/tmp/q.py", &body)), 1);
    assert_eq!(added(&bash(&format!("cat > q.py <<'PY'\n{body}PY"))), 1);
}

#[test]
fn a_script_that_only_touches_markdown_files_is_skipped() {
    let command = "uv run - <<'PYTHON'\nimport pathlib\np = pathlib.Path(\"docs/guide.md\"); s = p.read_text()\nnew = \"\"\"- intro\n\n## Companion Datadog Notebook\n\n### `app.yaml`\n\"\"\"\np.write_text(s + new)\nPYTHON";
    assert_eq!(added(&bash(command)), 0);
}

#[test]
fn a_script_that_also_touches_a_code_file_still_counts() {
    let command = "python3 - <<'PY'\nfrom pathlib import Path\nPath('README.md').write_text('# Title')\n# why\nPath('app.py').write_text('x = 1')\nPY";
    assert_eq!(added(&bash(command)), 1);
}

#[test]
fn a_markdown_path_passed_as_an_argument_marks_the_body_as_content() {
    assert_eq!(
        added(&bash("python3 - notes/plan.md <<'PY'\n# heading\nPY")),
        0
    );
}

#[test]
fn a_comment_ported_through_a_python_patch_string_still_counts() {
    let command = "python3 - <<'PY'\nfrom pathlib import Path\np = Path('app.py')\nnew = '''\n    # Regression: a gated publish raises nothing.\n    x = 1\n'''\np.write_text(p.read_text() + new)\nPY";
    assert_eq!(added(&bash(command)), 1);
}

#[test]
fn a_version_tag_after_a_full_sha_pin_is_machine_read() {
    let content = "steps:\n  - uses: actions/checkout@de0fac2e4500dabe0009e67214ff5f5447ce83dd # v6.0.2\n  - uses: astral-sh/setup-uv@ae62891fec2bb8e7d6c99fc78c9fec3a63790f8d # tag=v10.0.0\n";
    assert_eq!(added(&write("/tmp/ci.yml", content)), 0);
}

#[test]
fn a_prose_note_after_a_sha_pin_still_counts() {
    let content = "  - uses: actions/checkout@de0fac2e4500dabe0009e67214ff5f5447ce83dd # pinned until v7 ships\n";
    assert_eq!(added(&write("/tmp/ci.yml", content)), 1);
}

#[test]
fn a_version_tag_after_a_short_sha_still_counts() {
    assert_eq!(
        added(&write(
            "/tmp/ci.yml",
            "  - uses: actions/github-script@373c709 # v9.0.0\n"
        )),
        1
    );
}

#[test]
fn a_tag_after_an_image_digest_is_machine_read() {
    let digest = "a".repeat(64);
    let content = format!("image: ghcr.io/o/app@sha256:{digest} # 1.4.2\n");
    assert_eq!(added(&write("/tmp/values.yaml", &content)), 0);
    assert_eq!(
        added(&write(
            "/tmp/Dockerfile",
            &format!("FROM alpine@sha256:{digest} # 3.21\n")
        )),
        0
    );
}

#[test]
fn pem_armor_is_data() {
    let pem = concat!(
        "-----BEGIN PUBLIC ",
        "KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE\n-----END PUBLIC KEY-----\n"
    );
    assert_eq!(added(&write("/tmp/ca.pem", pem)), 0);
    assert_eq!(added(&write("/tmp/tls.crt", pem)), 0);
    assert_eq!(added(&write("/tmp/notes.zzz", pem)), 0);
}

#[test]
fn a_terraform_lock_file_is_generated() {
    let content = "# This file is maintained automatically by \"terraform init\".\n# Manual edits may be lost in future updates.\n";
    assert_eq!(added(&write("/tmp/root/.terraform.lock.hcl", content)), 0);
    assert_eq!(
        added(&bash(&format!(
            "cat > .terraform.lock.hcl <<'EOF'\n{content}EOF"
        ))),
        0
    );
}

#[test]
fn a_helm_render_source_marker_is_machine_read() {
    let content =
        "---\n# Source: descheduler/charts/descheduler/templates/configmap.yaml\napiVersion: v1\n";
    assert_eq!(added(&write("/tmp/render.yaml", content)), 0);
    assert_eq!(
        added(&write(
            "/tmp/a.yaml",
            "# Source: the upstream chart README\nx: 1\n"
        )),
        1
    );
}

#[test]
fn helm_docs_annotations_are_machine_read_in_values_files() {
    let content = "# -- (string) Global image registry.\n# @ignored\nglobal:\n  # @default -- the chart name\n  name: x\n";
    assert_eq!(added(&write("/tmp/chart/values.yaml", content)), 0);
    assert_eq!(added(&write("/tmp/chart/values-prod.yml", content)), 0);
    assert_eq!(
        added(&bash(&format!("cat > values.yaml <<'EOF'\n{content}EOF"))),
        0
    );
}

#[test]
fn helm_docs_markers_outside_values_files_still_count() {
    assert_eq!(
        added(&write("/tmp/a.py", "# -- why this constant\nx = 1\n")),
        1
    );
    assert_eq!(added(&write("/tmp/a.rs", "// -- note\nfn f() {}\n")), 1);
    assert_eq!(
        added(&write("/tmp/app.yaml", "# @ignored\n# -- why\nx: 1\n")),
        2
    );
}

#[test]
fn a_lean_command_is_not_a_comment() {
    assert_eq!(
        added(&write("/tmp/Proof.lean", "#print axioms main_theorem\n")),
        0
    );
    assert_eq!(
        added(&write(
            "/tmp/Proof.lean",
            "-- why\ntheorem t : True := trivial\n"
        )),
        1
    );
}

#[test]
fn a_non_emitter_redirect_writes_no_text() {
    assert_eq!(
        added(&bash(
            "mysql -N -e 'SELECT 1' --group-concat-max-len=10 > \"$TMPDIR/sum.sql\""
        )),
        0
    );
    assert_eq!(added(&bash("grep -n '# why' a.py > hits.py")), 0);
}

#[test]
fn an_echoed_comment_into_a_code_file_still_counts() {
    assert_eq!(added(&bash("echo '# why' > a.py")), 1);
    assert_eq!(added(&bash("printf '%s\\n' 'x = 1' '# why' >> a.py")), 1);
}

#[test]
fn a_printf_built_metadata_block_is_metadata() {
    let command = "printf '%s\\n' '# /// script' '# requires-python = \">=3.14\"' '# dependencies = [' '#     \"httpx>=0.27\",' '# ]' '# ///' > svver.py";
    assert_eq!(added(&bash(command)), 0);
}

#[test]
fn markdown_inside_a_python_heredoc_string_is_data() {
    let command = "uv run - <<'PYTHON'\nnew = \"\"\"- intro\n\n## Companion Datadog Notebook\n\n### `app.yaml`\n\"\"\"\nprint(new)\nPYTHON";
    assert_eq!(added(&bash(command)), 0);
}

#[test]
fn a_pr_body_patched_through_a_variable_path_is_data() {
    let command = "B=$TMPDIR/body.md; python3 - \"$B\" <<'PYTHON'\nimport pathlib, sys\np = pathlib.Path(sys.argv[1])\ns = p.read_text().replace('x', '''- uses the grant from #1494 PR\n''')\np.write_text(s)\nPYTHON";
    assert_eq!(added(&bash(command)), 0);
}

#[test]
fn a_metadata_entry_ported_through_a_patch_string_is_metadata() {
    let command = "python3 - <<'PY'\nfrom pathlib import Path\np = Path('gate.py')\ns = p.read_text().replace('''#     \"boto3>=1.40\",\n''', '''#     \"boto3>=1.40\",\n#     \"cryptography>=45\",\n''')\np.write_text(s)\nPY";
    assert_eq!(added(&bash(command)), 0);
}

#[test]
fn a_comment_after_a_python_heredoc_string_still_counts() {
    let command = "python3 - <<'PY'\ns = '''\n# heading\n'''\n# why\nprint(s)\nPY";
    let report = only(&bash(command));
    assert_eq!(report.added, 1);
    assert_eq!(report.samples, vec!["# why".to_string()]);
}

#[test]
fn an_escaped_quote_does_not_close_a_python_string() {
    let command = "python3 - <<'PY'\ns = \"\"\"a \\\"\"\" b\n# heading\n\"\"\"\nPY";
    assert_eq!(added(&bash(command)), 0);
}

#[test]
fn a_hash_inside_a_one_line_python_string_opens_nothing() {
    let command = "python3 - <<'PY'\nx = \"#\"\n# why\ny = 1\nPY";
    assert_eq!(added(&bash(command)), 1);
}

#[test]
fn a_bash_heredoc_body_keeps_its_hash_comments() {
    assert_eq!(added(&bash("bash <<'SH'\nx='''\n# why\nSH")), 1);
}

#[test]
fn a_python_docstring_written_to_a_file_is_data() {
    let body = "def f():\n    \"\"\"Summary.\n\n    # Example heading\n    \"\"\"\n";
    assert_eq!(added(&write("/tmp/doc.py", body)), 0);
    assert_eq!(added(&bash(&format!("cat > doc.py <<'PY'\n{body}PY"))), 0);
}

#[test]
fn an_edit_inside_a_python_string_is_not_a_comment() {
    let original = "TEMPLATE = \"\"\"\n# Title\n\"\"\"\nx = 1\n";
    let payload = json!({"tool_name": "Edit",
    "tool_input": {"file_path": "/tmp/t.py", "old_string": "# Title\n", "new_string": "# Title\n\n## Usage\n"},
    "tool_response": {"originalFile": original, "structuredPatch": [
        {"oldStart": 1, "oldLines": 3, "newStart": 1, "newLines": 5,
         "lines": [" TEMPLATE = \"\"\"", " # Title", "+", "+## Usage", " \"\"\""]}
    ]}});
    assert_eq!(added(&payload), 0);
}

#[test]
fn metadata_keywords_in_an_ordinary_comment_still_count() {
    let body = "# dependencies are resolved lazily\n# [see docs]\n# \"quoted\"\nx = 1\n";
    assert_eq!(added(&write("/tmp/q.py", body)), 3);
}

#[test]
fn an_edit_inside_a_metadata_block_is_not_a_comment() {
    let original = "# /// script\n# dependencies = [\n#     \"duckdb\",\n# ]\n# ///\nx = 1\n";
    let payload = json!({"tool_name": "Edit",
    "tool_input": {"file_path": "/tmp/q.py", "old_string": "# ]\n", "new_string": "# ]\n# [tool.uv]\n# exclude-newer = \"2026-09-21\"\n"},
    "tool_response": {"originalFile": original, "structuredPatch": [
        {"oldStart": 2, "oldLines": 4, "newStart": 2, "newLines": 6,
         "lines": [" # dependencies = [", " #     \"duckdb\",", " # ]", "+# [tool.uv]", "+# exclude-newer = \"2026-09-21\"", " # ///"]}
    ]}});
    assert_eq!(added(&payload), 0);
}

#[test]
fn preprocessor_directives_are_never_comments() {
    let body = "#include <stdio.h>\n#define X 1\n#pragma once\nint x;";
    assert_eq!(added(&write("/tmp/a.c", body)), 0);
    assert_eq!(added(&write("/tmp/a.unknownext", body)), 0);
}

#[test]
fn an_unknown_extension_matches_any_comment_syntax() {
    assert_eq!(added(&write("/tmp/a.weird", "# hash\nx")), 1);
    assert_eq!(added(&write("/tmp/a.weird", "// slash\nx")), 1);
    assert_eq!(added(&write("/tmp/a.weird", "-- dash\nx")), 1);
    assert_eq!(added(&write("/tmp/a.weird", "<!-- markup -->\nx")), 1);
    assert_eq!(added(&write("/tmp/a.weird", "% percent\nx")), 1);
}

#[test]
fn prose_and_data_stay_out_even_when_unknown_matching_is_on() {
    for name in [
        "a.md",
        "a.markdown",
        "a.mdx",
        "a.json",
        "a.txt",
        "a.csv",
        "a.lock",
        "a.diff",
    ] {
        assert_eq!(
            added(&write(&format!("/tmp/{name}"), "# h\n-- x\n// y")),
            0,
            "{name}"
        );
    }
}

#[test]
fn env_variants_are_covered() {
    assert_eq!(added(&write("/tmp/.env.local", "# key\nA=1")), 1);
    assert_eq!(added(&write("/tmp/app.env", "# key\nA=1")), 1);
}

#[test]
fn sibling_families_are_covered() {
    assert_eq!(added(&write("/tmp/a.pyx", "# cython\nx = 1")), 1);
    assert_eq!(added(&write("/tmp/a.mts", "// esm\nexport {}")), 1);
    assert_eq!(added(&write("/tmp/a.hujson", "// acl\n{}")), 1);
    assert_eq!(added(&write("/tmp/a.tex", "% latex\n\\x")), 1);
    assert_eq!(added(&write("/tmp/a.ml", "(* ocaml *)\nlet x = 1")), 1);
    assert_eq!(added(&write("/tmp/a.bat", "REM batch\necho x")), 1);
    assert_eq!(added(&write("/tmp/a.j2", "{# jinja #}\nx")), 1);
    assert_eq!(added(&write("/tmp/a.hbs", "{{! mustache }}\nx")), 1);
    assert_eq!(added(&write("/tmp/a.rkt", "; racket\n(x)")), 1);
    assert_eq!(
        added(&write("/tmp/p.sentinel", "# one\n// two\nmain = rule {}")),
        2
    );
}

#[test]
fn a_named_file_picks_its_own_family() {
    assert_eq!(added(&write("/tmp/Jenkinsfile", "// stage\nnode {}")), 1);
    assert_eq!(
        added(&write("/tmp/Jenkinsfile", "# not groovy\nnode {}")),
        0
    );
}

#[test]
fn templates_and_policies_are_covered() {
    assert_eq!(added(&write("/tmp/a.tpl", "{{/* helm */}}\nkey: 1")), 1);
    assert_eq!(added(&write("/tmp/a.tftpl", "# rendered\nkey = 1")), 1);
    assert_eq!(added(&write("/tmp/a.cedar", "// policy\npermit();")), 1);
    assert_eq!(
        added(&write("/tmp/tinyproxy.filter", "# hosts\n^x\\.dev$")),
        1
    );
}

#[test]
fn every_broken_payload_is_silent() {
    assert_silent("", "empty stdin");
    assert_silent("not json", "malformed json");
    assert_silent("{}", "empty object");
    assert_silent(&json!({"tool_name": "Edit"}).to_string(), "no tool_input");
    assert_silent(
        &json!({"tool_input": {"new_string": "# c"}}).to_string(),
        "no file_path",
    );
    assert_silent(&write("/tmp/a.md", "# heading\n").to_string(), "prose file");
    assert_silent(&edit("/tmp/x.py", "# c\na", "a").to_string(), "removal");
}

#[test]
fn a_heredoc_body_is_counted_against_its_redirect_target() {
    let report = only(&bash("cat > src/a.py <<'PY'\n# one\n# two\na = 1\nPY"));
    assert_eq!(report.added, 2);
    assert_eq!(report.path.as_deref(), Some("src/a.py"));
    assert!(report.kind == Kind::ShellFile);
}

#[test]
fn a_sed_inplace_edit_names_the_file_it_rewrites() {
    let report = only(&bash(
        "sed -i '2i\\ # Rectangle area: width times height.' shapes.py",
    ));
    assert_eq!(report.added, 1);
    assert_eq!(report.path.as_deref(), Some("shapes.py"));
    assert_eq!(
        report.samples,
        vec!["# Rectangle area: width times height.".to_string()]
    );
}

#[test]
fn an_inline_script_never_claims_a_file() {
    let report = only(&bash(
        "uv run python - <<'PY'\n# scratch\nprint(Path('a.py'))\nPY",
    ));
    assert_eq!(report.added, 1);
    assert_eq!(report.path, None);
    assert!(report.kind == Kind::ShellCommand);
}

#[test]
fn a_pipeline_hanging_off_a_heredoc_is_still_walked() {
    let report = only(&bash("cat <<'PY' | uv run python -\n# piped\nprint(1)\nPY"));
    assert_eq!(report.added, 1);
    assert_eq!(report.path, None);
}

#[test]
fn two_targets_in_one_command_are_reported_apart() {
    let reports = scan(&bash(
        "cat > a.py <<'A'\n# in a\nA\ncat > b.py <<'B'\n# in b\n# more b\nB",
    ));
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].path.as_deref(), Some("a.py"));
    assert_eq!(reports[0].added, 1);
    assert_eq!(reports[1].path.as_deref(), Some("b.py"));
    assert_eq!(reports[1].added, 2);
}

#[test]
fn a_quoted_command_string_writes_nothing() {
    let payload = bash("for c in \"cat > x.py <<'PY'\n# one\nx = 1\nPY\"; do echo \"$c\"; done");
    assert_eq!(added(&payload), 0);
}

#[test]
fn a_tee_target_is_a_write() {
    let report = only(&bash("cat <<'EOF' | tee conf.py\n# teed\nEOF"));
    assert_eq!(report.path.as_deref(), Some("conf.py"));
    assert_eq!(report.added, 1);
}

#[test]
fn a_dev_null_redirect_is_not_a_write() {
    assert_eq!(added(&bash("echo '# x' > /dev/null")), 0);
    assert_eq!(added(&bash("grep '# x' a.py 2>&1")), 0);
}

#[test]
fn a_shell_edit_without_a_comment_is_silent() {
    assert_eq!(added(&bash("sed -i 's/a/b/' shapes.py")), 0);
    assert_eq!(added(&bash("echo 'x = 1' >> shapes.py")), 0);
}

#[test]
fn a_sed_substitution_delimited_by_hash_adds_no_comment() {
    assert_eq!(
        added(&bash(
            "sed -i 's#\"../../clusters/%s.yaml\"#\"../../clusters/%s/cluster.yaml\"#' eks/clusters/applicationset.yaml"
        )),
        0
    );
}

#[test]
fn a_sed_replacement_split_by_newline_escapes_is_read_line_by_line() {
    let command = r#"sed -i "s#      - 'eks/charts/\*\*'#      - 'charts/app/**'\n      - 'charts/cluster/**'#; s#\^(eks/charts/|clusters/|#^(charts/(app|cluster)/|clusters/|#" .github/workflows/helm-render-validate.yaml"#;
    assert_eq!(added(&bash(command)), 0);
}

#[test]
fn a_sed_replacement_that_comments_out_a_line_counts() {
    let report = only(&bash("sed -i 's/^x = 1/# x = 1/' a.py"));
    assert_eq!(report.added, 1);
    assert_eq!(report.samples, vec!["# x = 1".to_string()]);
}

#[test]
fn a_sed_replacement_that_appends_a_trailing_comment_counts() {
    assert_eq!(added(&bash("sed -i 's/x = 1/x = 1  # why/' a.py")), 1);
}

#[test]
fn a_sed_append_after_an_expression_flag_counts() {
    assert_eq!(added(&bash("sed -i -e '/^import/a # why' a.py")), 1);
}

#[test]
fn a_classic_sed_insert_counts_every_continued_line() {
    assert_eq!(added(&bash("sed -i '3a\\\n# one\\\n# two' a.py")), 2);
}

#[test]
fn a_sed_dependency_added_to_inline_metadata_is_not_a_comment() {
    let command = r#"sed -i 's|^#     "pyyaml>=6",$|#     "pydantic>=2.11",\n#     "pyyaml>=6",|' collect.py"#;
    assert_eq!(added(&bash(command)), 0);
}

#[test]
fn a_sed_substitution_that_comments_out_code_counts() {
    assert_eq!(added(&bash("sed -i 's/^print(\"debug/#&/' probe.py")), 1);
}

#[test]
fn a_sed_script_comment_is_not_inserted_text() {
    assert_eq!(added(&bash("sed -i -e '# tidy' -e 's/a/b/' a.py")), 0);
}

#[test]
fn the_sed_in_place_flag_may_share_a_cluster_with_other_flags() {
    assert_eq!(added(&bash("sed -Ei 's/^/# /' a.py")), 1);
    assert_eq!(added(&bash("sed --in-place 's/^/# /' a.py")), 1);
}

#[test]
fn a_sed_script_built_by_concatenation_falls_back_to_the_fuzzy_scan() {
    assert_eq!(added(&bash("sed -i 's/x/'\"$v\"'/; 1i\\ # why' a.py")), 1);
}

#[test]
fn a_shell_command_that_writes_nothing_is_silent() {
    assert_eq!(added(&bash("rg '# TODO' src/")), 0);
    assert_eq!(added(&bash("cat shapes.py")), 0);
    assert_eq!(added(&bash("git commit -m '#31442 fix'")), 0);
}

#[test]
fn a_prose_target_stays_out_of_scope() {
    assert_eq!(added(&bash("cat > notes.md <<'EOF'\n# heading\nEOF")), 0);
    assert_eq!(added(&bash("cat > out.txt <<'EOF'\n# heading\nEOF")), 0);
}

#[test]
fn a_lowercase_bare_word_is_not_a_shell_target() {
    assert_eq!(added(&bash("git config --get x > '# not a comment'")), 0);
    assert_eq!(added(&bash("sed -i '1i\\ # owners' CODEOWNERS")), 1);
}

#[test]
fn a_targeted_node_heredoc_takes_its_family_from_the_file() {
    assert_eq!(
        added(&bash("cat > a.js <<'JS'\n// note\nconst x = 1;\nJS")),
        1
    );
}

#[test]
fn an_inline_node_script_is_missed_because_tier_two_assumes_hash() {
    assert_eq!(
        added(&bash("node - <<'JS'\n// note\nconsole.log(1)\nJS")),
        0
    );
}

#[test]
fn a_command_with_no_comment_marker_skips_the_parse() {
    assert!(scan(&bash("git status && cargo build")).is_empty());
}

#[test]
fn an_unparsable_command_is_silent() {
    assert_eq!(added(&bash("cat > x.py <<'PY'\n# one")), 0);
    assert_eq!(added(&bash("if then fi else")), 0);
}

#[test]
fn a_shell_report_names_the_file_it_scanned() {
    let out = run(&bash("sed -i '2i\\ # why' shapes.py").to_string());
    let printed: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(
        printed["systemMessage"],
        json!("edit-scan: ~1 comment line(s) in shapes.py")
    );
    let context = printed["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("context");
    assert!(
        context.starts_with("A shell edit to shapes.py looks like it adds"),
        "{context}"
    );
    assert!(
        context.contains("Delete every comment line these edits added"),
        "{context}"
    );
}

#[test]
fn every_report_orders_the_deletion_and_spares_tool_directives() {
    let tool = json!({"tool_name": "Write",
        "tool_input": {"file_path": "/tmp/x.py", "content": "# set a\na = 1\n"},
        "tool_response": {"type": "create"}});
    let shell = bash("sed -i '2i\\ # why' shapes.py");
    for payload in [tool, shell] {
        let out = run(&payload.to_string());
        let printed: Value = serde_json::from_slice(&out.stdout).expect("json");
        let context = printed["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .expect("context");
        assert!(context.contains("Delete every comment line"), "{context}");
        assert!(
            context.contains("including any the report did not quote"),
            "{context}"
        );
        assert!(
            context.contains("Do that as your next action, before anything else."),
            "{context}"
        );
        assert!(
            context.contains("port the code, not the comments"),
            "{context}"
        );
        assert!(
            context.contains("Keep only machine-read directives"),
            "{context}"
        );
    }
}

#[test]
fn a_noqa_directive_is_read_by_ruff_not_by_people() {
    assert_eq!(added(&write("/tmp/a.py", "import x  # noqa: E402\n")), 0);
}

#[test]
fn every_well_known_directive_is_spared() {
    for (path, line) in [
        ("/tmp/a.py", "x = f()  # type: ignore[attr-defined]"),
        ("/tmp/a.py", "# pragma: no cover"),
        ("/tmp/a.py", "# fmt: off"),
        ("/tmp/a.ts", "// eslint-disable-next-line no-console"),
        ("/tmp/a.ts", "/* eslint-disable */"),
        ("/tmp/a.ts", "// @ts-expect-error"),
        ("/tmp/a.ts", "/// <reference types=\"node\" />"),
        ("/tmp/a.go", "//go:build linux"),
        ("/tmp/a.go", "x := f() // nolint"),
        ("/tmp/a.sh", "# shellcheck disable=SC2086"),
        ("/tmp/a.html", "<!-- prettier-ignore -->"),
        ("/tmp/Dockerfile", "# syntax=docker/dockerfile:1"),
    ] {
        assert_eq!(added(&write(path, line)), 0, "{line}");
    }
}

#[test]
fn a_directive_with_a_reason_is_still_a_directive() {
    assert_eq!(
        added(&write(
            "/tmp/a.py",
            "except Exception:  # noqa: BLE001 - keep going\n"
        )),
        0
    );
    assert_eq!(
        added(&write(
            "/tmp/a.ts",
            "// biome-ignore lint/style: generated\n"
        )),
        0
    );
}

#[test]
fn a_directive_word_inside_prose_still_counts() {
    assert_eq!(added(&write("/tmp/a.py", "# we need noqa here\n")), 1);
    assert_eq!(added(&write("/tmp/a.py", "x = 1  # TODO noqa\n")), 1);
}

#[test]
fn a_rust_attribute_in_a_python_string_is_not_a_comment() {
    let command =
        "python3 <<'EOF'\nsrc = \"\"\"fn a() {}\"\"\", \"\"\"    #[test]\n#[derive(Debug)]\nEOF";
    assert_eq!(added(&bash(command)), 0);
}

#[test]
fn a_rust_deref_is_not_a_block_comment_continuation() {
    assert_eq!(added(&write("/tmp/a.rs", "*held = conn.ok();\n")), 0);
    assert_eq!(added(&write("/tmp/a.rs", "/* a\n * b\n *\n */\n")), 4);
}

#[test]
fn a_heredoc_to_a_prose_file_after_an_interpreter_is_silent() {
    assert_eq!(
        added(&bash(
            "python3 -m json.tool X.json && cat >> unit.md <<'EOF'\n## Readings\n## Findings\nEOF"
        )),
        0
    );
    assert_eq!(
        added(&bash(
            "a || python3 x.py && cat > notes.md <<'EOF'\n# heading\nEOF"
        )),
        0
    );
}

#[test]
fn a_heredoc_to_a_prose_file_piped_after_an_interpreter_is_silent() {
    assert_eq!(
        added(&bash("python3 x.py | tee a.md <<'EOF'\n# heading\nEOF")),
        0
    );
}

#[test]
fn a_heredoc_to_a_code_file_after_an_interpreter_counts_against_the_file() {
    let report = only(&bash("python3 x.py && cat >> notes.py <<'EOF'\n# c\nEOF"));
    assert_eq!(report.added, 1);
    assert_eq!(report.path.as_deref(), Some("notes.py"));
}

#[test]
fn an_interpreter_reading_a_heredoc_with_a_data_redirect_still_counts() {
    let report = only(&bash("python3 - <<'EOF' > out.json\n# c\nprint(1)\nEOF"));
    assert_eq!(report.added, 1);
    assert!(report.kind == Kind::ShellCommand);
}

#[test]
fn a_bash_heredoc_still_counts() {
    assert_eq!(added(&bash("bash <<'EOF'\n# c\necho hi\nEOF")), 1);
}

#[test]
fn an_interpreter_reading_a_heredoc_at_the_end_of_a_chain_still_counts() {
    assert_eq!(
        added(&bash("cat a.md && python3 - <<'EOF'\n# c\nprint(1)\nEOF")),
        1
    );
    assert_eq!(added(&bash("echo hi | bash <<'EOF'\n# c\nEOF")), 1);
}

#[test]
fn the_command_prints_exactly_the_line_respond_returns() {
    let patched = json!({"tool_name": "Edit",
    "tool_input": {"file_path": "/tmp/app.py", "old_string": "b = 2", "new_string": "# why\nb = 2"},
    "tool_response": {"originalFile": "a = 1\nb = 2\n", "structuredPatch": [
        {"oldStart": 2, "oldLines": 1, "newStart": 2, "newLines": 2,
         "lines": ["+# why", " b = 2"]},
    ]}});
    let padded = format!("  {}\n\n", edit("/tmp/x.py", "a = 1", "# set a\na = 1"));
    let inputs = [
        edit("/tmp/x.py", "a = 1", "# set a\na = 1").to_string(),
        edit("/tmp/x.rs", "let a = 1;", "let a = 1;\nlet b = 2;").to_string(),
        write("/tmp/y.ts", "// header\nconst a = 1\n/* block */\n").to_string(),
        write("/tmp/notes.md", "# heading\n").to_string(),
        patched.to_string(),
        bash("cat > src/a.py <<'PY'\n# one\n# two\na = 1\nPY").to_string(),
        bash("cat > a.py <<'A'\n# one\nA\ncat > b.sh <<'B'\n# two\nB").to_string(),
        bash("sed -i '2i\\ # why' shapes.py").to_string(),
        bash("python3 - <<'EOF' > out.json\n# c\nprint(1)\nEOF").to_string(),
        bash("cat > \u{BA54}\u{BAA8}.sh <<'EOF'\n# \u{D55C}\u{AE00} \u{C8FC}\u{C11D}\necho \u{AC12}\u{3000}\u{FF5C} \u{00E9}\nEOF").to_string(),
        bash("git status && rg -n foo src | head -20").to_string(),
        bash("cat > x.py <<'PY'\n# one").to_string(),
        padded,
        "{}".to_string(),
        "not json".to_string(),
        String::new(),
    ];
    for stdin in &inputs {
        let out = run(stdin);
        assert_eq!(out.status.code(), Some(0), "{stdin}: exit code");
        assert_eq!(out.stdout, printed_by(respond(stdin)), "{stdin}: stdout");
    }
}

#[test]
fn a_hunk_start_past_four_gigabytes_is_out_of_range_on_every_pointer_width() {
    let payload = json!({"tool_name": "Edit",
    "tool_input": {"file_path": "/tmp/tool.py", "old_string": "c", "new_string": "c\n# why"},
    "tool_response": {"originalFile": "a\nb\nc\n", "structuredPatch": [
        {"oldStart": 8_589_934_592_u64, "oldLines": 0, "newStart": 1, "newLines": 1,
         "lines": ["+# /// script"]},
        {"oldStart": 3, "oldLines": 0, "newStart": 5, "newLines": 1,
         "lines": ["+# why"]},
    ]}});
    assert_eq!(added(&payload), 0);
    assert_silent(&payload.to_string(), "a hunk start past the address space");
}

fn edited(original: &str, old: &str, new: &str) -> Value {
    json!({"tool_name": "Edit",
    "tool_input": {"file_path": "/tmp/a.md", "old_string": old, "new_string": new},
    "tool_response": {"originalFile": original}})
}

fn unterminated_by(payload: &Value) -> Option<String> {
    printed_like_the_library(payload);
    unterminated(payload)
}

fn message(payload: &Value) -> Value {
    let out = run(&payload.to_string());
    let printed: Value = serde_json::from_slice(&out.stdout).expect("json");
    printed["systemMessage"].clone()
}

#[test]
fn a_write_without_a_final_newline_is_reported() {
    assert_eq!(
        unterminated_by(&write("/tmp/a.md", "text")),
        Some("/tmp/a.md".to_string())
    );
    assert_eq!(
        message(&write("/tmp/a.md", "text")),
        json!("edit-scan: no final newline in a.md")
    );
}

#[test]
fn a_write_with_a_final_newline_is_silent() {
    assert_eq!(unterminated_by(&write("/tmp/a.md", "text\n")), None);
    assert_silent(
        &write("/tmp/a.md", "text\n").to_string(),
        "terminated write",
    );
}

#[test]
fn an_empty_write_is_silent() {
    assert_silent(&write("/tmp/a.md", "").to_string(), "empty write");
}

#[test]
fn a_write_over_an_unterminated_file_is_still_reported() {
    let payload = json!({"tool_name": "Write",
    "tool_input": {"file_path": "/tmp/a.md", "content": "new"},
    "tool_response": {"originalFile": "old"}});
    assert_eq!(unterminated_by(&payload), Some("/tmp/a.md".to_string()));
}

#[test]
fn an_edit_that_strips_the_final_newline_is_reported() {
    assert_eq!(
        unterminated_by(&edited("a\nb\n", "b\n", "b")),
        Some("/tmp/a.md".to_string())
    );
}

#[test]
fn an_edit_that_keeps_the_final_newline_is_silent() {
    assert_silent(&edited("a\nb\n", "a", "A").to_string(), "kept newline");
}

#[test]
fn an_edit_away_from_the_end_of_an_unterminated_file_is_silent() {
    assert_silent(&edited("a\nb", "a", "A").to_string(), "inherited");
}

#[test]
fn an_edit_whose_old_string_is_missing_is_silent() {
    assert_silent(&edited("a\n", "z", "y").to_string(), "missing old_string");
    assert_silent(&edit("/tmp/a.md", "b\n", "b").to_string(), "no original");
}

#[test]
fn an_edit_that_creates_a_file_is_checked() {
    assert_eq!(
        unterminated_by(&edited("", "", "x")),
        Some("/tmp/a.md".to_string())
    );
    assert_eq!(unterminated_by(&edited("", "", "x\n")), None);
}

#[test]
fn multiedit_edits_apply_in_order() {
    let payload = json!({"tool_name": "MultiEdit",
    "tool_input": {"file_path": "/tmp/a.md", "edits": [
        {"old_string": "a\n", "new_string": "b\n"},
        {"old_string": "b\n", "new_string": "c"},
    ]},
    "tool_response": {"originalFile": "a\n"}});
    assert_eq!(unterminated_by(&payload), Some("/tmp/a.md".to_string()));
}

#[test]
fn replace_all_reaches_the_last_line() {
    let mut payload = edited("x\nx\n", "x\n", "x");
    assert_eq!(unterminated_by(&payload), None);
    payload["tool_input"]["replace_all"] = json!(true);
    assert_eq!(unterminated_by(&payload), Some("/tmp/a.md".to_string()));
}

#[test]
fn a_comment_and_a_missing_newline_share_one_message() {
    let payload = write("/tmp/a.py", "# why\na = 1");
    assert_eq!(
        message(&payload),
        json!("edit-scan: +1 comment line(s) in a.py, no final newline in a.py")
    );
    let out = run(&payload.to_string());
    let printed: Value = serde_json::from_slice(&out.stdout).expect("json");
    let context = printed["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("context");
    assert!(context.contains("# why"), "{context}");
    assert!(
        context.contains("\\ No newline at end of file"),
        "{context}"
    );
    assert!(
        context.ends_with("Add the final newline as your next action."),
        "{context}"
    );
}
