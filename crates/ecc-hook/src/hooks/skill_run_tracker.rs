use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::common::fs::ensure_dir;
use crate::common::js::{js_trim, utf16_len, Json};
use crate::common::lock::acquire_settings_lock;
use crate::common::time::iso_now;
use crate::output::write_stderr;
use crate::root;
use crate::{HookCtx, HookResult};

const MAX_SKILL_ID: usize = 128;
const MAX_SKILL_VERSION: usize = 64;
const MAX_RUN_RECORDS: usize = 5000;
const RUNS_FILE_MODE: u32 = 0o600;
const LOCK_TIMEOUT_MS: u64 = 5000;

static SKILL_ID_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._:@/-]+$").unwrap());
static SKILL_VERSION_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._+-]+$").unwrap());
static FAILURE_STATUS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)error|fail").unwrap());

fn bounded_identifier(value: Option<&Json>, max: usize, pattern: &Regex) -> Option<String> {
    let trimmed = js_trim(value?.as_str()?);
    let len = utf16_len(trimmed);
    (len > 0 && len <= max && pattern.is_match(trimmed)).then(|| trimmed.to_string())
}

fn first_identifier(input: &Json, keys: &[&str], max: usize, pattern: &Regex) -> Option<String> {
    keys.iter()
        .find_map(|key| bounded_identifier(input.get(key), max, pattern))
}

fn extract_skill_id(tool_input: Option<&Json>) -> Option<String> {
    match tool_input? {
        value @ Json::Str(_) => bounded_identifier(Some(value), MAX_SKILL_ID, &SKILL_ID_PATTERN),
        value => first_identifier(
            value,
            &["skill_id", "skillId", "skill", "name", "command"],
            MAX_SKILL_ID,
            &SKILL_ID_PATTERN,
        ),
    }
}

fn derive_outcome(payload: &Json) -> &'static str {
    if payload.get("hook_event_name").and_then(Json::as_str) == Some("PostToolUseFailure") {
        return "failure";
    }
    let response = match payload.get("tool_response") {
        None | Some(Json::Null) => payload.get("tool_output"),
        some => some,
    };
    if let Some(response @ (Json::Obj(_) | Json::Arr(_))) = response {
        let failed = response.get("is_error") == Some(&Json::Bool(true))
            || response.get("isError") == Some(&Json::Bool(true))
            || response
                .get("status")
                .and_then(Json::as_str)
                .is_some_and(|s| FAILURE_STATUS.is_match(s))
            || response
                .get("error")
                .and_then(Json::as_str)
                .is_some_and(|s| !js_trim(s).is_empty());
        if failed {
            return "failure";
        }
    }
    "success"
}

fn is_skill_tool_call(payload: &Json) -> bool {
    payload
        .get("tool_name")
        .and_then(Json::as_str)
        .is_some_and(|name| js_trim(name).to_lowercase() == "skill")
}

fn build_record(payload: &Json) -> Option<Json> {
    let tool_input = payload.get("tool_input");
    let skill_id = extract_skill_id(tool_input)?;
    let version = tool_input
        .and_then(|input| {
            first_identifier(
                input,
                &["skill_version", "skillVersion", "version"],
                MAX_SKILL_VERSION,
                &SKILL_VERSION_PATTERN,
            )
        })
        .unwrap_or_else(|| "unknown".to_string());
    Some(Json::Obj(vec![
        ("skill_id".into(), Json::Str(skill_id.clone())),
        ("skill_version".into(), Json::Str(version)),
        (
            "task_description".into(),
            Json::Str(format!("Skill invocation: {skill_id}")),
        ),
        ("outcome".into(), Json::Str(derive_outcome(payload).into())),
        ("failure_reason".into(), Json::Null),
        ("tokens_used".into(), Json::Null),
        ("duration_ms".into(), Json::Null),
        ("user_feedback".into(), Json::Null),
        ("recorded_at".into(), Json::Str(iso_now())),
    ]))
}

fn prune(path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let lines: Vec<&str> = text.split('\n').filter(|l| !l.is_empty()).collect();
    if lines.len() <= MAX_RUN_RECORDS {
        return;
    }
    let kept = format!("{}\n", lines[lines.len() - MAX_RUN_RECORDS..].join("\n"));
    let _ = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(RUNS_FILE_MODE)
        .open(path)
        .and_then(|mut f| f.write_all(kept.as_bytes()));
}

fn append_record(path: &Path, record: &Json) -> Result<(), String> {
    ensure_dir(path.parent().unwrap_or(Path::new(".")))?;
    let lock = acquire_settings_lock(path, "skill run history", LOCK_TIMEOUT_MS)?;
    let appended = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(RUNS_FILE_MODE)
        .open(path)
        .and_then(|mut f| f.write_all(format!("{}\n", record.stringify()).as_bytes()))
        .map_err(|e| e.to_string());
    if appended.is_ok() {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(RUNS_FILE_MODE));
        prune(path);
    }
    if let Err(message) = lock.release() {
        write_stderr(&format!(
            "[SkillTracker] Error releasing run history lock: {message}\n"
        ));
    }
    appended
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let payload = if js_trim(ctx.raw).is_empty() {
        Json::Obj(Vec::new())
    } else {
        match Json::parse(ctx.raw) {
            Some(payload) => payload,
            None => return HookResult::Empty,
        }
    };
    if !is_skill_tool_call(&payload) {
        return HookResult::Empty;
    }
    if let Some(record) = build_record(&payload) {
        let path = root::os_home(ctx.env)
            .join(".claude")
            .join("state")
            .join("skill-runs.jsonl");
        let _ = append_record(&path, &record);
    }
    HookResult::Empty
}
