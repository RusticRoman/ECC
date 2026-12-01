use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;

use crate::common::context_gate::{gate_owns_transcript, is_gate_active};
use crate::common::fs::node_tmpdir;
use crate::common::js::{js_number, js_parse_int, js_round, js_trim, quote, JsError, Json};
use crate::common::time::{mtime_ms, now_ms};
use crate::common::transcript::{
    compute_context_bucket, format_window_label, read_latest_context_tokens,
    resolve_context_interval, resolve_context_threshold, resolve_context_window,
};
use crate::hooks::session_common::write_file;
use crate::output::write_stderr_line;
use crate::{Env, HookCtx, HookResult};

const COUNTER_FILE_PREFIX: &str = "claude-tool-count-";
const CONTEXT_BUCKET_FILE_PREFIX: &str = "claude-context-bucket-";
const DEFAULT_TTL_DAYS: i64 = 14;
const DAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

fn retention_days(env: &Env) -> i64 {
    match env.get("COMPACT_STATE_TTL_DAYS").filter(|v| !v.is_empty()) {
        None => DEFAULT_TTL_DAYS,
        Some(raw) => js_parse_int(raw)
            .filter(|n| *n > 0)
            .unwrap_or(DEFAULT_TTL_DAYS),
    }
}

fn cleanup_old_counters(temp_dir: &Path, days: i64, current: &[&str]) {
    let entries = match fs::read_dir(temp_dir) {
        Ok(entries) => entries,
        Err(e) => {
            write_stderr_line(&format!(
                "[StrategicCompact] Skipping counter sweep; readdir failed: {}",
                JsError::io(&e, "scandir", temp_dir).message
            ));
            return;
        }
    };
    let cutoff = now_ms() - days as f64 * DAY_MS;
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if ![COUNTER_FILE_PREFIX, CONTEXT_BUCKET_FILE_PREFIX]
            .iter()
            .any(|prefix| name.starts_with(prefix))
            || current.contains(&name.as_str())
        {
            continue;
        }
        let full = temp_dir.join(&name);
        let Ok(meta) = fs::metadata(&full) else {
            continue;
        };
        if mtime_ms(&meta) >= cutoff {
            continue;
        }
        if let Err(e) = fs::remove_file(&full) {
            if e.kind() != io::ErrorKind::NotFound {
                write_stderr_line(&format!(
                    "[StrategicCompact] Warning: failed to prune stale counter {}: {}",
                    full.display(),
                    JsError::io(&e, "rm", &full).message
                ));
            }
        }
    }
}

fn next_count(text: &str) -> i64 {
    match js_parse_int(text) {
        Some(n) if n > 0 && n <= 1_000_000 => n + 1,
        _ => 1,
    }
}

fn increment_tool_call_count(counter_file: &Path) -> Result<i64, String> {
    let mut count = 1;
    let mut attempt = || -> io::Result<()> {
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(counter_file)?;
        let mut buf = [0u8; 64];
        let read = file.read_at(&mut buf, 0)?;
        if read > 0 {
            count = next_count(&String::from_utf8_lossy(&buf[..read]));
        }
        file.set_len(0)?;
        file.write_all(count.to_string().as_bytes())
    };
    if attempt().is_err() {
        write_file(counter_file, &count.to_string())?;
    }
    Ok(count)
}

fn read_last_context_bucket(bucket_file: &Path) -> i64 {
    fs::read_to_string(bucket_file)
        .ok()
        .and_then(|text| js_parse_int(js_trim(&text)))
        .filter(|n| (0..=1_000_000).contains(n))
        .unwrap_or(-1)
}

fn build_context_suggestion(
    transcript_path: &str,
    bucket_file: &Path,
    env: &Env,
) -> Option<String> {
    let usage = read_latest_context_tokens(Path::new(transcript_path))?;
    let window = resolve_context_window(usage.tokens, &usage.model, env);
    if is_gate_active(usage.tokens, window.window_tokens, env) {
        return None;
    }
    let threshold = resolve_context_threshold(env, window.window_tokens);
    if threshold <= 0.0 {
        return None;
    }
    let bucket = compute_context_bucket(usage.tokens, threshold, resolve_context_interval(env));
    if bucket < 0 || bucket <= read_last_context_bucket(bucket_file) {
        return None;
    }
    if let Err(message) = write_file(bucket_file, &bucket.to_string()) {
        write_stderr_line(&format!(
            "[StrategicCompact] Context signal skipped: {message}"
        ));
        return None;
    }
    let scale = if window.inferred {
        String::new()
    } else {
        format!(
            " ({}% of {} window)",
            js_number(js_round(usage.tokens / window.window_tokens * 100.0)),
            format_window_label(window.window_tokens)
        )
    };
    Some(format!(
        "[StrategicCompact] Context ~{}k tokens{scale} - consider /compact at the next logical boundary",
        js_number(js_round(usage.tokens / 1000.0))
    ))
}

fn session_id(input: Option<&Json>, env: &Env) -> String {
    let raw = input
        .and_then(|i| i.get("session_id"))
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            env.get("CLAUDE_SESSION_ID")
                .filter(|s| !s.is_empty())
                .cloned()
        })
        .unwrap_or_else(|| "default".to_string());
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let env = ctx.env;
    let input = Json::parse(ctx.raw);
    let sid = session_id(input.as_ref(), env);
    let transcript_path = input
        .as_ref()
        .and_then(|i| i.get("transcript_path"))
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string();

    let temp_dir = node_tmpdir(env);
    let counter_name = format!("{COUNTER_FILE_PREFIX}{sid}");
    let bucket_name = format!("{CONTEXT_BUCKET_FILE_PREFIX}{sid}");
    let counter_file = temp_dir.join(&counter_name);
    let bucket_file = temp_dir.join(&bucket_name);

    cleanup_old_counters(
        &temp_dir,
        retention_days(env),
        &[&counter_name, &bucket_name],
    );

    let threshold = js_parse_int(
        env.get("COMPACT_THRESHOLD")
            .filter(|v| !v.is_empty())
            .map_or("50", String::as_str),
    )
    .filter(|n| *n > 0 && *n <= 10_000)
    .unwrap_or(50);

    let count = match increment_tool_call_count(&counter_file) {
        Ok(count) => count,
        Err(message) => {
            write_stderr_line(&format!("[StrategicCompact] Error: {message}"));
            return HookResult::Empty;
        }
    };

    let mut messages = Vec::new();
    if let Some(suggestion) = build_context_suggestion(&transcript_path, &bucket_file, env) {
        messages.push(suggestion);
    }

    let count_would_fire =
        count == threshold || (count > threshold && (count - threshold) % 25 == 0);
    if count_would_fire && !gate_owns_transcript(&transcript_path, env) {
        if count == threshold {
            messages.push(format!(
                "[StrategicCompact] {threshold} tool calls reached - consider /compact if transitioning phases"
            ));
        } else {
            messages.push(format!(
                "[StrategicCompact] {count} tool calls - good checkpoint for /compact if context is stale"
            ));
        }
    }

    if messages.is_empty() {
        return HookResult::Empty;
    }
    for message in &messages {
        write_stderr_line(message);
    }
    HookResult::Text(format!(
        "{{\"hookSpecificOutput\":{{\"hookEventName\":\"PreToolUse\",\"additionalContext\":{}}}}}\n",
        quote(&messages.join("\n"))
    ))
}
