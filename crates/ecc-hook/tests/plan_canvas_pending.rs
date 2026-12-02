mod support;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ecc_hook::common::js::Json;
use ecc_hook::hooks::plan_canvas_pending::{build_reason, describe_item, Delivery};
use serde_json::{json, Value};
use support::{run_hook, temp_dir, Run};

const HOOK: &str = "stop:plan-canvas-pending";

fn session(key: Value, file: &Path, pending: Value, overrides: Value) -> Value {
    let at = "2026-01-01T00:00:00.000Z";
    let status = if pending.as_array().is_some_and(|p| !p.is_empty()) {
        "feedback"
    } else {
        "open"
    };
    let mut record = json!({
        "key": key,
        "file": file,
        "status": status,
        "chat": [],
        "pendingFeedback": pending,
        "createdAt": at,
        "updatedAt": at,
    });
    for (k, v) in overrides.as_object().unwrap() {
        record[k] = v.clone();
    }
    record
}

fn chat(text: &str) -> Value {
    json!([{ "id": "fb-1", "kind": "chat", "text": text, "at": "2026-01-01T00:00:00.000Z" }])
}

fn write_state(state_dir: &Path, sessions: Value) {
    std::fs::create_dir_all(state_dir).unwrap();
    let state = json!({ "sessions": sessions, "feedbackCounter": 0 });
    std::fs::write(
        state_dir.join("sessions.json"),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();
}

fn read_pending(state_dir: &Path, key: &str) -> Vec<Value> {
    let state: Value =
        serde_json::from_str(&std::fs::read_to_string(state_dir.join("sessions.json")).unwrap())
            .unwrap();
    state["sessions"][key]["pendingFeedback"]
        .as_array()
        .unwrap()
        .clone()
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Fixture {
        let root = temp_dir("plan-canvas-pending");
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        Fixture { root }
    }

    fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn input(&self) -> String {
        json!({ "cwd": self.project() }).to_string()
    }

    fn run(&self, input: &str, extra: &[(&str, &str)]) -> Run {
        let state = self.state().display().to_string();
        let mut env = vec![("ECC_PLAN_CANVAS_STATE_DIR", state.as_str())];
        env.extend_from_slice(extra);
        run_hook(
            HOOK,
            input.as_bytes(),
            &self.root,
            &self.root.join("home"),
            &env,
        )
    }

    fn decision(&self, input: &str) -> Value {
        let out = self.run(input, &[]);
        assert_eq!(out.status, 0, "{}", out.stderr);
        serde_json::from_str(&out.stdout).unwrap()
    }

    fn passes_through(&self, input: &str) {
        let out = self.run(input, &[]);
        assert_eq!(out.status, 0, "{}", out.stderr);
        assert_eq!(out.stdout, "", "passthrough leaves stdin unchanged");
    }

    fn server_port(&self, port: Value) {
        std::fs::create_dir_all(self.state()).unwrap();
        std::fs::write(
            self.state().join("server.json"),
            json!({ "port": port }).to_string(),
        )
        .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct FakeServer {
    port: u16,
    requests: Arc<Mutex<Vec<(String, String)>>>,
}

fn fake_server(status: &'static str, body: String) -> FakeServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut path = String::new();
            let mut host = String::new();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                let trimmed = line.trim_end().to_string();
                line.clear();
                if trimmed.is_empty() {
                    break;
                }
                if let Some(rest) = trimmed.strip_prefix("GET ") {
                    path = rest.split(' ').next().unwrap_or_default().to_string();
                } else if let Some(value) = trimmed.to_ascii_lowercase().strip_prefix("host:") {
                    host = value.trim().to_string();
                }
            }
            seen.lock().unwrap().push((path, host));
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nLocation: http://example.invalid/should-not-follow\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    FakeServer { port, requests }
}

fn idle_listener() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

#[test]
fn blocks_the_stop_and_hands_over_undelivered_feedback() {
    //! Queued feedback blocks the Stop, the reason carries the text and --reply, and the queue drains.
    let fx = Fixture::new();
    let artifact = fx.project().join("feature.plan.md");
    write_state(
        &fx.state(),
        json!({"aaaaaaaaaaaa": session(json!("aaaaaaaaaaaa"), &artifact, chat("move phase 2 up"), json!({}))}),
    );
    let decision =
        fx.decision(&json!({"cwd": fx.project(), "stop_hook_active": false}).to_string());
    assert_eq!(decision["decision"], "block");
    let reason = decision["reason"].as_str().unwrap();
    assert!(reason.contains("move phase 2 up"));
    assert!(reason.contains("--reply"));
    assert!(read_pending(&fx.state(), "aaaaaaaaaaaa").is_empty());
}

#[test]
fn sessions_file_is_not_rewritten_while_locked() {
    //! A live writer's sessions.json lock keeps the hook from draining the queue underneath it.
    let fx = Fixture::new();
    let artifact = fx.project().join("feature.plan.md");
    write_state(
        &fx.state(),
        json!({"aaaaaaaaaaaa": session(json!("aaaaaaaaaaaa"), &artifact, chat("held"), json!({}))}),
    );
    let lock = fx.state().join("sessions.json.ecc.lock");
    std::fs::write(&lock, json!({ "pid": std::process::id() }).to_string()).unwrap();
    fx.passes_through(&fx.input());
    assert_eq!(read_pending(&fx.state(), "aaaaaaaaaaaa").len(), 1);
    std::fs::remove_file(&lock).unwrap();
    assert_eq!(fx.decision(&fx.input())["decision"], "block");
    assert!(read_pending(&fx.state(), "aaaaaaaaaaaa").is_empty());
}

#[test]
fn a_drained_queue_does_not_block_a_second_time() {
    //! The second Stop after a drain passes stdin through.
    let fx = Fixture::new();
    let artifact = fx.project().join("feature.plan.md");
    write_state(
        &fx.state(),
        json!({"aaaaaaaaaaaa": session(json!("aaaaaaaaaaaa"), &artifact, chat("first"), json!({}))}),
    );
    assert_eq!(fx.decision(&fx.input())["decision"], "block");
    fx.passes_through(&fx.input());
}

#[test]
fn never_blocks_twice_in_a_row_via_stop_hook_active() {
    //! stop_hook_active passes through and drains nothing.
    let fx = Fixture::new();
    let artifact = fx.project().join("a.plan.md");
    write_state(
        &fx.state(),
        json!({"aaaaaaaaaaaa": session(json!("aaaaaaaaaaaa"), &artifact, chat("hello"), json!({}))}),
    );
    fx.passes_through(&json!({"cwd": fx.project(), "stop_hook_active": true}).to_string());
    assert_eq!(read_pending(&fx.state(), "aaaaaaaaaaaa").len(), 1);
}

#[test]
fn ignores_sessions_outside_the_project_unless_scope_is_all() {
    //! Sessions for artifacts outside cwd are skipped unless ECC_PLAN_CANVAS_STOP_SCOPE=all.
    let fx = Fixture::new();
    let other = fx.root.join("other/other.plan.md");
    write_state(
        &fx.state(),
        json!({"bbbbbbbbbbbb": session(json!("bbbbbbbbbbbb"), &other, chat("not yours"), json!({}))}),
    );
    fx.passes_through(&fx.input());
    assert_eq!(read_pending(&fx.state(), "bbbbbbbbbbbb").len(), 1);
    let out = fx.run(&fx.input(), &[("ECC_PLAN_CANVAS_STOP_SCOPE", "all")]);
    let decision: Value = serde_json::from_str(&out.stdout).unwrap();
    assert!(decision["reason"].as_str().unwrap().contains("not yours"));
}

#[test]
fn ended_sessions_and_empty_queues_are_left_alone() {
    //! An ended plan session and an empty queue do not block.
    let fx = Fixture::new();
    write_state(
        &fx.state(),
        json!({
            "cccccccccccc": session(json!("cccccccccccc"), &fx.project().join("ended.plan.md"), chat("stale"), json!({"status": "ended", "endedBy": "user"})),
            "dddddddddddd": session(json!("dddddddddddd"), &fx.project().join("quiet.plan.md"), json!([]), json!({})),
        }),
    );
    fx.passes_through(&fx.input());
    assert_eq!(read_pending(&fx.state(), "cccccccccccc").len(), 1);
}

#[test]
fn an_ended_ui_session_still_hands_over_a_save_and_finish() {
    //! An ended UI session with a finish item is delivered once with no-reopen guidance; stale chat is not.
    let fx = Fixture::new();
    let export = fx.project().join("card.edited.html");
    write_state(
        &fx.state(),
        json!({
            "eeeeeeeeeeee": session(json!("eeeeeeeeeeee"), &fx.project().join("card.html"),
                json!([{"id": "fb-1", "kind": "finish", "editCount": 2, "exportPath": export, "at": "2026-01-01T00:00:00.000Z"}]),
                json!({"status": "ended", "endedBy": "user", "mode": "ui"})),
            "ffffffffffff": session(json!("ffffffffffff"), &fx.project().join("stale.html"), chat("stale"),
                json!({"status": "ended", "endedBy": "user", "mode": "ui"})),
        }),
    );
    let decision = fx.decision(&fx.input());
    let reason = decision["reason"].as_str().unwrap();
    assert!(reason.contains("SAVED AND FINISHED (2 edits)"), "{reason}");
    assert!(reason.contains("saved and finished (or ended) this preview"));
    assert!(!reason.contains("stale"));
    assert!(read_pending(&fx.state(), "eeeeeeeeeeee").is_empty());
    assert_eq!(read_pending(&fx.state(), "ffffffffffff").len(), 1);
}

#[test]
fn renders_feedback_items_readably() {
    //! Annotations, verdicts, UI batches and anchored chat render as fixed sentences; empty items render nothing.
    let item = |text: &str| describe_item(&Json::parse(text).unwrap());
    assert_eq!(
        item(r#"{"kind":"annotation","text":"split this","anchor":{"snippet":"Phase 2"}}"#)
            .as_deref(),
        Some("on \"Phase 2\": split this")
    );
    assert_eq!(
        item(r#"{"kind":"verdict","verdict":"approve"}"#).as_deref(),
        Some("APPROVED the plan")
    );
    assert_eq!(
        item(r#"{"kind":"verdict","verdict":"request-changes","text":"too vague"}"#).as_deref(),
        Some("REQUESTED CHANGES: too vague")
    );
    assert_eq!(item(r#"{"kind":"chat","text":""}"#), None);
    assert_eq!(item("null"), None);
    assert_eq!(
        item(r#"{"kind":"finish","editCount":2,"exportPath":"/p/card.edited.html","editsPath":"/p/card.edits.json"}"#).as_deref(),
        Some("SAVED AND FINISHED (2 edits) - final markup: /p/card.edited.html, edit log: /p/card.edits.json")
    );
    assert_eq!(
        item(r#"{"kind":"edits","edits":[{}],"text":"note"}"#).as_deref(),
        Some("APPLIED EDITS TO THE PREVIEW (1 edit): note")
    );
    assert_eq!(
        item(r#"{"kind":"chat","text":"gray","anchor":{"snippet":"Card"}}"#).as_deref(),
        Some("on \"Card\": gray")
    );
}

fn delivery(key: &str, file: &str, ui: bool, ended: bool) -> Delivery {
    Delivery {
        key: key.to_string(),
        file: file.to_string(),
        ui,
        messages: vec!["x".to_string()],
        session_ended: ended,
    }
}

#[test]
fn reason_names_the_right_canvas_bin_per_session_mode() {
    //! UI batches point at ecc-ui-canvas, mixed batches are headed Plan Canvas, and resume lines never embed the artifact path.
    let reason = build_reason(&[delivery(
        "aaaaaaaaaaaa",
        "/p/sidebar card.html",
        true,
        false,
    )]);
    assert!(reason.starts_with("UI Canvas:"));
    let command = reason
        .lines()
        .find(|line| line.starts_with("    ecc-ui-canvas"))
        .unwrap();
    assert_eq!(
        command,
        "    ecc-ui-canvas await --session-key aaaaaaaaaaaa --reply \"<what you did>\""
    );
    let finished = build_reason(&[delivery("", "/p/card.html", true, true)]);
    assert!(finished.contains("reproduce that exact design"));
    let mixed = build_reason(&[
        delivery("bbbbbbbbbbbb", "/p/a.md", false, false),
        delivery("aaaaaaaaaaaa", "/p/card.html", true, false),
    ]);
    assert!(mixed.starts_with("Plan Canvas:"));
    assert!(mixed.contains("ecc-plan-canvas await --session-key bbbbbbbbbbbb"));
}

#[test]
fn malformed_stdin_and_a_missing_state_dir_fail_open() {
    //! Non-JSON stdin and an absent state directory pass through with exit 0.
    let fx = Fixture::new();
    fx.passes_through("not json");
    fx.passes_through("{}");
}

#[test]
fn loopback_server_drains_only_the_current_project_with_a_fixed_url() {
    //! A live locator gets one GET of the fixed await URL for the own session; stale locators fail open; no locator drains the file.
    let fx = Fixture::new();
    let own = fx.project().join("plan.md");
    let foreign = fx.root.join("other/plan.md");
    write_state(
        &fx.state(),
        json!({
            "aaaaaaaaaaaa": session(json!("aaaaaaaaaaaa"), &own, chat("OWN_FEEDBACK"), json!({})),
            "bbbbbbbbbbbb": session(json!("bbbbbbbbbbbb"), &foreign, chat("OTHER_FEEDBACK"), json!({})),
        }),
    );
    let server = fake_server(
        "200 OK",
        json!({"status": "feedback", "items": [{"kind": "chat", "text": "OWN_FEEDBACK"}]})
            .to_string(),
    );
    fx.server_port(json!(server.port));
    let out = fx.run(&fx.input(), &[]);
    let text = out.stdout;
    let decision: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(decision["decision"], "block");
    assert!(text.contains("OWN_FEEDBACK"));
    assert!(!text.contains("OTHER_FEEDBACK"));
    assert_eq!(
        *server.requests.lock().unwrap(),
        vec![(
            "/api/await?key=aaaaaaaaaaaa&timeoutMs=0".to_string(),
            format!("127.0.0.1:{}", server.port)
        )]
    );
    assert_eq!(read_pending(&fx.state(), "bbbbbbbbbbbb").len(), 1);

    let (closed, closed_port) = idle_listener();
    drop(closed);
    fx.server_port(json!(closed_port));
    fx.passes_through(&fx.input());
    assert_eq!(read_pending(&fx.state(), "aaaaaaaaaaaa").len(), 1);

    std::fs::remove_file(fx.state().join("server.json")).unwrap();
    let fallback = fx.decision(&fx.input());
    assert!(fallback["reason"]
        .as_str()
        .unwrap()
        .contains("OWN_FEEDBACK"));
    assert!(read_pending(&fx.state(), "aaaaaaaaaaaa").is_empty());
    assert_eq!(read_pending(&fx.state(), "bbbbbbbbbbbb").len(), 1);
}

#[test]
fn http_errors_and_redirects_fail_open_without_following() {
    //! 302 and 500 responses pass through, keep the queue, and make exactly one request each.
    for status in ["302 Found", "500 Internal Server Error"] {
        let fx = Fixture::new();
        let artifact = fx.project().join("plan.md");
        write_state(
            &fx.state(),
            json!({"aaaaaaaaaaaa": session(json!("aaaaaaaaaaaa"), &artifact, json!([{"kind": "chat", "text": "KEEP"}]), json!({}))}),
        );
        let server = fake_server(
            status,
            json!({"status": "feedback", "items": [{"kind": "chat", "text": "UNTRUSTED_ERROR_BODY"}]}).to_string(),
        );
        fx.server_port(json!(server.port));
        fx.passes_through(&fx.input());
        assert_eq!(read_pending(&fx.state(), "aaaaaaaaaaaa").len(), 1);
        assert_eq!(server.requests.lock().unwrap().len(), 1);
    }
}

#[test]
fn invalid_ports_and_keys_make_no_request_and_keep_feedback() {
    //! Malformed locator ports and non-canonical session keys pass through without any HTTP request.
    let (listener, port) = idle_listener();
    let fx = Fixture::new();
    let artifact = fx.project().join("plan.md");
    for bad_port in [
        json!(0),
        json!(-1),
        json!(65536),
        json!(f64::from(port) + 0.5),
        json!(port.to_string()),
        Value::Null,
    ] {
        write_state(
            &fx.state(),
            json!({"aaaaaaaaaaaa": session(json!("aaaaaaaaaaaa"), &artifact, json!([{"kind": "chat", "text": "KEEP"}]), json!({}))}),
        );
        fx.server_port(bad_port);
        fx.passes_through(&fx.input());
        assert_eq!(read_pending(&fx.state(), "aaaaaaaaaaaa").len(), 1);
    }
    fx.server_port(json!(port));
    for key in [
        json!("bad?key=SECRET&other=1"),
        json!("A".repeat(12)),
        json!("a".repeat(13)),
        json!(format!("{}\n", "a".repeat(12))),
        json!(format!("{}\r\n", "a".repeat(12))),
        json!("a".repeat(100_000)),
        json!({}),
        Value::Null,
    ] {
        write_state(
            &fx.state(),
            json!({"aaaaaaaaaaaa": session(key, &artifact, json!([{"kind": "chat", "text": "KEEP"}]), json!({}))}),
        );
        fx.passes_through(&fx.input());
        assert_eq!(read_pending(&fx.state(), "aaaaaaaaaaaa").len(), 1);
    }
    assert!(listener.accept().is_err(), "no HTTP request was made");
}

#[test]
fn drains_feedback_queued_under_claude_config_dir() {
    //! Without a state override the hook drains CLAUDE_CONFIG_DIR/plan-canvas, not ~/.claude.
    let fx = Fixture::new();
    let profile = fx.root.join("profile/.claude-work");
    let state = profile.join("plan-canvas");
    let artifact = fx.project().join("plan.md");
    let queued =
        json!([{"kind": "verdict", "verdict": "request-changes", "text": "tighten step 2"}]);
    write_state(
        &state,
        json!({"aaaaaaaaaaaa": session(json!("aaaaaaaaaaaa"), &artifact, queued, json!({}))}),
    );
    let profile_text = profile.display().to_string();
    let out = run_hook(
        HOOK,
        fx.input().as_bytes(),
        &fx.root,
        &fx.root.join("home"),
        &[("CLAUDE_CONFIG_DIR", &profile_text)],
    );
    let decision: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(decision["decision"], "block");
    assert!(decision["reason"]
        .as_str()
        .unwrap()
        .contains("tighten step 2"));
    assert!(read_pending(&state, "aaaaaaaaaaaa").is_empty());
}
