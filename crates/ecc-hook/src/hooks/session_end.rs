use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::hooks::llm_summary::{
    context_remaining_pct, context_threshold, generate_session_summary, is_classifier_notice,
};
use crate::hooks::session_common::{
    base_name, date_string, ensure_dir, git, js_parse_int, js_text, js_trim, lifecycle_env,
    local_now, log, project_name, read_file, realpath_or, replace_summary_block,
    sanitize_session_id, sessions_dir, strip_ansi, time_string, utf16_prefix, utf16_suffix,
    write_file, SUMMARY_END_MARKER, SUMMARY_START_MARKER,
};
use crate::root;
use crate::{Env, HookCtx, HookResult};

const SESSION_SEPARATOR: &str = "\n---\n";
const NEXT_SESSION_FOOTER: &str =
    "\n\n### Notes for Next Session\n-\n\n### Context to Load\n```\n[relevant files]\n```";
const EMPTY_SESSION_BODY: &str = "## Current State\n\n[Session context goes here]\n\n### Completed\n- [ ]\n\n### In Progress\n- [ ]\n\n### Notes for Next Session\n-\n\n### Context to Load\n```\n[relevant files]\n```";

static HARNESS_NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^<(local-command-caveat|local-command-stdout|command-name|command-message|command-args|system-reminder|task-notification)").unwrap()
});
static TRANSCRIPT_UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\.jsonl$")
        .unwrap()
});
static HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^#[\s\x{FEFF}]+[^\n\r\x{2028}\x{2029}]+").unwrap());

#[derive(Default)]
struct Tally {
    user_messages: Vec<String>,
    tools_used: Vec<String>,
    files_modified: Vec<String>,
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

struct Summary {
    user_messages: Vec<String>,
    tools_used: Vec<String>,
    files_modified: Vec<String>,
    total_messages: usize,
}

struct Metadata {
    project: String,
    branch: String,
    worktree: String,
    repo: Option<String>,
}

fn user_message_text(entry: &Value) -> String {
    let message = entry.get("message");
    let is_user = entry.get("type").and_then(Value::as_str) == Some("user")
        || entry.get("role").and_then(Value::as_str) == Some("user")
        || message.and_then(|m| m.get("role")).and_then(Value::as_str) == Some("user");
    if !is_user {
        return String::new();
    }
    let raw = message
        .and_then(|m| m.get("content"))
        .filter(|c| !c.is_null())
        .or_else(|| entry.get("content"));
    let text = match raw {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => {
            if items
                .iter()
                .any(|c| c.get("type").and_then(Value::as_str) == Some("tool_result"))
            {
                return String::new();
            }
            items
                .iter()
                .map(|c| js_text(c.get("text")))
                .collect::<Vec<_>>()
                .join(" ")
        }
        _ => String::new(),
    };
    let stripped = strip_ansi(&text);
    let cleaned = js_trim(&stripped);
    if HARNESS_NOISE.is_match(cleaned) || is_classifier_notice(cleaned) {
        return String::new();
    }
    cleaned.to_string()
}

fn record_tool_use(tool: String, file: String, tally: &mut Tally) {
    if !tool.is_empty() {
        push_unique(&mut tally.tools_used, tool.clone());
    }
    if !file.is_empty() && (tool == "Edit" || tool == "Write") {
        push_unique(&mut tally.files_modified, file);
    }
}

fn first_text(candidates: &[Option<&Value>]) -> String {
    candidates
        .iter()
        .map(|v| js_text(*v))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn collect_entry(entry: &Value, tally: &mut Tally) -> Result<(), ()> {
    if entry.is_null() {
        return Err(());
    }
    let text = user_message_text(entry);
    if !text.is_empty() {
        tally.user_messages.push(utf16_prefix(&text, 200));
    }
    let tool_name = entry
        .get("tool_name")
        .filter(|v| crate::flags::js_truthy(v));
    if entry.get("type").and_then(Value::as_str) == Some("tool_use") || tool_name.is_some() {
        let tool = first_text(&[entry.get("tool_name"), entry.get("name")]);
        let file = first_text(&[
            entry.get("tool_input").and_then(|v| v.get("file_path")),
            entry.get("input").and_then(|v| v.get("file_path")),
        ]);
        record_tool_use(tool, file, tally);
    }
    if entry.get("type").and_then(Value::as_str) == Some("assistant") {
        if let Some(Value::Array(blocks)) = entry.get("message").and_then(|m| m.get("content")) {
            for block in blocks {
                if block.is_null() {
                    return Err(());
                }
                if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                    let tool = js_text(block.get("name"));
                    let file = js_text(block.get("input").and_then(|v| v.get("file_path")));
                    record_tool_use(tool, file, tally);
                }
            }
        }
    }
    Ok(())
}

fn extract_session_summary(transcript: &Path) -> Option<Summary> {
    let content = read_file(transcript).filter(|c| !c.is_empty())?;
    let lines: Vec<&str> = content.split('\n').filter(|l| !l.is_empty()).collect();
    let mut tally = Tally::default();
    let mut parse_errors = 0;
    for line in &lines {
        let parsed = serde_json::from_str::<Value>(line).map_err(|_| ());
        if parsed
            .and_then(|entry| collect_entry(&entry, &mut tally))
            .is_err()
        {
            parse_errors += 1;
        }
    }
    if parse_errors > 0 {
        log(&format!(
            "[SessionEnd] Skipped {parse_errors}/{} unparseable transcript lines",
            lines.len()
        ));
    }
    if tally.user_messages.is_empty() {
        return None;
    }
    let total = tally.user_messages.len();
    tally.tools_used.truncate(20);
    tally.files_modified.truncate(30);
    Some(Summary {
        user_messages: tally.user_messages.split_off(total.saturating_sub(10)),
        tools_used: tally.tools_used,
        files_modified: tally.files_modified,
        total_messages: total,
    })
}

fn resolve_transcript_path(raw: &str, env: &Env) -> Option<String> {
    if let Ok(input) = serde_json::from_str::<Value>(raw) {
        if let Some(path) = input.get("transcript_path").and_then(Value::as_str) {
            if !path.is_empty() {
                return Some(path.to_string());
            }
        }
    }
    env.get("CLAUDE_TRANSCRIPT_PATH")
        .filter(|v| !v.is_empty())
        .cloned()
}

fn session_id_short(env: &Env) -> String {
    if let Some(id) = env.get("CLAUDE_SESSION_ID").filter(|v| !v.is_empty()) {
        if let Some(sanitized) = sanitize_session_id(&utf16_suffix(id, 8)) {
            return sanitized;
        }
    }
    project_name(env)
        .and_then(|name| sanitize_session_id(&name))
        .or_else(|| sanitize_session_id("default"))
        .unwrap_or_else(|| "default".to_string())
}

fn session_short_id(transcript: Option<&str>, env: &Env) -> String {
    let derived = transcript
        .map(base_name)
        .and_then(|name| {
            TRANSCRIPT_UUID
                .captures(&name)
                .map(|c| c[1][c[1].len() - 8..].to_lowercase())
        })
        .and_then(|id| sanitize_session_id(&id));
    derived.unwrap_or_else(|| session_id_short(env))
}

fn repo_identity(cwd: &Path, env: &Env) -> Option<String> {
    let output = git(&["rev-parse", "--git-common-dir"], Some(cwd), env)?;
    if output.is_empty() {
        return None;
    }
    let common = root::resolve(cwd, Path::new(&output));
    Some(realpath_or(&common.display().to_string()))
}

fn session_metadata(env: &Env) -> Metadata {
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"], None, env);
    let cwd = root::cwd();
    Metadata {
        project: project_name(env).unwrap_or_else(|| "unknown".to_string()),
        branch: branch.unwrap_or_else(|| "unknown".to_string()),
        worktree: cwd.display().to_string(),
        repo: repo_identity(&cwd, env),
    }
}

fn extract_header_field(header: &str, label: &str) -> Option<String> {
    let pattern = format!(
        r"\*\*{}:\*\*[\s\x{{FEFF}}]*([^\n\r\x{{2028}}\x{{2029}}]+)",
        regex::escape(label)
    );
    let re = Regex::new(&pattern).ok()?;
    let value = re.captures(header)?.get(1)?.as_str();
    Some(js_trim(value).to_string()).filter(|v| !v.is_empty())
}

fn build_session_header(today: &str, time: &str, meta: &Metadata, existing: &str) -> String {
    let heading = HEADING
        .find(existing)
        .map(|m| m.as_str().to_string())
        .unwrap_or_else(|| format!("# Session: {today}"));
    let date = extract_header_field(existing, "Date").unwrap_or_else(|| today.to_string());
    let started = extract_header_field(existing, "Started").unwrap_or_else(|| time.to_string());
    let mut lines = vec![
        heading,
        format!("**Date:** {date}"),
        format!("**Started:** {started}"),
        format!("**Last Updated:** {time}"),
        format!("**Project:** {}", meta.project),
        format!("**Branch:** {}", meta.branch),
        format!("**Worktree:** {}", meta.worktree),
    ];
    if let Some(repo) = &meta.repo {
        lines.push(format!("**Repo:** {repo}"));
    }
    lines.push(String::new());
    lines.join("\n")
}

fn merge_session_header(content: &str, today: &str, time: &str, meta: &Metadata) -> Option<String> {
    let index = content.find(SESSION_SEPARATOR)?;
    let header = &content[..index];
    let body = &content[index + SESSION_SEPARATOR.len()..];
    Some(format!(
        "{}{SESSION_SEPARATOR}{body}",
        build_session_header(today, time, meta, header)
    ))
}

fn build_summary_block(summary: &Summary) -> String {
    let mut section = String::from("## Session Summary\n\n### Tasks\n");
    for msg in &summary.user_messages {
        section.push_str(&format!(
            "- {}\n",
            msg.replace('\n', " ").replace('`', "\\`")
        ));
    }
    section.push('\n');
    if !summary.files_modified.is_empty() {
        section.push_str("### Files Modified\n");
        for file in &summary.files_modified {
            section.push_str(&format!("- {file}\n"));
        }
        section.push('\n');
    }
    if !summary.tools_used.is_empty() {
        section.push_str(&format!(
            "### Tools Used\n{}\n\n",
            summary.tools_used.join(", ")
        ));
    }
    section.push_str(&format!(
        "### Stats\n- Total user messages: {}\n",
        summary.total_messages
    ));
    format!(
        "{SUMMARY_START_MARKER}\n{}\n{SUMMARY_END_MARKER}",
        js_trim(&section)
    )
}

fn summary_block_for(summary: Option<&Summary>, llm: Option<&str>) -> String {
    match (llm, summary) {
        (Some(text), _) => format!("{SUMMARY_START_MARKER}\n{text}\n{SUMMARY_END_MARKER}"),
        (None, Some(summary)) => build_summary_block(summary),
        (None, None) => String::new(),
    }
}

fn replace_summary(content: &str, block: &str) -> String {
    if content.contains(SUMMARY_START_MARKER) && content.contains(SUMMARY_END_MARKER) {
        return replace_summary_block(content, block).unwrap_or_else(|| content.to_string());
    }
    let start = ["## Session Summary", "## Current State"]
        .iter()
        .filter_map(|needle| content.find(needle))
        .min();
    match start {
        Some(index) => format!("{}{block}{NEXT_SESSION_FOOTER}\n", &content[..index]),
        None => content.to_string(),
    }
}

fn maybe_generate_llm_summary(transcript: &Path, summary: &Summary, env: &Env) -> Option<String> {
    let pct = context_remaining_pct(transcript, env);
    let is_low = pct.is_some_and(|p| p < context_threshold(env));
    let raw_interval = env
        .get("ECC_LLM_SUMMARY_INTERVAL")
        .filter(|v| !v.is_empty())
        .map_or("50", String::as_str);
    let interval = js_parse_int(raw_interval).filter(|v| *v > 0).unwrap_or(50) as usize;
    let periodic = summary.total_messages > 0 && summary.total_messages.is_multiple_of(interval);
    if !is_low && !periodic {
        return None;
    }
    log(&format!(
        "[SessionEnd] LLM summary triggered (summary budget: {}%, messages: {})",
        pct.map_or("unknown".to_string(), |p| p.to_string()),
        summary.total_messages
    ));
    let mut skipped = false;
    let result = generate_session_summary(transcript, env, &mut |reason| {
        skipped = true;
        log(&format!(
            "[SessionEnd] LLM summary skipped ({reason}); falling back to mechanical extraction"
        ));
    });
    if result.is_some() {
        log("[SessionEnd] LLM summary generated successfully");
    } else if !skipped {
        log("[SessionEnd] LLM summary failed; falling back to mechanical extraction");
    }
    result
}

fn main(ctx: &HookCtx, env: &Env) -> Result<(), String> {
    let transcript = resolve_transcript_path(ctx.raw, env);
    if env.get("ECC_LLM_SUMMARY_SUBPROCESS").map(String::as_str) == Some("1") {
        log("[SessionEnd] Skipped ECC LLM summary subprocess");
        return Ok(());
    }
    let mut summary = None;
    let mut exists = false;
    if let Some(path) = &transcript {
        exists = Path::new(path).exists();
        if exists {
            summary = extract_session_summary(Path::new(path));
        } else {
            log(&format!("[SessionEnd] Transcript not found: {path}"));
        }
    }
    let dir = sessions_dir(env);
    let today = date_string(&local_now());
    let short_id = session_short_id(transcript.as_deref(), env);
    let file = dir.join(format!("{today}-{short_id}-session.tmp"));
    let meta = session_metadata(env);
    ensure_dir(&dir)?;
    let time = time_string(&local_now());
    let llm = match (&transcript, &summary) {
        (Some(path), Some(summary)) if exists => {
            maybe_generate_llm_summary(Path::new(path), summary, env)
        }
        _ => None,
    };
    let file_text = file.display().to_string();
    if file.exists() {
        let existing = read_file(&file).unwrap_or_default();
        let mut updated = existing.clone();
        if !existing.is_empty() {
            match merge_session_header(&existing, &today, &time, &meta) {
                Some(merged) => updated = merged,
                None => log(&format!(
                    "[SessionEnd] Failed to normalize header in {file_text}"
                )),
            }
        }
        if summary.is_some() && !updated.is_empty() {
            updated = replace_summary(
                &updated,
                &summary_block_for(summary.as_ref(), llm.as_deref()),
            );
        }
        if !updated.is_empty() {
            write_file(&file, &updated)?;
        }
        log(&format!("[SessionEnd] Updated session file: {file_text}"));
    } else {
        let section = if llm.is_some() || summary.is_some() {
            format!(
                "{}{NEXT_SESSION_FOOTER}",
                summary_block_for(summary.as_ref(), llm.as_deref())
            )
        } else {
            EMPTY_SESSION_BODY.to_string()
        };
        let template = format!(
            "{}{SESSION_SEPARATOR}{section}\n",
            build_session_header(&today, &time, &meta, "")
        );
        write_file(&file, &template)?;
        log(&format!("[SessionEnd] Created session file: {file_text}"));
    }
    Ok(())
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let Some(env) = lifecycle_env(ctx) else {
        return HookResult::Empty;
    };
    if let Err(message) = main(ctx, &env) {
        log(&format!("[SessionEnd] Error: {message}"));
    }
    HookResult::Empty
}
