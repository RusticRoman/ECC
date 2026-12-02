use std::sync::LazyLock;

use regex::Regex;

use crate::common::js::{is_js_space, js_trim, sha256_hex, Json};
use crate::Env;

const WINDOWS_RESERVED_SESSION_IDS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

static UNSAFE_ID_CHARS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-zA-Z0-9_-]+").unwrap());
static DASH_RUNS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-{2,}").unwrap());
static PUNCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{P}").unwrap());

pub fn sanitize_session_id(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let has_non_ascii = raw.chars().any(|c| c as u32 > 0x7f);
    let normalized = raw.trim_start_matches('.');
    let replaced = UNSAFE_ID_CHARS.replace_all(normalized, "-");
    let collapsed = DASH_RUNS.replace_all(&replaced, "-");
    let sanitized = collapsed.trim_matches('-');
    if !sanitized.is_empty() {
        let reserved = WINDOWS_RESERVED_SESSION_IDS.contains(&sanitized.to_uppercase().as_str());
        if !reserved && !has_non_ascii {
            return Some(sanitized.to_string());
        }
        return Some(format!("{sanitized}-{}", &sha256_hex(normalized)[..6]));
    }
    if PUNCT.replace_all(normalized, "").chars().all(is_js_space) {
        return None;
    }
    Some(sha256_hex(normalized)[..8].to_string())
}

pub fn hook_session_id(raw: &str, env: &Env) -> String {
    let parsed = Json::parse(raw);
    let from_input = match &parsed {
        Some(input @ Json::Obj(_)) => input.get("session_id").and_then(Json::as_str),
        _ => None,
    };
    let id = [
        from_input,
        env.get("ECC_SESSION_ID").map(String::as_str),
        env.get("CLAUDE_SESSION_ID").map(String::as_str),
    ]
    .into_iter()
    .flatten()
    .find(|value| !js_trim(value).is_empty())
    .unwrap_or_default()
    .to_string();
    id
}
