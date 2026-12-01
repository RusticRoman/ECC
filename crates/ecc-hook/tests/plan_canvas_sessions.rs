mod support;

use std::path::Path;

use ecc_hook::common::js::Json;
use ecc_hook::hooks::plan_canvas_sessions::build_context;
use serde_json::{json, Value};
use support::{run_hook, temp_dir, Run};

const HOOK: &str = "session-start:plan-canvas-sessions";

fn write_state(state_dir: &Path, sessions: Value) {
    std::fs::create_dir_all(state_dir).unwrap();
    std::fs::write(
        state_dir.join("sessions.json"),
        json!({ "sessions": sessions }).to_string(),
    )
    .unwrap();
}

fn run_with_state_dir(dir: &Path, state_dir: &Path) -> Run {
    let state = state_dir.display().to_string();
    run_hook(
        HOOK,
        b"{}",
        dir,
        &dir.join("home"),
        &[("ECC_PLAN_CANVAS_STATE_DIR", &state)],
    )
}

#[test]
fn prints_nothing_when_no_state_exists() {
    //! A missing state directory exits 0 with empty stdout.
    let dir = temp_dir("plan-canvas-sessions");
    let out = run_with_state_dir(&dir, &dir.join("missing"));
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, "");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prints_nothing_when_all_sessions_are_ended() {
    //! Ended sessions are not surfaced.
    let dir = temp_dir("plan-canvas-sessions");
    write_state(
        &dir.join("ended"),
        json!({"abc123abc123": {"key": "abc123abc123", "file": "/x/plan.md", "status": "ended", "endedBy": "user", "pendingFeedback": []}}),
    );
    let out = run_with_state_dir(&dir, &dir.join("ended"));
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, "");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn surfaces_open_sessions_with_resume_guidance() {
    //! An open session is listed with its pending feedback count and the plan-canvas resume command.
    let dir = temp_dir("plan-canvas-sessions");
    write_state(
        &dir.join("open"),
        json!({"abc123abc123": {
            "key": "abc123abc123",
            "file": "/projects/x/.claude/plans/feature.plan.md",
            "status": "feedback",
            "pendingFeedback": [{"id": "fb-1"}, {"id": "fb-2"}],
        }}),
    );
    let out = run_with_state_dir(&dir, &dir.join("open"));
    let text = out.stdout;
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(text.contains("[PlanCanvas]"));
    assert!(text.contains("/projects/x/.claude/plans/feature.plan.md"));
    assert!(text.contains("2 undelivered feedback items"));
    assert!(text.contains("plan-canvas.js await"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_state_never_blocks_session_start() {
    //! An unparseable sessions.json exits 0 with empty stdout.
    let dir = temp_dir("plan-canvas-sessions");
    let state = dir.join("corrupt");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("sessions.json"), "{nope").unwrap();
    let out = run_with_state_dir(&dir, &state);
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, "");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tags_ui_sessions_and_names_the_ui_canvas_resume_command() {
    //! UI sessions are tagged [ui canvas] and only then is the ui-canvas resume command named.
    let sessions = [
        Json::parse(r#"{"file":"/p/plan.md","pendingFeedback":[]}"#).unwrap(),
        Json::parse(r#"{"file":"/p/card.html","mode":"ui","pendingFeedback":[{},{}]}"#).unwrap(),
    ];
    let context = build_context(&sessions);
    assert!(context.contains("/p/card.html [ui canvas] (2 undelivered feedback items)"));
    assert!(context.contains("node scripts/ui-canvas.js await <file>"));
    let plan_only = build_context(&sessions[..1]);
    assert!(!plan_only.contains("ui-canvas"));
}

#[test]
fn reads_sessions_under_claude_config_dir() {
    //! Without a state override the hook reads CLAUDE_CONFIG_DIR/plan-canvas and ignores ~/.claude.
    let dir = temp_dir("plan-canvas-sessions");
    let profile = dir.join("profile/.claude-work");
    write_state(
        &profile.join("plan-canvas"),
        json!({"k1": {"file": "/work/plan.md", "status": "open", "pendingFeedback": []}}),
    );
    let profile_text = profile.display().to_string();
    let out = run_hook(
        HOOK,
        b"{}",
        &dir,
        &dir.join("home"),
        &[("CLAUDE_CONFIG_DIR", &profile_text)],
    );
    assert!(out.stdout.contains("/work/plan.md"));

    let other = temp_dir("plan-canvas-sessions");
    write_state(
        &other.join("home/.claude/plan-canvas"),
        json!({"k1": {"file": "/work/leaked.md", "status": "open", "pendingFeedback": []}}),
    );
    let empty_profile = other.join("profile/.claude-work").display().to_string();
    let out = run_hook(
        HOOK,
        b"{}",
        &other,
        &other.join("home"),
        &[("CLAUDE_CONFIG_DIR", &empty_profile)],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_eq!(out.stdout.trim(), "");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other);
}
