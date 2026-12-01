mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use support::{run_hook, temp_dir};

const HOOK: &str = "post:skill:track";

fn runs_file(dir: &Path) -> PathBuf {
    dir.join("home/.claude/state/skill-runs.jsonl")
}

fn payload(overrides: Value) -> String {
    let mut base = json!({
        "hook_event_name": "PostToolUse",
        "tool_name": "Skill",
        "tool_input": {"skill_id": "code-review", "skill_version": "1.2.0"},
        "tool_response": {},
    });
    for (key, value) in overrides.as_object().unwrap() {
        base[key] = value.clone();
    }
    base.to_string()
}

fn records(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(runs_file(dir))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn record_for(overrides: Value) -> Option<Value> {
    let dir = temp_dir("skill-runs");
    let out = run_hook(
        HOOK,
        payload(overrides).as_bytes(),
        &dir,
        &dir.join("home"),
        &[],
    );
    assert_eq!(out.status, 0);
    assert!(out.stdout.is_empty());
    let found = records(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(found.len() <= 1);
    found.into_iter().next()
}

#[test]
fn an_end_to_end_skill_run_lands_one_non_sensitive_record() {
    //! A Skill call lands exactly one record with a synthesized description and no prompt text.
    let secret = "PROMPT-SECRET-do-not-persist";
    let record = record_for(json!({"tool_input": {
        "skill_id": "code-review",
        "skill_version": "1.2.0",
        "task_description": secret,
        "description": secret,
        "prompt": secret,
        "taskDescription": secret,
    }}))
    .unwrap();
    assert_eq!(record["skill_id"], "code-review");
    assert_eq!(record["skill_version"], "1.2.0");
    assert_eq!(record["outcome"], "success");
    assert_eq!(record["task_description"], "Skill invocation: code-review");
    assert!(!record.to_string().contains(secret));
}

#[test]
fn extracts_the_skill_id_from_every_known_field() {
    //! skill_id, skillId, skill, name, command and a bare string tool_input all name the skill.
    for (input, expected) in [
        (json!({"skill_id": "a"}), "a"),
        (json!({"skillId": "b"}), "b"),
        (json!({"skill": "c"}), "c"),
        (json!({"name": "d"}), "d"),
        (json!({"command": "e"}), "e"),
        (json!("bare-string"), "bare-string"),
    ] {
        let record = record_for(json!({ "tool_input": input })).unwrap();
        assert_eq!(record["skill_id"], expected);
        assert_eq!(record["skill_version"], "unknown");
    }
}

#[test]
fn rejects_unusable_skill_ids_instead_of_truncating() {
    //! Missing, over-long or free-text skill ids record nothing; 128 characters is still accepted.
    for input in [
        json!({}),
        json!(42),
        json!({"skill_id": "x".repeat(129)}),
        json!({"skill_id": "summarize this: my api key is sk-abc"}),
        json!({"skill_id": "line\nbreak"}),
        json!({"skill_id": "   "}),
    ] {
        assert!(record_for(json!({ "tool_input": input })).is_none());
    }
    let record = record_for(json!({"tool_input": {"skill_id": "x".repeat(128)}})).unwrap();
    assert_eq!(record["skill_id"], "x".repeat(128));
}

#[test]
fn drops_a_non_identifier_skill_version() {
    //! A free-text skill_version is stored as "unknown".
    let record = record_for(json!({"tool_input": {
        "skill_id": "code-review",
        "skill_version": "v1 (as requested by the user in chat)",
    }}))
    .unwrap();
    assert_eq!(record["skill_version"], "unknown");
}

#[test]
fn derives_failure_and_success_outcomes() {
    //! PostToolUseFailure and error-bearing responses are failures; anything else is a success.
    for overrides in [
        json!({"hook_event_name": "PostToolUseFailure"}),
        json!({"tool_response": {"is_error": true}}),
        json!({"tool_response": {"isError": true}}),
        json!({"tool_response": {"status": "ERROR"}}),
        json!({"tool_response": {"error": "boom"}}),
    ] {
        assert_eq!(record_for(overrides).unwrap()["outcome"], "failure");
    }
    for overrides in [json!({}), json!({"tool_response": {"status": "ok"}})] {
        assert_eq!(record_for(overrides).unwrap()["outcome"], "success");
    }
}

#[test]
fn accepts_both_harness_spellings_of_the_skill_tool() {
    //! Skill, skill and padded SKILL record a run; other tools and malformed input record nothing.
    for name in ["Skill", "skill", "  SKILL  "] {
        assert!(record_for(json!({ "tool_name": name })).is_some());
    }
    for name in [json!("Bash"), json!("bash"), json!(""), json!(42)] {
        assert!(record_for(json!({ "tool_name": name })).is_none());
    }
    for raw in ["not json", ""] {
        let dir = temp_dir("skill-runs");
        let out = run_hook(HOOK, raw.as_bytes(), &dir, &dir.join("home"), &[]);
        assert_eq!(out.status, 0);
        assert!(records(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn writes_the_sink_owner_only_and_retightens_it() {
    //! The run history is created 0600 and an existing world-readable file is tightened to 0600.
    let dir = temp_dir("skill-runs");
    let file = runs_file(&dir);
    run_hook(
        HOOK,
        payload(json!({})).as_bytes(),
        &dir,
        &dir.join("home"),
        &[],
    );
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    run_hook(
        HOOK,
        payload(json!({})).as_bytes(),
        &dir,
        &dir.join("home"),
        &[],
    );
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(records(&dir).len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_sink_is_bounded_by_the_retention_cap() {
    //! Past 5000 records the oldest are trimmed and the newest run is kept.
    let dir = temp_dir("skill-runs");
    let file = runs_file(&dir);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let seeded: String = (0..5000)
        .map(|i| format!("{}\n", json!({"skill_id": format!("skill-{i}")})))
        .collect();
    std::fs::write(&file, seeded).unwrap();
    run_hook(
        HOOK,
        payload(json!({})).as_bytes(),
        &dir,
        &dir.join("home"),
        &[],
    );
    let found = records(&dir);
    assert_eq!(found.len(), 5000);
    assert_eq!(found[0]["skill_id"], "skill-1");
    assert_eq!(found[4999]["skill_id"], "code-review");
    let _ = std::fs::remove_dir_all(&dir);
}
