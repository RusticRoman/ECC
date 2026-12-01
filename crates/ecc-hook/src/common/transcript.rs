use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::Value;

use crate::common::js::{js_number, js_trim, string_to_number};
use crate::hooks::session_common::is_safe_integer;
use crate::Env;

const TAIL_BYTES: u64 = 256 * 1024;
const STANDARD_CONTEXT_WINDOW_TOKENS: f64 = 200_000.0;
const LARGE_CONTEXT_WINDOW_TOKENS: f64 = 1_000_000.0;
const KNOWN_LARGE_MODEL_FAMILIES: [&str; 3] =
    ["claude-opus-5", "claude-fable-5", "claude-mythos-5"];

fn usage_tokens(record: &Value) -> f64 {
    let Some(usage @ Value::Object(_)) = record.get("message").and_then(|m| m.get("usage")) else {
        return 0.0;
    };
    let total: f64 = [
        "input_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ]
    .iter()
    .filter_map(|k| usage.get(*k).and_then(Value::as_f64))
    .filter(|v| v.is_finite())
    .sum();
    if total > 0.0 {
        total
    } else {
        0.0
    }
}

pub fn read_latest_context_tokens(transcript: &Path) -> Option<(f64, String)> {
    let mut file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(transcript)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let size = meta.len();
    let read_len = size.min(TAIL_BYTES + 1);
    file.seek(SeekFrom::Start(size - read_len)).ok()?;
    let mut buffer = Vec::with_capacity(read_len as usize);
    file.take(read_len).read_to_end(&mut buffer).ok()?;
    let text = String::from_utf8_lossy(&buffer);
    let lines: Vec<&str> = text.split('\n').collect();
    let first = usize::from(size > TAIL_BYTES || buffer.len() as u64 > TAIL_BYTES);
    for line in lines.iter().skip(first).rev() {
        let line = js_trim(line);
        if line.is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let tokens = usage_tokens(&record);
        if tokens > 0.0 {
            let model = record
                .get("message")
                .and_then(|m| m.get("model"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            return Some((tokens, model));
        }
    }
    None
}

fn known_family_match(model: &str, family: &str) -> bool {
    let Some(start) = model.find(family) else {
        return false;
    };
    let rest = &model[start + family.len()..];
    let mut chars = rest.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => false,
        Some('-') => !chars.next().is_some_and(|c| c.is_ascii_alphabetic()),
        _ => true,
    }
}

pub fn positive_safe_int(env: &Env, key: &str) -> Option<f64> {
    let value = string_to_number(env.get(key).map_or("", String::as_str));
    (is_safe_integer(value) && value > 0.0).then_some(value)
}

pub fn resolve_context_window(tokens: f64, model: &str, env: &Env) -> (f64, bool) {
    if let Some(window) = positive_safe_int(env, "ECC_CONTEXT_WINDOW_TOKENS") {
        return (window, false);
    }
    if model.contains("[1m]")
        || KNOWN_LARGE_MODEL_FAMILIES
            .iter()
            .any(|family| known_family_match(model, family))
    {
        return (LARGE_CONTEXT_WINDOW_TOKENS, false);
    }
    if tokens.is_finite() && tokens > STANDARD_CONTEXT_WINDOW_TOKENS {
        return (LARGE_CONTEXT_WINDOW_TOKENS, true);
    }
    if let Some(window) = positive_safe_int(env, "CLAUDE_CODE_AUTO_COMPACT_WINDOW") {
        return (window, false);
    }
    (STANDARD_CONTEXT_WINDOW_TOKENS, true)
}

pub fn format_window_label(window: f64) -> String {
    if window >= LARGE_CONTEXT_WINDOW_TOKENS {
        "1M".to_string()
    } else {
        format!("{}k", js_number((window / 1000.0 + 0.5).floor()))
    }
}
