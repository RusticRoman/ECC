use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::common::js::{sha256_hex, utf16_len};
use crate::common::time::{iso_from_ms, now_ms};

pub const METRICS_SCHEMA_VERSION: u64 = 1;
pub const METRICS_FILE_NAME: &str = "metrics.jsonl";
pub const METRICS_MAX_BYTES: u64 = 1024 * 1024;
const SESSION_DIGEST_LENGTH: usize = 12;
const CODE_MAX_LENGTH: usize = 48;

pub const DECISIONS: [&str; 13] = [
    "deny",
    "credit",
    "sibling",
    "cap",
    "trivial",
    "pass-checked",
    "pass-exempt",
    "pass-subagent",
    "routine-deny",
    "routine-readonly",
    "destructive-deny",
    "batch-deny",
    "pass",
];
const TOOLS: [&str; 6] = [
    "Edit",
    "Write",
    "MultiEdit",
    "NotebookEdit",
    "Bash",
    "PowerShell",
];

#[derive(Clone, Copy, Debug, Default)]
pub struct MetricsInput<'a> {
    pub session_key: Option<&'a str>,
    pub tool: &'a str,
    pub cls: Option<&'a str>,
    pub decision: &'a str,
    pub reason: Option<&'a str>,
    pub questions: Option<&'a [&'a str]>,
    pub sensitive: bool,
    pub profile: Option<&'a Value>,
    pub now: Option<i64>,
}

fn is_code_word(word: &str) -> bool {
    let mut chars = word.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub fn is_code(value: &str) -> bool {
    if utf16_len(value) > CODE_MAX_LENGTH {
        return false;
    }
    match value.split_once(':') {
        Some((head, tail)) => is_code_word(head) && is_code_word(tail),
        None => is_code_word(value),
    }
}

fn code_or_null(value: Option<&str>) -> Value {
    value
        .filter(|v| is_code(v))
        .map_or(Value::Null, Value::from)
}

fn value_is_code(value: &Value) -> bool {
    value.as_str().is_some_and(is_code)
}

pub fn session_digest(session_key: Option<&str>) -> String {
    let mut hex = sha256_hex(session_key.unwrap_or(""));
    hex.truncate(SESSION_DIGEST_LENGTH);
    hex
}

fn profile_fields(profile: Option<&Value>) -> Value {
    let Some(profile) = profile.filter(|p| p.is_object() || p.is_array()) else {
        return Value::Null;
    };
    let flag = |key: &str| profile.get(key) == Some(&Value::Bool(true));
    json!({
        "known": flag("known"),
        "language": code_or_null(profile.get("language").and_then(Value::as_str)),
        "touchesPublicSurface": flag("touchesPublicSurface"),
        "touchesData": flag("touchesData"),
        "trivial": flag("trivial"),
    })
}

pub fn metrics_event(input: &MetricsInput) -> Option<Value> {
    if !DECISIONS.contains(&input.decision) || !TOOLS.contains(&input.tool) {
        return None;
    }
    let now = input.now.unwrap_or_else(|| now_ms() as i64);
    let questions = input.questions.map_or(Value::Null, |qs| {
        Value::Array(
            qs.iter()
                .filter(|q| is_code(q))
                .map(|q| Value::from(*q))
                .collect(),
        )
    });
    Some(json!({
        "v": METRICS_SCHEMA_VERSION,
        "ts": iso_from_ms(now),
        "session": session_digest(input.session_key),
        "tool": input.tool,
        "class": code_or_null(input.cls),
        "decision": input.decision,
        "reason": code_or_null(input.reason),
        "questions": questions,
        "sensitive": input.sensitive,
        "profile": profile_fields(input.profile),
    }))
}

fn is_session(value: &str) -> bool {
    value.len() == SESSION_DIGEST_LENGTH
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn null_or(value: Option<&Value>, check: impl Fn(&Value) -> bool) -> bool {
    match value {
        Some(Value::Null) => true,
        Some(v) => check(v),
        None => false,
    }
}

pub fn is_metrics_event(value: &Value) -> bool {
    let Some(map): Option<&Map<String, Value>> = value.as_object() else {
        return false;
    };
    if map.get("v").and_then(Value::as_f64) != Some(METRICS_SCHEMA_VERSION as f64) {
        return false;
    }
    if !map.get("ts").is_some_and(Value::is_string) {
        return false;
    }
    if !map
        .get("session")
        .and_then(Value::as_str)
        .is_some_and(is_session)
    {
        return false;
    }
    let listed = |key: &str, list: &[&str]| {
        map.get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| list.contains(&s))
    };
    if !listed("tool", &TOOLS) || !listed("decision", &DECISIONS) {
        return false;
    }
    if !null_or(map.get("class"), value_is_code) || !null_or(map.get("reason"), value_is_code) {
        return false;
    }
    let questions_ok = |v: &Value| v.as_array().is_some_and(|qs| qs.iter().all(value_is_code));
    if !null_or(map.get("questions"), questions_ok) {
        return false;
    }
    map.get("sensitive").is_some_and(Value::is_boolean)
}

pub fn append_metrics(dir: &Path, events: &[Option<Value>]) -> bool {
    let lines: String = events
        .iter()
        .flatten()
        .map(|event| format!("{event}\n"))
        .collect();
    if lines.is_empty() {
        return false;
    }
    let file = dir.join(METRICS_FILE_NAME);
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let size = match fs::symlink_metadata(&file) {
        Ok(meta) if !meta.is_file() => return false,
        Ok(meta) => meta.len(),
        Err(_) => 0,
    };
    if size > 0 && size + lines.len() as u64 > METRICS_MAX_BYTES {
        let mut rotated = file.clone().into_os_string();
        rotated.push(".1");
        if fs::rename(&file, rotated).is_err() {
            return false;
        }
    }
    let Ok(mut handle) = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&file)
    else {
        return false;
    };
    if !handle.metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    handle.write_all(lines.as_bytes()).is_ok()
}
