use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;

use crate::common::js::js_trim;
use crate::common::transcript::{read_latest_context_tokens, resolve_context_window};
use crate::flags::is_hook_enabled;
use crate::output::write_stderr;
use crate::Env;

pub const DEFAULT_GATE_PCT: u32 = 90;
pub const DEFAULT_EMERGENCY_PCT: u32 = 96;
pub const DEFAULT_GATE_MODE: &str = "advisory";
pub const GATE_HOOK_ID: &str = "user-prompt:context-gate";
pub const GATE_HOOK_PROFILES: &str = "standard,strict";

static WARNED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn warn_once(name: &str, message: String) {
    let mut guard = WARNED.lock().unwrap_or_else(|e| e.into_inner());
    if guard
        .get_or_insert_with(HashSet::new)
        .insert(name.to_string())
    {
        write_stderr(&message);
    }
}

pub fn resolve_gate_mode(env: &Env) -> String {
    let Some(raw) = env.get("ECC_CONTEXT_GATE_MODE") else {
        return DEFAULT_GATE_MODE.to_string();
    };
    let mode = js_trim(raw).to_lowercase();
    match mode.as_str() {
        "" => DEFAULT_GATE_MODE.to_string(),
        "advisory" | "enforce" | "off" => mode,
        _ => {
            warn_once(
                "ECC_CONTEXT_GATE_MODE",
                format!(
                    "[context-gate] ignoring invalid ECC_CONTEXT_GATE_MODE=\"{raw}\" (expected advisory, enforce, or off); using default {DEFAULT_GATE_MODE}.\n"
                ),
            );
            DEFAULT_GATE_MODE.to_string()
        }
    }
}

pub fn resolve_pct(env: &Env, name: &str, fallback: u32) -> u32 {
    let Some(raw) = env.get(name).filter(|v| !v.is_empty()) else {
        return fallback;
    };
    let text = js_trim(raw);
    if text.is_empty() {
        return fallback;
    }
    let canonical =
        text.bytes().all(|b| b.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    if canonical {
        if text == "0" {
            return 0;
        }
        if let Ok(parsed @ 1..=100) = text.parse::<u32>() {
            return parsed;
        }
    }
    warn_once(
        name,
        format!(
            "[context-gate] ignoring invalid {name}=\"{raw}\" (expected a whole integer 0-100); using default {fallback}.\n"
        ),
    );
    fallback
}

pub fn resolve_gate_pct(env: &Env) -> u32 {
    resolve_pct(env, "ECC_CONTEXT_GATE_PCT", DEFAULT_GATE_PCT)
}

pub fn is_gate_enabled(env: &Env) -> bool {
    resolve_gate_mode(env) == "enforce"
        && resolve_gate_pct(env) != 0
        && is_hook_enabled(GATE_HOOK_ID, Some(GATE_HOOK_PROFILES), env)
}

pub fn is_gate_active(tokens: f64, window_tokens: f64, env: &Env) -> bool {
    if !tokens.is_finite() || !window_tokens.is_finite() || window_tokens <= 0.0 {
        return false;
    }
    if !is_gate_enabled(env) {
        return false;
    }
    (tokens / window_tokens * 100.0).floor() >= f64::from(resolve_gate_pct(env))
}

pub fn gate_owns_transcript(transcript_path: &str, env: &Env) -> bool {
    let Some(usage) = read_latest_context_tokens(Path::new(transcript_path)) else {
        return false;
    };
    let window = resolve_context_window(usage.tokens, &usage.model, env);
    is_gate_active(usage.tokens, window.window_tokens, env)
}
