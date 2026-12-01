mod support;

use std::fs;
use std::path::Path;

use serde_json::{json, Value};
use support::TempDir;

use ecc_hook::common::js::Json;
use ecc_hook::common::session_bridge::write_bridge_atomic;
use ecc_hook::common::time::iso_now;
use ecc_hook::hooks::ecc_context_monitor::{
    cost_warnings_enabled, detect_loop, evaluate_conditions, run_raw, severity_label, Warning,
};
use ecc_hook::Env;

fn obj(value: Value) -> Json {
    Json::parse(&value.to_string()).unwrap()
}

fn warnings(bridge: Value, cost: bool, gate: bool) -> Vec<Warning> {
    evaluate_conditions(&obj(bridge), cost, gate).unwrap()
}

fn of_kind(list: &[Warning], kind: &str) -> Option<Warning> {
    list.iter().find(|w| w.kind == kind).cloned()
}

fn tmp_env(dir: &Path, extra: &[(&str, &str)]) -> Env {
    let mut env = Env::from([("TMPDIR".to_string(), dir.display().to_string())]);
    for (key, value) in extra {
        env.insert(key.to_string(), value.to_string());
    }
    env
}

fn set_bridge(session: &str, mut bridge: Value, env: &Env) {
    bridge["last_timestamp"] = json!(iso_now());
    write_bridge_atomic(session, &obj(bridge), env).unwrap();
}

fn context_of(output: &str) -> String {
    let value: Value =
        serde_json::from_str(output).unwrap_or_else(|e| panic!("not JSON ({e}): {output}"));
    assert_eq!(value["hookSpecificOutput"]["hookEventName"], "PostToolUse");
    value["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .to_string()
}

fn in_band_transcript(dir: &Path) -> String {
    let path = dir.join("transcript.jsonl");
    let line = json!({
        "type": "assistant",
        "message": {
            "model": "claude-unknown-x",
            "usage": {
                "input_tokens": 190000,
                "cache_read_input_tokens": 0,
                "cache_creation_input_tokens": 0,
                "output_tokens": 50
            }
        }
    });
    fs::write(&path, format!("{line}\n")).unwrap();
    path.display().to_string()
}

#[test]
fn context_thresholds_map_to_severity() {
    //! 20% remaining is CRITICAL (3), 30% is WARNING (2), 50% has no context warning.
    let critical = of_kind(
        &warnings(json!({ "context_remaining_pct": 20 }), true, false),
        "context",
    )
    .unwrap();
    assert_eq!(critical.severity, 3);
    assert!(critical.message.contains("CRITICAL"));
    let warning = of_kind(
        &warnings(json!({ "context_remaining_pct": 30 }), true, false),
        "context",
    )
    .unwrap();
    assert_eq!(warning.severity, 2);
    assert!(warning.message.contains("WARNING"));
    assert!(of_kind(
        &warnings(json!({ "context_remaining_pct": 50 }), true, false),
        "context"
    )
    .is_none());
}

#[test]
fn active_gate_suppresses_only_context_warnings() {
    //! A confirmed-active gate hides context warnings; cost warnings still fire.
    let bridge = json!({ "context_remaining_pct": 20, "total_cost_usd": 55 });
    let gated = warnings(bridge.clone(), true, true);
    assert!(of_kind(&gated, "context").is_none());
    assert!(of_kind(&gated, "cost").is_some());
    let open = warnings(bridge, true, false);
    assert_eq!(of_kind(&open, "context").unwrap().severity, 3);
}

#[test]
fn cost_thresholds_map_to_severity() {
    //! $55 is CRITICAL, $12 WARNING, $6 NOTICE and $2 has no cost warning.
    for (cost, severity, label) in [(55, 3, "CRITICAL"), (12, 2, "WARNING"), (6, 1, "NOTICE")] {
        let warning = of_kind(
            &warnings(json!({ "total_cost_usd": cost }), true, false),
            "cost",
        )
        .unwrap();
        assert_eq!(warning.severity, severity, "${cost}");
        assert!(warning.message.contains(label), "{}", warning.message);
    }
    assert!(of_kind(
        &warnings(json!({ "total_cost_usd": 2 }), true, false),
        "cost"
    )
    .is_none());
}

#[test]
fn disabled_cost_warnings_keep_context_warnings() {
    //! Turning cost warnings off keeps the context warning.
    let list = warnings(
        json!({ "context_remaining_pct": 20, "total_cost_usd": 55 }),
        false,
        false,
    );
    assert!(of_kind(&list, "cost").is_none());
    assert_eq!(of_kind(&list, "context").unwrap().severity, 3);
}

#[test]
fn cost_warning_env_defaults_on() {
    //! ECC_CONTEXT_MONITOR_COST_WARNINGS defaults on; false and 0 turn it off; yes keeps it on.
    let with = |value: Option<&str>| {
        let mut env = Env::new();
        if let Some(value) = value {
            env.insert("ECC_CONTEXT_MONITOR_COST_WARNINGS".into(), value.into());
        }
        cost_warnings_enabled(&env)
    };
    assert!(with(None));
    assert!(!with(Some("false")));
    assert!(!with(Some("0")));
    assert!(with(Some("yes")));
}

#[test]
fn scope_warning_above_twenty_files() {
    //! 25 modified files give a SCOPE warning (2); 10 give none.
    let scope = of_kind(
        &warnings(json!({ "files_modified_count": 25 }), true, false),
        "scope",
    )
    .unwrap();
    assert_eq!(scope.severity, 2);
    assert!(scope.message.contains("SCOPE"));
    assert!(of_kind(
        &warnings(json!({ "files_modified_count": 10 }), true, false),
        "scope"
    )
    .is_none());
}

#[test]
fn loop_detection_needs_five_identical_calls() {
    //! Five identical tool calls are a loop; four of five, all different or none are not.
    let same = json!({ "tool": "Bash", "hash": "abc" });
    let (tool, count) = detect_loop(Some(&obj(json!([same, same, same, same, same])))).unwrap();
    assert_eq!(tool, "Bash");
    assert!(count >= 5);
    let other = json!({ "tool": "Edit", "hash": "def" });
    assert!(detect_loop(Some(&obj(json!([same, same, same, same, other])))).is_none());
    let distinct: Vec<Value> = (0..5)
        .map(|i| json!({ "tool": "Bash", "hash": format!("h{i}") }))
        .collect();
    assert!(detect_loop(Some(&obj(json!(distinct)))).is_none());
    assert!(detect_loop(Some(&obj(json!([])))).is_none());
}

#[test]
fn severity_labels() {
    //! Severity 3, 2 and 1 map to critical, warning and notice.
    assert_eq!(severity_label(3), "critical");
    assert_eq!(severity_label(2), "warning");
    assert_eq!(severity_label(1), "notice");
}

#[test]
fn input_without_session_is_returned_unchanged() {
    //! Empty input and input without a session id pass through unchanged.
    let dir = TempDir::new("ctx-monitor");
    let env = tmp_env(dir.path(), &[]);
    assert_eq!(run_raw("", &env), "");
    let input = json!({ "tool_name": "Bash", "tool_input": { "command": "ls" } }).to_string();
    assert_eq!(run_raw(&input, &env), input);
}

#[test]
fn missing_transcript_keeps_context_critical() {
    //! Without a transcript the gate cannot evaluate, so CONTEXT CRITICAL still fires.
    let dir = TempDir::new("ctx-monitor");
    let env = tmp_env(dir.path(), &[]);
    set_bridge("ctx-fallback", json!({ "context_remaining_pct": 8 }), &env);
    let input = json!({ "session_id": "ctx-fallback", "tool_name": "Bash" }).to_string();
    assert!(context_of(&run_raw(&input, &env)).contains("CONTEXT CRITICAL"));
}

#[test]
fn enforcing_gate_with_in_band_transcript_defers() {
    //! In enforce mode an in-band transcript makes the monitor return the input unchanged.
    let dir = TempDir::new("ctx-monitor");
    let env = tmp_env(dir.path(), &[("ECC_CONTEXT_GATE_MODE", "enforce")]);
    let transcript = in_band_transcript(dir.path());
    set_bridge("ctx-active", json!({ "context_remaining_pct": 8 }), &env);
    let input =
        json!({ "session_id": "ctx-active", "tool_name": "Bash", "transcript_path": transcript })
            .to_string();
    assert_eq!(run_raw(&input, &env), input);
}

#[test]
fn advisory_gate_keeps_context_critical() {
    //! Without ECC_CONTEXT_GATE_MODE the gate is advisory and CONTEXT CRITICAL still fires.
    let dir = TempDir::new("ctx-monitor");
    let env = tmp_env(dir.path(), &[]);
    let transcript = in_band_transcript(dir.path());
    set_bridge("ctx-advisory", json!({ "context_remaining_pct": 8 }), &env);
    let input =
        json!({ "session_id": "ctx-advisory", "tool_name": "Bash", "transcript_path": transcript })
            .to_string();
    assert!(context_of(&run_raw(&input, &env)).contains("CONTEXT CRITICAL"));
}

#[test]
fn cost_warning_off_hides_cost_at_run_time() {
    //! ECC_CONTEXT_MONITOR_COST_WARNINGS=off drops COST CRITICAL but keeps CONTEXT CRITICAL.
    let dir = TempDir::new("ctx-monitor");
    let env = tmp_env(dir.path(), &[("ECC_CONTEXT_MONITOR_COST_WARNINGS", "off")]);
    set_bridge(
        "ctx-cost-off",
        json!({ "context_remaining_pct": 20, "total_cost_usd": 55 }),
        &env,
    );
    let input = json!({ "session_id": "ctx-cost-off", "tool_name": "Bash" }).to_string();
    let message = context_of(&run_raw(&input, &env));
    assert!(message.contains("CONTEXT CRITICAL"), "{message}");
    assert!(!message.contains("COST CRITICAL"), "{message}");
}

#[test]
fn cost_warnings_dedupe_by_tier() {
    //! A cost tier fires once, stays silent within the tier and re-fires on escalation.
    let dir = TempDir::new("ctx-monitor");
    let env = tmp_env(dir.path(), &[]);
    let input = json!({ "session_id": "ctx-tier", "tool_name": "Bash" }).to_string();
    set_bridge("ctx-tier", json!({ "total_cost_usd": 6 }), &env);
    assert!(context_of(&run_raw(&input, &env)).contains("COST NOTICE"));
    set_bridge("ctx-tier", json!({ "total_cost_usd": 6.4 }), &env);
    assert_eq!(run_raw(&input, &env), input);
    set_bridge("ctx-tier", json!({ "total_cost_usd": 12 }), &env);
    assert!(context_of(&run_raw(&input, &env)).contains("COST WARNING"));
}
