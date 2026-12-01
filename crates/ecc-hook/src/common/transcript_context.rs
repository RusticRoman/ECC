use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::common::js::{is_safe_integer, js_parse_int, js_trim, string_to_number, Json};
use crate::Env;

pub const DEFAULT_TRANSCRIPT_TAIL_BYTES: u64 = 256 * 1024;
pub const STANDARD_CONTEXT_WINDOW_TOKENS: f64 = 200_000.0;
pub const LARGE_CONTEXT_WINDOW_TOKENS: f64 = 1_000_000.0;
const DEFAULT_CONTEXT_THRESHOLD_STANDARD: f64 = 160_000.0;
const DEFAULT_CONTEXT_THRESHOLD_LARGE: f64 = 250_000.0;
const DEFAULT_CONTEXT_INTERVAL_TOKENS: i64 = 60_000;
const MAX_TOKEN_SETTING: i64 = 10_000_000;
const LARGE_WINDOW_MODEL_MARKER: &str = "[1m]";
const KNOWN_LARGE_WINDOW_FAMILIES: [&str; 3] =
    ["claude-opus-5", "claude-fable-5", "claude-mythos-5"];

pub struct ContextUsage {
    pub tokens: f64,
    pub model: String,
}

pub struct ContextWindow {
    pub window_tokens: f64,
    pub inferred: bool,
}

pub struct FileTail {
    pub text: String,
    pub truncated: bool,
    pub byte_length: u64,
}

pub fn read_file_tail(path: &Path, tail_bytes: u64) -> Option<FileTail> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let start = size.saturating_sub(tail_bytes);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buffer = Vec::with_capacity(usize::try_from(size - start).unwrap_or(0));
    file.take(size - start).read_to_end(&mut buffer).ok()?;
    Some(FileTail {
        text: String::from_utf8_lossy(&buffer).into_owned(),
        truncated: start > 0,
        byte_length: buffer.len() as u64,
    })
}

fn is_known_family_match(model: &str, family: &str) -> bool {
    let Some(start) = model.find(family) else {
        return false;
    };
    let rest = &model.as_bytes()[start + family.len()..];
    let alnum_next = rest.first().is_some_and(u8::is_ascii_alphanumeric);
    let dash_letter =
        rest.first() == Some(&b'-') && rest.get(1).is_some_and(u8::is_ascii_alphabetic);
    !alnum_next && !dash_letter
}

fn finite_field(usage: &Json, key: &str) -> f64 {
    match usage.get(key).and_then(Json::as_num) {
        Some(n) if n.is_finite() => n,
        _ => 0.0,
    }
}

fn extract_usage_tokens(record: &Json) -> f64 {
    let Some(usage @ Json::Obj(_)) = record.get("message").and_then(|m| m.get("usage")) else {
        return 0.0;
    };
    let total = finite_field(usage, "input_tokens")
        + finite_field(usage, "cache_read_input_tokens")
        + finite_field(usage, "cache_creation_input_tokens");
    if total > 0.0 {
        total
    } else {
        0.0
    }
}

pub fn read_latest_context_tokens(transcript_path: &str) -> Option<ContextUsage> {
    if transcript_path.is_empty() {
        return None;
    }
    let tail_bytes = DEFAULT_TRANSCRIPT_TAIL_BYTES;
    let tail = read_file_tail(Path::new(transcript_path), tail_bytes + 1)?;
    let lines: Vec<&str> = tail.text.split('\n').collect();
    let first_line = usize::from(tail.truncated || tail.byte_length > tail_bytes);
    for line in lines.iter().skip(first_line).rev() {
        let line = js_trim(line);
        if line.is_empty() {
            continue;
        }
        let Some(record) = Json::parse(line) else {
            continue;
        };
        let tokens = extract_usage_tokens(&record);
        if tokens > 0.0 {
            let model = record
                .get("message")
                .and_then(|m| m.get("model"))
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string();
            return Some(ContextUsage { tokens, model });
        }
    }
    None
}

fn env_number(env: &Env, key: &str) -> f64 {
    string_to_number(env.get(key).map(String::as_str).unwrap_or(""))
}

pub fn resolve_context_window(tokens: f64, model: &str, env: &Env) -> ContextWindow {
    let explicit = env_number(env, "ECC_CONTEXT_WINDOW_TOKENS");
    if is_safe_integer(explicit) && explicit > 0.0 {
        return ContextWindow {
            window_tokens: explicit,
            inferred: false,
        };
    }
    if model.contains(LARGE_WINDOW_MODEL_MARKER)
        || KNOWN_LARGE_WINDOW_FAMILIES
            .iter()
            .any(|family| is_known_family_match(model, family))
    {
        return ContextWindow {
            window_tokens: LARGE_CONTEXT_WINDOW_TOKENS,
            inferred: false,
        };
    }
    if tokens.is_finite() && tokens > STANDARD_CONTEXT_WINDOW_TOKENS {
        return ContextWindow {
            window_tokens: LARGE_CONTEXT_WINDOW_TOKENS,
            inferred: true,
        };
    }
    let auto_compact = env_number(env, "CLAUDE_CODE_AUTO_COMPACT_WINDOW");
    if is_safe_integer(auto_compact) && auto_compact > 0.0 {
        return ContextWindow {
            window_tokens: auto_compact,
            inferred: false,
        };
    }
    ContextWindow {
        window_tokens: STANDARD_CONTEXT_WINDOW_TOKENS,
        inferred: true,
    }
}

pub fn resolve_context_threshold(env: &Env, window_tokens: f64) -> f64 {
    if let Some(raw) = env
        .get("COMPACT_CONTEXT_THRESHOLD")
        .filter(|v| !v.is_empty())
    {
        match js_parse_int(raw) {
            Some(0) => return 0.0,
            Some(n) if n > 0 && n <= MAX_TOKEN_SETTING => return n as f64,
            _ => {}
        }
    }
    let default = if window_tokens >= LARGE_CONTEXT_WINDOW_TOKENS {
        DEFAULT_CONTEXT_THRESHOLD_LARGE
    } else {
        DEFAULT_CONTEXT_THRESHOLD_STANDARD
    };
    let native_budget = env
        .get("CLAUDE_CODE_AUTO_COMPACT_WINDOW")
        .map_or(f64::NAN, |v| string_to_number(v));
    if !is_safe_integer(native_budget) || native_budget <= 0.0 {
        return default;
    }
    let native = (native_budget
        * (DEFAULT_CONTEXT_THRESHOLD_STANDARD / STANDARD_CONTEXT_WINDOW_TOKENS))
        .floor()
        .max(1.0);
    default.min(native)
}

pub fn resolve_context_interval(env: &Env) -> i64 {
    match env
        .get("COMPACT_CONTEXT_INTERVAL")
        .and_then(|v| js_parse_int(v))
    {
        Some(n) if n > 0 && n <= MAX_TOKEN_SETTING => n,
        _ => DEFAULT_CONTEXT_INTERVAL_TOKENS,
    }
}

pub fn compute_context_bucket(tokens: f64, threshold: f64, interval: i64) -> i64 {
    if !tokens.is_finite() || threshold <= 0.0 || tokens < threshold {
        return -1;
    }
    ((tokens - threshold) / interval as f64).floor() as i64
}

pub fn format_window_label(window_tokens: f64) -> String {
    if window_tokens >= LARGE_CONTEXT_WINDOW_TOKENS {
        "1M".to_string()
    } else {
        format!(
            "{}k",
            crate::common::js::js_number(crate::common::js::js_round(window_tokens / 1000.0))
        )
    }
}
