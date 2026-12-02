mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde_json::{json, Value};
use support::{run_hook, Run, TempDir};

use ecc_hook::common::js::Json;
use ecc_hook::hooks::session_activity_tracker::{
    build_activity_row, extract_file_events, extract_file_paths, summarize_output,
};
use ecc_hook::Env;

const SYNC: &str = "post:dispatcher:sync";
const ONLY_TRACKER: &str = "post:ecc-metrics-bridge,post:ecc-context-monitor";

fn obj(value: &Value) -> Json {
    Json::parse(&value.to_string()).unwrap()
}

fn value(json: &Json) -> Value {
    serde_json::from_str(&json.stringify()).unwrap()
}

fn env_of(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn summary(output: Value) -> String {
    summarize_output(Some(&obj(&output)))
}

struct Sandbox {
    root: TempDir,
}

impl Sandbox {
    fn new() -> Sandbox {
        let root = TempDir::new("activity");
        for dir in ["work", "home", "tmp"] {
            fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        Sandbox { root }
    }

    fn work(&self) -> PathBuf {
        self.root.path().join("work")
    }

    fn run_in(&self, cwd: &Path, raw: &str, extra: &[(&str, &str)]) -> Run {
        let data = self.root.path().join("data").display().to_string();
        let tmp = self.root.path().join("tmp").display().to_string();
        let mut env = vec![
            ("ECC_AGENT_DATA_HOME", data.as_str()),
            ("TMPDIR", tmp.as_str()),
            ("ECC_DISABLED_HOOKS", ONLY_TRACKER),
            ("CLAUDE_HOOK_EVENT_NAME", "PostToolUse"),
        ];
        env.extend_from_slice(extra);
        run_hook(
            SYNC,
            raw.as_bytes(),
            cwd,
            &self.root.path().join("home"),
            &env,
        )
    }

    fn run(&self, payload: Value, extra: &[(&str, &str)]) -> Run {
        self.run_in(&self.work(), &payload.to_string(), extra)
    }

    fn metrics_file(&self) -> PathBuf {
        self.root.path().join("data/metrics/tool-usage.jsonl")
    }

    fn rows(&self) -> Vec<Value> {
        fs::read_to_string(self.metrics_file())
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn only_row(&self) -> Value {
        let rows = self.rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        rows.into_iter().next().unwrap()
    }

    fn repo(&self, file: &str, content: &str) -> PathBuf {
        let repo = self.root.path().join("repo");
        fs::create_dir_all(repo.join("src")).unwrap();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("HOME", self.root.path().join("home"))
                .output()
                .unwrap();
            assert!(status.status.success(), "git {args:?}: {status:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "ecc@example.com"]);
        git(&["config", "user.name", "ECC Tests"]);
        git(&["config", "commit.gpgsign", "false"]);
        fs::write(repo.join(file), content).unwrap();
        git(&["add", file]);
        git(&["commit", "-q", "-m", "init"]);
        repo
    }
}

#[test]
fn write_creates_metrics_row_with_file_paths() {
    //! A Write creates a tool-usage row with session, params, paths and a create event.
    let sandbox = Sandbox::new();
    let out = sandbox.run(
        json!({
            "tool_name": "Write",
            "tool_input": { "file_path": "src/app.rs" },
            "tool_output": { "output": "wrote src/app.rs" }
        }),
        &[("ECC_SESSION_ID", "ecc-session-1234")],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    let row = sandbox.only_row();
    assert_eq!(row["session_id"], "ecc-session-1234");
    assert_eq!(row["tool_name"], "Write");
    assert_eq!(row["input_params_json"], "{\"file_path\":\"src/app.rs\"}");
    assert_eq!(row["file_paths"], json!(["src/app.rs"]));
    assert_eq!(
        row["file_events"],
        json!([{ "path": "src/app.rs", "action": "create" }])
    );
    assert!(row["id"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(row["timestamp"].as_str().is_some_and(|s| !s.is_empty()));
}

#[test]
fn move_records_source_and_destination() {
    //! A Move records both source and destination as move events.
    let sandbox = Sandbox::new();
    sandbox.run(
        json!({
            "tool_name": "Move",
            "tool_input": { "source_path": "src/old.rs", "destination_path": "src/new.rs" },
            "tool_output": { "output": "moved file" }
        }),
        &[("ECC_SESSION_ID", "ecc-session-5678")],
    );
    let row = sandbox.only_row();
    assert_eq!(row["file_paths"], json!(["src/old.rs", "src/new.rs"]));
    assert_eq!(
        row["file_events"],
        json!([
            { "path": "src/old.rs", "action": "move" },
            { "path": "src/new.rs", "action": "move" }
        ])
    );
}

#[test]
fn edit_records_replacement_previews() {
    //! Edit and MultiEdit record diff and patch previews per file.
    let sandbox = Sandbox::new();
    sandbox.run(
        json!({
            "tool_name": "Edit",
            "tool_input": {
                "file_path": "src/config.ts",
                "old_string": "API_URL=http://localhost:3000",
                "new_string": "API_URL=https://api.example.com"
            },
            "tool_output": { "output": "updated config" }
        }),
        &[("ECC_SESSION_ID", "ecc-session-edit")],
    );
    sandbox.run(
        json!({
            "tool_name": "MultiEdit",
            "tool_input": { "edits": [
                { "file_path": "src/a.ts", "old_string": "const a = 1;", "new_string": "const a = 2;" },
                { "file_path": "src/b.ts", "old_string": "old name", "new_string": "new name" }
            ] },
            "tool_output": { "output": "updated two files" }
        }),
        &[("ECC_SESSION_ID", "ecc-session-multiedit")],
    );
    let rows = sandbox.rows();
    assert_eq!(
        rows[0]["file_events"],
        json!([{
            "path": "src/config.ts",
            "action": "modify",
            "diff_preview": "API_URL=http://localhost:3000 -> API_URL=https://api.example.com",
            "patch_preview": "@@\n- API_URL=http://localhost:3000\n+ API_URL=https://api.example.com"
        }])
    );
    assert_eq!(rows[1]["file_paths"], json!(["src/a.ts", "src/b.ts"]));
    assert_eq!(
        rows[1]["file_events"],
        json!([
            {
                "path": "src/a.ts",
                "action": "modify",
                "diff_preview": "const a = 1; -> const a = 2;",
                "patch_preview": "@@\n- const a = 1;\n+ const a = 2;"
            },
            {
                "path": "src/b.ts",
                "action": "modify",
                "diff_preview": "old name -> new name",
                "patch_preview": "@@\n- old name\n+ new name"
            }
        ])
    );
}

#[test]
fn tracked_write_becomes_modify_from_git_diff() {
    //! A Write to a tracked file is reclassified as modify with the git diff, also from a nested cwd.
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("src/app.ts", "const count = 1;\n");
    fs::write(repo.join("src/app.ts"), "const count = 2;\n").unwrap();
    let nested = repo.join("subdir");
    fs::create_dir_all(&nested).unwrap();
    let payload = json!({
        "tool_name": "Write",
        "tool_input": { "file_path": "src/app.ts", "content": "const count = 2;\n" },
        "tool_output": { "output": "updated src/app.ts" }
    })
    .to_string();
    for cwd in [&repo, &nested] {
        let out = sandbox.run_in(
            cwd,
            &payload,
            &[("ECC_SESSION_ID", "ecc-session-write-modify")],
        );
        assert_eq!(out.status, 0, "{}", out.stderr);
    }
    let expected = json!([{
        "path": "src/app.ts",
        "action": "modify",
        "diff_preview": "const count = 1; -> const count = 2;",
        "patch_preview": "@@ -1 +1 @@\n-const count = 1;\n+const count = 2;"
    }]);
    let rows = sandbox.rows();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row["file_events"], expected);
    }
}

#[test]
fn tracked_delete_uses_git_diff() {
    //! A Delete of a tracked file records the removed lines from git diff.
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("src/obsolete.ts", "export const obsolete = true;\n");
    fs::remove_file(repo.join("src/obsolete.ts")).unwrap();
    let payload = json!({
        "tool_name": "Delete",
        "tool_input": { "file_path": "src/obsolete.ts" },
        "tool_output": { "output": "deleted src/obsolete.ts" }
    })
    .to_string();
    sandbox.run_in(&repo, &payload, &[("ECC_SESSION_ID", "ecc-session-delete")]);
    assert_eq!(
        sandbox.only_row()["file_events"],
        json!([{
            "path": "src/obsolete.ts",
            "action": "delete",
            "diff_preview": "export const obsolete = true; ->",
            "patch_preview": "@@ -1 +0,0 @@\n-export const obsolete = true;"
        }])
    );
}

#[test]
fn ecc_session_wins_over_claude_session_and_bash_is_redacted() {
    //! ECC_SESSION_ID beats CLAUDE_SESSION_ID and Bash summaries and params are redacted.
    let sandbox = Sandbox::new();
    sandbox.run(
        json!({
            "tool_name": "Bash",
            "tool_input": { "command": "curl --token abc123 -H \"Authorization: Bearer topsecret\" https://example.com" },
            "tool_output": { "output": "done" }
        }),
        &[("ECC_SESSION_ID", "ecc-session-1"), ("CLAUDE_SESSION_ID", "claude-session-2")],
    );
    let row = sandbox.only_row();
    assert_eq!(row["session_id"], "ecc-session-1");
    for field in ["input_summary", "input_params_json"] {
        let text = row[field].as_str().unwrap();
        assert!(text.contains("<REDACTED>"), "{text}");
        assert!(
            !text.contains("abc123") && !text.contains("topsecret"),
            "{text}"
        );
    }
}

#[test]
fn session_identity_precedence() {
    //! A valid payload id wins, then a valid ECC_SESSION_ID, then CLAUDE_SESSION_ID.
    let cases = [
        (
            "ecc-native-owner",
            "claude-conversation",
            "stale-parent",
            "claude-conversation",
        ),
        ("", "claude-standalone", "stale-parent", "claude-standalone"),
        (
            "../invalid-owner",
            "claude-standalone",
            "stale-parent",
            "claude-standalone",
        ),
        (
            "ecc-native-owner",
            "bad\\payload",
            "stale-parent",
            "ecc-native-owner",
        ),
        (
            "bad/owner",
            "bad\\payload",
            "claude-legacy",
            "claude-legacy",
        ),
    ];
    for (ecc, payload, legacy, expected) in cases {
        let sandbox = Sandbox::new();
        let out = sandbox.run(
            json!({
                "hook_event_name": "PostToolUse",
                "session_id": payload,
                "tool_name": "Read",
                "tool_input": { "file_path": "src/identity.ts" }
            }),
            &[("ECC_SESSION_ID", ecc), ("CLAUDE_SESSION_ID", legacy)],
        );
        assert_eq!(out.status, 0, "{}", out.stderr);
        let row = sandbox.only_row();
        assert_eq!(row["session_id"], expected, "{ecc} {payload} {legacy}");
        assert_eq!(row["tool_name"], "Read");
        assert_eq!(row["file_paths"], json!(["src/identity.ts"]));
    }
}

#[test]
fn payload_sessions_stay_separate_under_inherited_env() {
    //! Two payload session ids are recorded as-is despite an inherited ECC_SESSION_ID.
    let sandbox = Sandbox::new();
    for session in ["provider-session-a", "provider-session-b"] {
        sandbox.run(
            json!({
                "hook_event_name": "PostToolUse",
                "session_id": session,
                "tool_name": "Read",
                "tool_input": { "file_path": format!("{session}.ts") }
            }),
            &[
                ("ECC_SESSION_ID", "registered-parent"),
                ("CLAUDE_SESSION_ID", "inherited-parent"),
            ],
        );
    }
    let ids: Vec<Value> = sandbox
        .rows()
        .iter()
        .map(|r| r["session_id"].clone())
        .collect();
    assert_eq!(
        ids,
        vec![json!("provider-session-a"), json!("provider-session-b")]
    );
}

#[test]
fn session_id_from_stdin_without_env() {
    //! With no session env vars the session id comes from the stdin payload.
    let sandbox = Sandbox::new();
    sandbox.run(
        json!({
            "session_id": "stdin-session-only",
            "tool_name": "Read",
            "tool_input": { "file_path": "foo.txt" }
        }),
        &[],
    );
    assert_eq!(sandbox.only_row()["session_id"], "stdin-session-only");
}

#[test]
fn invalid_and_empty_input_record_nothing() {
    //! Invalid JSON and empty stdin exit 0 without writing metrics.
    let sandbox = Sandbox::new();
    for raw in ["not valid json {{{", ""] {
        let out = sandbox.run_in(&sandbox.work(), raw, &[("ECC_SESSION_ID", "sess-123")]);
        assert_eq!(out.status, 0, "{}", out.stderr);
    }
    assert!(!sandbox.metrics_file().exists());
}

#[test]
fn rows_need_post_tool_use_tool_and_session() {
    //! Non-PostToolUse events and rows missing a tool name or session id are skipped.
    let read = json!({ "tool_name": "Read", "tool_input": { "file_path": "README.md" } });
    let cases = [
        (
            read.clone(),
            env_of(&[
                ("CLAUDE_HOOK_EVENT_NAME", "PreToolUse"),
                ("ECC_SESSION_ID", "sess"),
            ]),
        ),
        (read, env_of(&[("CLAUDE_HOOK_EVENT_NAME", "PostToolUse")])),
        (
            json!({ "tool_input": { "file_path": "README.md" } }),
            env_of(&[
                ("CLAUDE_HOOK_EVENT_NAME", "PostToolUse"),
                ("ECC_SESSION_ID", "sess"),
            ]),
        ),
    ];
    for (input, env) in cases {
        assert!(build_activity_row(&obj(&input), &env).is_none(), "{input}");
    }
}

#[test]
fn nested_params_and_long_summaries_are_sanitized() {
    //! Params are redacted, depth-limited and truncated; summaries are truncated and flattened.
    let long_value = format!("start {} ghp_{}", "x".repeat(260), "A".repeat(20));
    let input = json!({
        "tool_name": "Lookup",
        "tool_input": {
            "query": long_value,
            "secret": format!("gho_{}", "B".repeat(20)),
            "count": 3,
            "enabled": false,
            "omitted": null,
            "nested": { "a": { "b": { "c": { "d": "too deep" } } } },
            "list": [1, true, null, 4]
        },
        "tool_output": format!("line one\nline two {}", "y".repeat(260))
    });
    let env = env_of(&[
        ("CLAUDE_HOOK_EVENT_NAME", "PostToolUse"),
        ("CLAUDE_SESSION_ID", "claude-fallback"),
    ]);
    let row = value(&build_activity_row(&obj(&input), &env).unwrap());
    assert_eq!(row["session_id"], "claude-fallback");
    assert_eq!(row["file_paths"], json!([]));
    let input_summary = row["input_summary"].as_str().unwrap();
    assert!(input_summary.ends_with("..."), "{input_summary}");
    assert!(!input_summary.contains("ghp_"), "{input_summary}");
    let output_summary = row["output_summary"].as_str().unwrap();
    assert!(output_summary.ends_with("..."), "{output_summary}");
    assert!(!output_summary.contains('\n'), "{output_summary}");
    let params: Value = serde_json::from_str(row["input_params_json"].as_str().unwrap()).unwrap();
    assert_eq!(params["count"], 3);
    assert_eq!(params["enabled"], false);
    assert_eq!(params["omitted"], Value::Null);
    assert_eq!(params["secret"], "<REDACTED>");
    assert_eq!(params["nested"]["a"]["b"]["c"], "[Truncated]");
    assert_eq!(params["list"], json!([1, true, null, 4]));
    assert!(params["query"].as_str().unwrap().ends_with("..."));

    assert_eq!(summarize_output(None), "");
    assert_eq!(summarize_output(Some(&Json::Null)), "");
    assert_eq!(summary(json!("hello\nworld")), "hello world");
    assert_eq!(summary(json!({ "ok": true })), "");
}

#[test]
fn file_paths_from_nested_arrays_skip_duplicates_and_uris() {
    //! Nested path fields are collected once each and remote URIs are dropped.
    let input = json!({
        "file_paths": ["src/a.js", "src/a.js", "https://example.com/file.js", "", { "file_path": "src/b.js" }],
        "nested": {
            "source_path": "app://connector/item",
            "deep": [{ "new_file_path": "src/c.js" }, { "old_file_path": "plugin://plugin/item" }, 42]
        },
        "ignored": "not-a-path-field"
    });
    assert_eq!(
        extract_file_paths(&obj(&input)),
        vec!["src/a.js", "src/b.js", "src/c.js"]
    );
    assert!(extract_file_paths(&Json::Null).is_empty());
    assert!(extract_file_paths(&obj(&json!("src/not-collected.js"))).is_empty());
}

#[test]
fn file_event_previews_by_action() {
    //! Create, delete, one-sided edit, rename, read and touch events carry the JS previews.
    let events = |tool: &str, input: Value| -> Value {
        Value::Array(
            extract_file_events(tool, &obj(&input))
                .iter()
                .map(value)
                .collect(),
        )
    };
    assert_eq!(
        events(
            "Write",
            json!({ "files": [
            { "file_path": "src/new.ts", "content": "first line\nsecond line" },
            { "file_path": "src/new.ts", "content": "first line\nsecond line" },
            { "file_path": "https://example.com/remote.ts", "content": "ignored" }
        ] })
        ),
        json!([{
            "path": "src/new.ts",
            "action": "create",
            "diff_preview": "+ first line second line",
            "patch_preview": "+ first line second line"
        }])
    );
    assert_eq!(
        events(
            "Remove",
            json!({ "file_path": "src/old.ts", "content": "legacy line" })
        ),
        json!([{ "path": "src/old.ts", "action": "delete", "patch_preview": "- legacy line" }])
    );
    assert_eq!(
        events(
            "Edit",
            json!({ "edits": [
            { "file_path": "src/before.ts", "old_string": "legacy", "new_string": "" },
            { "file_path": "src/after.ts", "old_string": "", "new_string": "modern" },
            { "file_path": "src/no-preview.ts", "old_string": "", "new_string": "" }
        ] })
        ),
        json!([
            { "path": "src/before.ts", "action": "modify", "diff_preview": "legacy ->", "patch_preview": "@@\n- legacy" },
            { "path": "src/after.ts", "action": "modify", "diff_preview": "-> modern", "patch_preview": "@@\n+ modern" },
            { "path": "src/no-preview.ts", "action": "modify" }
        ])
    );
    assert_eq!(
        events(
            "Rename",
            json!({ "old_file_path": "src/old-name.ts", "new_file_path": "src/new-name.ts" })
        ),
        json!([
            { "path": "src/old-name.ts", "action": "move" },
            { "path": "src/new-name.ts", "action": "move" }
        ])
    );
    assert!(extract_file_events("Read", &Json::Null).is_empty());
    assert_eq!(
        events("Touch", json!({ "file_path": "src/touched.ts" })),
        json!([{ "path": "src/touched.ts", "action": "touch" }])
    );
}

#[test]
fn create_preview_outside_git_is_unchanged() {
    //! Outside a git repo a Write keeps its create preview and a numeric output summary.
    let sandbox = Sandbox::new();
    sandbox.run(
        json!({
            "tool_name": "Write",
            "tool_input": { "file_path": "created.txt", "content": "alpha\nbeta" },
            "tool_output": 17
        }),
        &[("ECC_SESSION_ID", "ecc-session-non-git-create")],
    );
    let row = sandbox.only_row();
    assert_eq!(row["output_summary"], "17");
    assert_eq!(
        row["file_events"],
        json!([{
            "path": "created.txt",
            "action": "create",
            "diff_preview": "+ alpha beta",
            "patch_preview": "+ alpha beta"
        }])
    );
}

#[test]
fn absolute_path_outside_repo_is_kept() {
    //! An absolute path outside the repo is recorded as-is with a read event.
    let sandbox = Sandbox::new();
    let outside = TempDir::new("activity-outside");
    let file = outside.path().join("outside.txt");
    fs::write(&file, "outside").unwrap();
    let file = file.display().to_string();
    sandbox.run(
        json!({ "tool_name": "Read", "tool_input": { "file_path": file }, "tool_output": "read outside" }),
        &[("ECC_SESSION_ID", "ecc-session-absolute-outside")],
    );
    let row = sandbox.only_row();
    assert_eq!(row["file_paths"], json!([file]));
    assert_eq!(
        row["file_events"],
        json!([{ "path": file, "action": "read" }])
    );
}

#[test]
fn output_summaries_redact_credentials() {
    //! Output summaries keep only Bash sizes and redact the credential shapes governance-capture detects.
    assert_eq!(summary(json!({ "stdout": "out", "stderr": "" })), "");
    assert_eq!(
        summary(json!(format!("token ghp_{}", "A".repeat(20)))),
        "token <REDACTED>"
    );
    let bash = build_activity_row(
        &obj(&json!({
            "hook_event_name": "PostToolUse",
            "session_id": "sess-1",
            "tool_name": "Bash",
            "tool_input": { "command": "npm test" },
            "tool_response": { "stdout": "12 passing\n", "stderr": "warn: slow\n", "interrupted": false, "isImage": false }
        })),
        &Env::new(),
    )
    .unwrap();
    assert_eq!(
        value(&bash)["output_summary"],
        "stdout: 11 chars, stderr: 11 chars"
    );
    let jwt = [
        format!("eyJ{}", "a".repeat(12)),
        format!("eyJ{}", "b".repeat(12)),
        "c".repeat(12),
    ]
    .join(".");
    let long_name = format!("API_KEY_{}", "A".repeat(65));
    let long_secret = format!("{}_SECRET", "A".repeat(100));
    let cases = [
        (
            "api_key = \"example-secret-value\"\n".to_string(),
            "api_key = <REDACTED>".to_string(),
        ),
        (
            "OPENAI_API_KEY=sk-abc123def456\nDEBUG=1".into(),
            "OPENAI_API_KEY=<REDACTED> DEBUG=1".into(),
        ),
        (
            "AWS_SECRET_ACCESS_KEY=example-secret-value".into(),
            "AWS_SECRET_ACCESS_KEY=<REDACTED>".into(),
        ),
        (
            "DOCKER_AUTH_CONFIG={\"auths\":{\"registry\":{}}}".into(),
            "DOCKER_AUTH_CONFIG=<REDACTED>".into(),
        ),
        (
            "DOCKER_AUTH_CONFIG={\"auths\": {\"registry\": {\"auth\": \"dXNlcjpwYXNz\"}}}".into(),
            "DOCKER_AUTH_CONFIG=<REDACTED>".into(),
        ),
        (
            "{\"auths\":{\"registry\":{\"auth\":\"dXNlcjpwYXNz\"}}}".into(),
            "{\"auths\":{\"registry\":{\"auth\":<REDACTED>}}}".into(),
        ),
        (
            "auth_method=oidc author=Jane".into(),
            "auth_method=oidc author=Jane".into(),
        ),
        (
            "{\"token\": \"abc.def\", \"user\": \"bob\"}".into(),
            "{\"token\": <REDACTED>, \"user\": \"bob\"}".into(),
        ),
        (
            format!("Bearer {jwt} done"),
            "Bearer <REDACTED> done".into(),
        ),
        (
            "-----BEGIN RSA PRIVATE KEY-----\nMIIE...".into(),
            "<REDACTED>".into(),
        ),
        (format!("ghu_{}", "C".repeat(36)), "<REDACTED>".into()),
        (
            "Unexpected tokens: 0, max_tokens=4096, tokenizer=bpe, author=Jane".into(),
            "Unexpected tokens: 0, max_tokens=4096, tokenizer=bpe, author=Jane".into(),
        ),
        (
            "{\"token\":null,\"status\":\"failed\",\"exit_code\":1}".into(),
            "{\"token\":<REDACTED>,\"status\":\"failed\",\"exit_code\":1}".into(),
        ),
        (
            "{\"api_key\":\"part1\\\" part2\"}".into(),
            "{\"api_key\":<REDACTED>}".into(),
        ),
        (
            "CLIENT_SECRET=alpha,beta DEBUG=1".into(),
            "CLIENT_SECRET=<REDACTED> DEBUG=1".into(),
        ),
        (
            "client_secret: alpha,beta".into(),
            "client_secret: <REDACTED>".into(),
        ),
        (
            format!("{long_name}=example-secret-value"),
            format!("{long_name}=<REDACTED>"),
        ),
        (
            format!("{long_secret}=example-secret-value"),
            format!("{long_secret}=<REDACTED>"),
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(summary(json!(input)), expected, "{input}");
    }
    for output in [
        "a.".repeat(64_000),
        "secret".repeat(21_000),
        "x.secret:".repeat(14_000),
        "\"a\":".repeat(32_000),
    ] {
        let start = Instant::now();
        summary(json!(output));
        let elapsed = start.elapsed().as_millis();
        assert!(elapsed < 4000, "{} chars took {elapsed} ms", output.len());
    }
}

#[test]
fn structured_tool_results_leave_no_trace() {
    //! No part of a structured tool_response is saved; only Bash sizes or adapted text remain.
    let sandbox = Sandbox::new();
    let marker = "S3CR3T-MARK";
    let escaped =
        serde_json::to_string(&json!({ "token": format!("{marker}-escaped") }).to_string())
            .unwrap();
    let bash_output = [
        format!("{{\"token\": \"{marker}-direct\"}}"),
        escaped,
        format!("Authorization: Bearer {marker}-header"),
        format!("\"Authorization\": \"Bearer {marker}-quoted\""),
        format!("API_TOKEN={marker}\\ escaped-space"),
    ]
    .join("\n");
    let double = serde_json::to_string(
        &serde_json::to_string(&format!("password={marker}-double")).unwrap(),
    )
    .unwrap();
    let payloads = [
        json!({
            "tool_name": "Bash",
            "tool_input": { "command": "cat .env" },
            "tool_response": { "stdout": bash_output, "stderr": "", "interrupted": false, "isImage": false }
        }),
        json!({
            "tool_name": "mcp__example__fetch",
            "tool_input": {},
            "tool_response": {
                "content": [{ "type": "text", "text": json!({ "api_key": format!("{marker}-nested") }).to_string() }],
                "headers": { "Authorization": format!("Bearer {marker}-field") },
                "raw": double
            }
        }),
        json!({
            "tool_name": "Read",
            "tool_input": { "file_path": "README.md" },
            "tool_output": { "output": "adapted result text" }
        }),
    ];
    for payload in payloads {
        let out = sandbox.run(payload, &[("ECC_SESSION_ID", "sess-privacy")]);
        assert_eq!(out.status, 0, "{}", out.stderr);
    }
    let saved = fs::read_to_string(sandbox.metrics_file()).unwrap();
    assert!(!saved.contains(marker), "{saved}");
    let summaries: Vec<Value> = sandbox
        .rows()
        .iter()
        .map(|r| r["output_summary"].clone())
        .collect();
    assert_eq!(
        summaries,
        vec![
            json!(format!(
                "stdout: {} chars, stderr: 0 chars",
                bash_output.encode_utf16().count()
            )),
            json!(""),
            json!("adapted result text"),
        ]
    );
}
