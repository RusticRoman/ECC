use std::path::PathBuf;

use crate::common::context_gate::gate_owns_transcript;
use crate::common::fs::node_tmpdir;
use crate::common::js::{js_to_fixed, js_trim, parse_hook_input, Json};
use crate::common::session_bridge::{
    read_bridge, read_context_observation, read_json, resolve_session_id, write_json_atomic,
};
use crate::common::time::{date_parse, now_ms};
use crate::{Env, HookCtx, HookResult};

const CONTEXT_WARNING_PCT: f64 = 35.0;
const CONTEXT_CRITICAL_PCT: f64 = 25.0;
const COST_NOTICE_USD: f64 = 5.0;
const COST_WARNING_USD: f64 = 10.0;
const COST_CRITICAL_USD: f64 = 50.0;
const FILES_WARNING_COUNT: f64 = 20.0;
const LOOP_THRESHOLD: usize = 5;
const STALE_MS: f64 = 60_000.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Warning {
    pub severity: u8,
    pub kind: &'static str,
    pub dedupe_key: Option<&'static str>,
    pub message: String,
}

pub fn is_enabled_env(value: Option<&str>, default: bool) -> bool {
    let Some(value) = value.map(js_trim).filter(|v| !v.is_empty()) else {
        return default;
    };
    match value.to_lowercase().as_str() {
        "0" | "false" | "no" | "off" | "disabled" => false,
        "1" | "true" | "yes" | "on" | "enabled" => true,
        _ => default,
    }
}

pub fn cost_warnings_enabled(env: &Env) -> bool {
    is_enabled_env(
        env.get("ECC_CONTEXT_MONITOR_COST_WARNINGS")
            .map(String::as_str),
        true,
    )
}

fn field_text(entry: &Json, key: &str) -> String {
    entry
        .get(key)
        .map_or_else(|| "undefined".to_string(), Json::to_js_string)
}

pub fn detect_loop(recent_tools: Option<&Json>) -> Option<(String, usize)> {
    let Some(Json::Arr(entries)) = recent_tools else {
        return None;
    };
    if entries.len() < LOOP_THRESHOLD {
        return None;
    }
    let mut counts: Vec<(String, usize)> = Vec::new();
    for entry in entries {
        let key = format!(
            "{}:{}",
            field_text(entry, "tool"),
            field_text(entry, "hash")
        );
        match counts.iter_mut().find(|(k, _)| *k == key) {
            Some((_, count)) => *count += 1,
            None => counts.push((key, 1)),
        }
    }
    counts
        .into_iter()
        .find(|(_, count)| *count >= LOOP_THRESHOLD)
        .map(|(key, count)| (key.split(':').next().unwrap_or_default().to_string(), count))
}

fn present(value: Option<&Json>) -> Option<&Json> {
    value.filter(|v| !matches!(v, Json::Null))
}

fn falsy_zero(value: Option<&Json>) -> Json {
    value
        .filter(|v| v.truthy())
        .cloned()
        .unwrap_or(Json::Num(0.0))
}

pub fn evaluate_conditions(
    bridge: &Json,
    cost_warnings: bool,
    gate_active: bool,
) -> Option<Vec<Warning>> {
    let mut warnings = Vec::new();
    if let Some(remaining) = present(bridge.get("context_remaining_pct")).filter(|_| !gate_active) {
        let pct = remaining.to_number();
        let text = remaining.to_js_string();
        if pct <= CONTEXT_CRITICAL_PCT {
            warnings.push(Warning {
                severity: 3,
                kind: "context",
                dedupe_key: Some("context:critical"),
                message: format!(
                    "CONTEXT CRITICAL: {text}% remaining. Context nearly exhausted. Inform the user that context is low and ask how they want to proceed. Do NOT autonomously save state or write handoff files unless the user asks."
                ),
            });
        } else if pct <= CONTEXT_WARNING_PCT {
            warnings.push(Warning {
                severity: 2,
                kind: "context",
                dedupe_key: Some("context:warning"),
                message: format!(
                    "CONTEXT WARNING: {text}% remaining. Be aware that context is getting limited. Avoid starting new complex work."
                ),
            });
        }
    }
    if cost_warnings {
        let cost = falsy_zero(bridge.get("total_cost_usd"));
        let amount = cost.to_number();
        let fixed = || match &cost {
            Json::Num(n) => Some(js_to_fixed(*n, 2)),
            _ => None,
        };
        if amount > COST_CRITICAL_USD {
            warnings.push(Warning {
                severity: 3,
                kind: "cost",
                dedupe_key: Some("cost:critical"),
                message: format!(
                    "COST CRITICAL: session total ~${} (over $50). Informational only \u{2014} not an instruction to stop.",
                    fixed()?
                ),
            });
        } else if amount > COST_WARNING_USD {
            warnings.push(Warning {
                severity: 2,
                kind: "cost",
                dedupe_key: Some("cost:warning"),
                message: format!(
                    "COST WARNING: session total ~${} (over $10). Informational only.",
                    fixed()?
                ),
            });
        } else if amount > COST_NOTICE_USD {
            warnings.push(Warning {
                severity: 1,
                kind: "cost",
                dedupe_key: Some("cost:notice"),
                message: format!(
                    "COST NOTICE: session total ~${}. Informational only.",
                    fixed()?
                ),
            });
        }
    }
    let file_count = falsy_zero(bridge.get("files_modified_count"));
    if file_count.to_number() > FILES_WARNING_COUNT {
        warnings.push(Warning {
            severity: 2,
            kind: "scope",
            dedupe_key: Some("scope"),
            message: format!(
                "SCOPE WARNING: {} files modified this session. Consider whether changes are too scattered.",
                file_count.to_js_string()
            ),
        });
    }
    if let Some(Json::Arr(entries)) = bridge.get("recent_tools") {
        if entries.len() >= LOOP_THRESHOLD && entries.iter().any(|e| matches!(e, Json::Null)) {
            return None;
        }
    }
    if let Some((tool, count)) = detect_loop(bridge.get("recent_tools")) {
        warnings.push(Warning {
            severity: 2,
            kind: "loop",
            dedupe_key: None,
            message: format!(
                "LOOP WARNING: Tool '{tool}' called {count} times with same parameters in last 5 calls. This may indicate a stuck loop."
            ),
        });
    }
    warnings.sort_by_key(|w| std::cmp::Reverse(w.severity));
    Some(warnings)
}

pub fn severity_label(severity: u8) -> &'static str {
    match severity {
        3.. => "critical",
        2 => "warning",
        _ => "notice",
    }
}

fn warn_path(session_id: &str, env: &Env) -> PathBuf {
    node_tmpdir(env).join(format!("ecc-ctx-warn-{session_id}.json"))
}

fn default_warn_state() -> Json {
    Json::Obj(vec![
        ("callsSinceWarn".to_string(), Json::Num(0.0)),
        ("lastSeverity".to_string(), Json::Null),
        ("lastKey".to_string(), Json::Null),
    ])
}

fn read_warn_state(session_id: &str, env: &Env) -> Option<Json> {
    let state = read_json(&warn_path(session_id, env)).unwrap_or_else(default_warn_state);
    (!matches!(state, Json::Null)).then_some(state)
}

fn write_warn_state(session_id: &str, state: &Json, env: &Env) -> Option<()> {
    write_json_atomic(&warn_path(session_id, env), state).ok()
}

fn evaluate(raw: &str, env: &Env) -> Option<String> {
    let input = parse_hook_input(raw)?;
    if matches!(input, Json::Null) {
        return None;
    }
    let session_id = resolve_session_id(&input, env)?;
    let mut bridge = read_bridge(&session_id, env).filter(Json::truthy)?;
    let now = now_ms();
    let mut remaining = bridge.get("context_remaining_pct").cloned();
    if let Some((observed, observed_at)) = read_context_observation(&session_id, env) {
        let age = now - observed_at;
        remaining = Some(if (0.0..=STALE_MS).contains(&age) {
            Json::Num(observed)
        } else {
            Json::Null
        });
    } else if bridge
        .get("last_timestamp")
        .and_then(|t| date_parse(&t.to_js_string()))
        .is_some_and(|t| t < now - STALE_MS)
    {
        remaining = Some(Json::Null);
    }
    if !matches!(bridge, Json::Obj(_)) {
        bridge = Json::Obj(Vec::new());
    }
    bridge.set("context_remaining_pct", remaining.unwrap_or(Json::Null));
    let transcript_path = input
        .get("transcript_path")
        .and_then(Json::as_str)
        .unwrap_or_default();
    let warning_possible = present(bridge.get("context_remaining_pct"))
        .is_some_and(|r| r.to_number() <= CONTEXT_WARNING_PCT);
    let gate_active = warning_possible && gate_owns_transcript(transcript_path, env);
    let warnings = evaluate_conditions(&bridge, cost_warnings_enabled(env), gate_active)?;
    if warnings.is_empty() {
        let prior = read_warn_state(&session_id, env)?;
        if prior.get("lastKey").is_some_and(Json::truthy)
            || prior.get("lastMessage").is_some_and(Json::truthy)
        {
            write_warn_state(&session_id, &default_warn_state(), env)?;
        }
        return None;
    }
    let top = &warnings[..warnings.len().min(2)];
    let message = top
        .iter()
        .map(|w| w.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let dedupe_key = top
        .iter()
        .map(|w| w.dedupe_key.unwrap_or(w.message.as_str()))
        .collect::<Vec<_>>()
        .join("\n");
    let warn_state = read_warn_state(&session_id, env)?;
    let top_severity = severity_label(warnings[0].severity);
    let escalated = top_severity == "critical"
        && warn_state.get("lastSeverity").and_then(Json::as_str) != Some("critical");
    let same_key = warn_state.get("lastKey").and_then(Json::as_str) == Some(dedupe_key.as_str());
    if same_key && !escalated {
        return None;
    }
    let mut next = match warn_state {
        Json::Obj(_) => warn_state,
        _ => Json::Obj(Vec::new()),
    };
    next.set("lastSeverity", Json::Str(top_severity.to_string()));
    next.set("lastKey", Json::Str(dedupe_key));
    write_warn_state(&session_id, &next, env)?;
    Some(
        Json::Obj(vec![(
            "hookSpecificOutput".to_string(),
            Json::Obj(vec![
                (
                    "hookEventName".to_string(),
                    Json::Str("PostToolUse".to_string()),
                ),
                ("additionalContext".to_string(), Json::Str(message)),
            ]),
        )])
        .stringify(),
    )
}

pub fn run_raw(raw: &str, env: &Env) -> String {
    evaluate(raw, env).unwrap_or_else(|| raw.to_string())
}

pub fn run(ctx: &HookCtx) -> HookResult {
    HookResult::Text(run_raw(ctx.raw, ctx.env))
}
