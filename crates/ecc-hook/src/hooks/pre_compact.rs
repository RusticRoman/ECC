use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::hooks::llm_summary::generate_session_summary;
use crate::hooks::session_common::{
    append_file, datetime_string, ensure_dir, find_session_files, js_trim, lifecycle_env,
    local_now, log, project_name, read_file, realpath_or, replace_summary_block, sessions_dir,
    time_string, write_file, SUMMARY_END_MARKER, SUMMARY_START_MARKER,
};
use crate::root;
use crate::{Env, HookCtx, HookResult};

static WORKTREE_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\*\*Worktree:\*\*[\s\x{FEFF}]*([^\n\r\x{2028}\x{2029}]*)").unwrap()
});
static PROJECT_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\*\*Project:\*\*[\s\x{FEFF}]*([^\n\r\x{2028}\x{2029}]+)").unwrap()
});

pub fn select_active_session_path(
    sessions: &[PathBuf],
    cwd: &str,
    current_project: Option<&str>,
    read: impl Fn(&Path) -> Option<String>,
) -> Option<PathBuf> {
    let normalized_cwd = realpath_or(cwd);
    let mut project_match = None;
    for session in sessions {
        let Some(content) = read(session).filter(|c| !c.is_empty()) else {
            continue;
        };
        let worktree = WORKTREE_FIELD.captures(&content);
        let session_worktree = worktree
            .as_ref()
            .map_or("", |c| js_trim(c.get(1).map_or("", |m| m.as_str())));
        if !session_worktree.is_empty() && realpath_or(session_worktree) == normalized_cwd {
            return Some(session.clone());
        }
        let project = current_project.filter(|p| !p.is_empty());
        if let (None, Some(project), None) = (&project_match, project, &worktree) {
            let session_project = PROJECT_FIELD
                .captures(&content)
                .map_or("", |c| js_trim(c.get(1).map_or("", |m| m.as_str())));
            if !session_project.is_empty() && session_project == project {
                project_match = Some(session.clone());
            }
        }
    }
    project_match
}

fn compaction_note(path: &Path, time: &str) -> Result<(), String> {
    append_file(
        path,
        &format!("\n---\n**[Compaction occurred at {time}]** - Context was summarized\n"),
    )
}

fn main(ctx: &HookCtx, env: &Env) -> Result<(), String> {
    let transcript = serde_json::from_str::<Value>(ctx.raw)
        .ok()
        .and_then(|input| {
            input
                .get("transcript_path")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .filter(|p| !p.is_empty());
    let dir = sessions_dir(env);
    ensure_dir(&dir)?;
    let timestamp = datetime_string(&local_now());
    append_file(
        &dir.join("compaction-log.txt"),
        &format!("[{timestamp}] Context compaction triggered\n"),
    )?;
    let sessions = find_session_files(&dir);
    if sessions.is_empty() {
        log("[PreCompact] No active session file found");
        return Ok(());
    }
    let cwd = root::cwd().display().to_string();
    let project = project_name(env);
    let Some(active) = select_active_session_path(&sessions, &cwd, project.as_deref(), read_file)
    else {
        log("[PreCompact] No session matches the current worktree; skipping annotation");
        return Ok(());
    };
    let time = time_string(&local_now());
    let Some(transcript) = transcript.filter(|p| Path::new(p).exists()) else {
        compaction_note(&active, &time)?;
        log("[PreCompact] No transcript available; logged compaction event only");
        return Ok(());
    };
    log("[PreCompact] Generating LLM summary before compaction...");
    let Some(summary) = generate_session_summary(Path::new(&transcript), env, &mut |_| {}) else {
        compaction_note(&active, &time)?;
        log("[PreCompact] LLM summary unavailable; logged compaction event only");
        return Ok(());
    };
    let existing = read_file(&active).unwrap_or_default();
    if existing.contains(SUMMARY_START_MARKER) && existing.contains(SUMMARY_END_MARKER) {
        let block = format!(
            "{SUMMARY_START_MARKER}\n{summary}\n<!-- LLM_SUMMARY:pre-compact:{time} -->\n{SUMMARY_END_MARKER}"
        );
        let updated = replace_summary_block(&existing, &block).unwrap_or(existing);
        write_file(&active, &updated)?;
        log("[PreCompact] LLM summary written to session file before compaction");
    } else {
        append_file(
            &active,
            &format!("\n---\n**[Compaction at {time}]**\n\n{summary}\n"),
        )?;
        log("[PreCompact] LLM summary appended (no summary markers found)");
    }
    Ok(())
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let Some(env) = lifecycle_env(ctx) else {
        return HookResult::Empty;
    };
    if let Err(message) = main(ctx, &env) {
        log(&format!("[PreCompact] Error: {message}"));
    }
    HookResult::Empty
}
