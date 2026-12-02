use std::io::{self, Write};

use serde_json::Value;

use crate::flags::js_string;

pub fn is_raw_passthrough(raw: &[u8], stdout: &[u8]) -> bool {
    !raw.is_empty()
        && !stdout.is_empty()
        && stdout.len() <= raw.len()
        && raw[..stdout.len()] == *stdout
}

pub fn write_stdout(bytes: &[u8]) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(bytes);
    let _ = out.flush();
}

pub fn write_stderr(text: &str) {
    if !text.is_empty() {
        let _ = io::stderr().write_all(text.as_bytes());
    }
}

pub fn write_stderr_line(text: &str) {
    if text.is_empty() {
        return;
    }
    if text.ends_with('\n') {
        write_stderr(text);
    } else {
        write_stderr(&format!("{text}\n"));
    }
}

pub fn bootstrap_passthrough(raw: &[u8], stdout: &[u8], status: Option<i32>) {
    if !stdout.is_empty() {
        if is_raw_passthrough(raw, stdout) {
            write_stderr("[Hook] bootstrap: hook returned raw input as stdout; emitting empty to avoid transcript bloat\n");
            return;
        }
        write_stdout(stdout);
        return;
    }
    if status.is_none_or(|s| s == 0) {
        write_stderr("[Hook] bootstrap: hook produced no output; emitting empty stdout\n");
    }
}

pub fn js_or_empty(value: &Value) -> String {
    if crate::flags::js_truthy(value) {
        js_string(value).unwrap_or_default()
    } else {
        String::new()
    }
}

pub fn normalize_additional_context(value: &Value) -> String {
    match value {
        Value::Array(items) => items
            .iter()
            .map(|item| js_or_empty(item).trim().to_string())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        other => js_or_empty(other).trim().to_string(),
    }
}

pub fn build_pretooluse_additional_context(value: &Value) -> String {
    let text = normalize_additional_context(value);
    if text.is_empty() {
        return String::new();
    }
    format!(
        "{{\"hookSpecificOutput\":{{\"hookEventName\":\"PreToolUse\",\"additionalContext\":{}}}}}",
        serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".to_string())
    )
}
