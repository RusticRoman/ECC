use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;

use crate::common::fs::read_file;
use crate::common::js::{
    js_parse_int, js_trim, string_to_number, utf16_len, utf16_prefix, utf16_suffix,
};
use crate::hooks::session_common::is_safe_integer;
use crate::node_fallback::run_command;
use crate::watchdog;
use crate::Env;

const MAX_TRANSCRIPT_CHARS: usize = 7000;
const MAX_TURNS: usize = 25;
const LLM_TIMEOUT_MS: i64 = 90_000;
const HOOK_FINISH_RESERVE_MS: i64 = 1000;
const TAIL_BYTES: u64 = 256 * 1024;
const STANDARD_CONTEXT_WINDOW_TOKENS: f64 = 200_000.0;
const LARGE_CONTEXT_WINDOW_TOKENS: f64 = 1_000_000.0;
const KNOWN_LARGE_MODEL_FAMILIES: [&str; 3] =
    ["claude-opus-5", "claude-fable-5", "claude-mythos-5"];

static CLASSIFIER_NOTICE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^Your response above was stopped by a safety classifier\s*[\x{2014}\x{2013}-]\s*this is not a tool or API error\.?(?:\s+The rest of it was withheld, and tool calls in it that had not finished did not run\.\s+Do not produce that content again, even reworded\.)?$").unwrap()
});
static WHITESPACE_RUNS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s\x{FEFF}]+").unwrap());
static NEWLINE_RUNS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n+").unwrap());

pub fn is_classifier_notice(text: &str) -> bool {
    let collapsed = WHITESPACE_RUNS.replace_all(text, " ");
    CLASSIFIER_NOTICE.is_match(js_trim(&collapsed))
}

pub fn context_threshold(env: &Env) -> i64 {
    let raw = env
        .get("ECC_LLM_SUMMARY_CONTEXT_THRESHOLD")
        .filter(|v| !v.is_empty())
        .map_or("20", String::as_str);
    js_parse_int(raw)
        .filter(|v| *v > 0 && *v <= 100)
        .unwrap_or(20)
}

fn text_blocks(content: &[Value]) -> String {
    content
        .iter()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
        .map(|c| match c.get("text") {
            None | Some(Value::Null) => String::new(),
            Some(text) => crate::flags::js_string(text).unwrap_or_default(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn entry_turns(entry: &Value) -> Vec<(&'static str, String)> {
    let mut turns = Vec::new();
    let message = entry.get("message");
    let entry_type = entry.get("type").and_then(Value::as_str);
    let is_user = entry_type == Some("user")
        || message.and_then(|m| m.get("role")).and_then(Value::as_str) == Some("user");
    if is_user {
        let raw = message
            .and_then(|m| m.get("content"))
            .filter(|c| !c.is_null())
            .or_else(|| entry.get("content"));
        let text = match raw {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(items)) => text_blocks(items),
            _ => String::new(),
        };
        let collapsed = NEWLINE_RUNS.replace_all(&text, " ");
        let cleaned = js_trim(&collapsed);
        if !cleaned.is_empty() && !is_classifier_notice(cleaned) {
            turns.push(("User", utf16_prefix(cleaned, 400)));
        }
    }
    if entry_type == Some("assistant") {
        if let Some(Value::Array(items)) = message.and_then(|m| m.get("content")) {
            let joined = text_blocks(items);
            let collapsed = NEWLINE_RUNS.replace_all(&joined, " ");
            let cleaned = js_trim(&collapsed);
            if !cleaned.is_empty() {
                turns.push(("Claude", utf16_prefix(cleaned, 600)));
            }
        }
    }
    turns
}

pub fn extract_conversation_text(transcript: &Path) -> Option<String> {
    let content = read_file(transcript)?;
    let lines: Vec<&str> = content.split('\n').filter(|l| !l.is_empty()).collect();
    let mut turns: Vec<(&str, String)> = Vec::new();
    for line in lines.iter().rev() {
        if turns.len() >= MAX_TURNS {
            break;
        }
        let entry_turns = match serde_json::from_str::<Value>(line) {
            Ok(entry) => entry_turns(&entry),
            Err(_) => Vec::new(),
        };
        turns.splice(0..0, entry_turns);
    }
    if turns.is_empty() {
        return None;
    }
    let start = turns.len().saturating_sub(MAX_TURNS);
    let formatted = turns[start..]
        .iter()
        .map(|(role, text)| format!("**{role}:** {text}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    if utf16_len(&formatted) > MAX_TRANSCRIPT_CHARS {
        return Some(format!(
            "...(\u{524d}\u{7565})\n\n{}",
            utf16_suffix(&formatted, MAX_TRANSCRIPT_CHARS)
        ));
    }
    Some(formatted)
}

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
    let mut file = File::open(transcript).ok()?;
    let size = file.metadata().ok()?.len();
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

fn positive_safe_int(env: &Env, key: &str) -> Option<f64> {
    let value = string_to_number(env.get(key).map_or("", String::as_str));
    (is_safe_integer(value) && value > 0.0).then_some(value)
}

pub fn resolve_context_window(tokens: f64, model: &str, env: &Env) -> (f64, bool) {
    if let Some(window) = positive_safe_int(env, "ECC_CONTEXT_WINDOW_TOKENS") {
        return (window, false);
    }
    if model.contains("[1m]") {
        return (LARGE_CONTEXT_WINDOW_TOKENS, false);
    }
    if KNOWN_LARGE_MODEL_FAMILIES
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

pub fn context_remaining_pct(transcript: &Path, env: &Env) -> Option<i64> {
    let (tokens, model) = read_latest_context_tokens(transcript)?;
    let (window, inferred) = resolve_context_window(tokens, &model, env);
    let native = positive_safe_int(env, "CLAUDE_CODE_AUTO_COMPACT_WINDOW");
    let budget = match (inferred, native) {
        (true, Some(n)) => n,
        (true, None) => 0.0,
        (false, Some(n)) => window.min(n),
        (false, None) => window,
    };
    if !is_safe_integer(budget) || budget <= 0.0 {
        return None;
    }
    Some(((1.0 - tokens / budget) * 100.0 + 0.5).floor() as i64)
}

pub fn llm_timeout_ms(deadline: Option<&str>, now: u64) -> Result<u64, &'static str> {
    let Some(raw) = deadline else {
        return Ok(LLM_TIMEOUT_MS as u64);
    };
    let deadline = string_to_number(raw);
    if !is_safe_integer(deadline) || deadline <= 0.0 {
        return Err("invalid lifecycle deadline");
    }
    let timeout = LLM_TIMEOUT_MS.min(deadline as i64 - now as i64 - HOOK_FINISH_RESERVE_MS);
    if timeout <= 0 {
        return Err("insufficient lifecycle time budget");
    }
    Ok(timeout as u64)
}

fn build_prompt(conversation: &str) -> String {
    [
        "Below is a conversation log from a Claude Code coding session.",
        "Create a summary to help the next session quickly understand the context.",
        "",
        "## Prioritize including",
        "- Design decisions and technology choices made this session",
        "- Bugs and problems solved",
        "- Files changed or created, with a brief description of changes",
        "- Unfinished tasks and work to continue in the next session",
        "- Important context the next session needs to know",
        "",
        "## Conversation log",
        conversation,
        "",
        "## Output format (Markdown only, no preamble)",
        "",
        "## Session Summary",
        "",
        "### Tasks",
        "(main tasks worked on this session)",
        "",
        "### Decisions Made",
        "(design decisions and technology choices)",
        "",
        "### Files Modified",
        "(files changed or created)",
        "",
        "### Unresolved Issues",
        "(unfinished tasks and work to continue)",
        "",
        "### Next Session Context",
        "(important context for the next session)",
    ]
    .join("\n")
}

pub fn generate_session_summary(
    transcript: &Path,
    env: &Env,
    on_skip: &mut dyn FnMut(&str),
) -> Option<String> {
    if env
        .get("ECC_SKIP_LLM_SUMMARY")
        .is_some_and(|v| !v.is_empty())
    {
        on_skip("ECC_SKIP_LLM_SUMMARY");
        return None;
    }
    let conversation = extract_conversation_text(transcript)?;
    let timeout = match llm_timeout_ms(
        env.get("ECC_HOOK_DEADLINE_MS").map(String::as_str),
        watchdog::now_ms(),
    ) {
        Ok(timeout) => timeout,
        Err(reason) => {
            on_skip(reason);
            return None;
        }
    };
    let model = env
        .get("ECC_LLM_SUMMARY_MODEL")
        .filter(|v| !v.is_empty())
        .map_or("haiku", String::as_str);
    let mut command = Command::new("claude");
    command
        .args(["--model", model, "-p"])
        .env_clear()
        .envs(env)
        .env("CLAUDECODE", "")
        .env("ECC_SKIP_LLM_SUMMARY", "1")
        .env("ECC_LLM_SUMMARY_SUBPROCESS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let outcome = run_command(
        command,
        "claude",
        build_prompt(&conversation).as_bytes(),
        Some(Duration::from_millis(timeout)),
    );
    if outcome.error.is_some() || outcome.status != Some(0) {
        return None;
    }
    let output = String::from_utf8_lossy(&outcome.stdout);
    Some(js_trim(&output).to_string()).filter(|s| !s.is_empty())
}
