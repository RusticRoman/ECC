use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Value};

use crate::common::fs::{ensure_dir, read_file};
use crate::common::js::string_to_number;
use crate::common::project::{alias_contexts, homunculus_dir, resolve_project_context};
use crate::common::session::{hook_session_id, sanitize_session_id};
use crate::common::time::iso_now;
use crate::flags::{js_string, js_truthy};
use crate::hooks::session_common::{agent_data_home, lifecycle_env, log};
use crate::root;
use crate::{Env, HookCtx, HookResult};

const DELIVERY_MARKER_PREFIX: &str = "claude-continuous-learning-delivered-";

static USER_TYPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""type"[\s\x{FEFF}]*:[\s\x{FEFF}]*"user""#).unwrap());

fn has_lease(project_dir: &Path, session_id: &str) -> Result<bool, String> {
    let lease_dir = project_dir.join(".observer-sessions");
    if !lease_dir.exists() {
        return Ok(false);
    }
    let target = format!("{session_id}.json");
    let entries = fs::read_dir(&lease_dir).map_err(|e| e.to_string())?;
    Ok(entries
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy() == target))
}

fn has_registered_session_lease(input: Option<&Value>, session_id: &str, env: &Env) -> bool {
    let check = || -> Result<bool, String> {
        let cwd = input
            .and_then(|i| i.get("cwd"))
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map_or_else(root::cwd, PathBuf::from);
        let context = resolve_project_context(env, &cwd).map_err(|e| e.message)?;
        let aliases = alias_contexts(&context, env);
        for dir in std::iter::once(&context)
            .chain(&aliases)
            .map(|c| &c.project_dir)
        {
            if has_lease(dir, session_id)? {
                return Ok(true);
            }
        }
        Ok(false)
    };
    check().unwrap_or_else(|message| {
        log(&format!(
            "[ContinuousLearning] Session lease check failed: {message}"
        ));
        false
    })
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

fn claim_delivery_marker(session_id: &str, env: &Env) -> bool {
    let marker_root = homunculus_dir(env);
    let uid = unsafe { libc::getuid() };
    let marker_dir = || -> Result<PathBuf, String> {
        private_dir(&marker_root).map_err(|e| e.to_string())?;
        let canonical = fs::canonicalize(&marker_root).map_err(|e| e.to_string())?;
        let root_stat = fs::symlink_metadata(&canonical).map_err(|e| e.to_string())?;
        if !root_stat.is_dir() || root_stat.uid() != uid || root_stat.mode() & 0o022 != 0 {
            return Err("observer root is not owned or permits shared writes".to_string());
        }
        let dir = canonical.join("delivery-markers");
        private_dir(&dir).map_err(|e| e.to_string())?;
        let stat = fs::symlink_metadata(&dir).map_err(|e| e.to_string())?;
        if !stat.is_dir() || stat.mode() & 0o077 != 0 || stat.uid() != uid {
            return Err("delivery marker directory is not private".to_string());
        }
        Ok(dir)
    };
    let dir = match marker_dir() {
        Ok(dir) => dir,
        Err(message) => {
            log(&format!(
                "[ContinuousLearning] Warning: could not record delivery marker, skipping delivery: {message}"
            ));
            return false;
        }
    };
    let file = dir.join(format!("{DELIVERY_MARKER_PREFIX}{session_id}"));
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)
        .and_then(|mut f| f.write_all(format!("{}\n", iso_now()).as_bytes()));
    match written {
        Ok(()) => true,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            log("[ContinuousLearning] Stop nudge already delivered for this session, skipping");
            false
        }
        Err(error) => {
            log(&format!(
                "[ContinuousLearning] Warning: could not record delivery marker, skipping delivery: {error}"
            ));
            false
        }
    }
}

fn coerce_number(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Object(_) => f64::NAN,
        other => string_to_number(&js_string(other).unwrap_or_default()),
    }
}

struct Config {
    min_session_length: f64,
    learned_skills_path: String,
    stop_nudge_opt_in: bool,
}

fn read_config(ctx: &HookCtx, env: &Env, config: &mut Config) {
    let path = ctx
        .plugin_root
        .join("skills")
        .join("continuous-learning")
        .join("config.json");
    let Some(content) = read_file(&path).filter(|c| !c.is_empty()) else {
        return;
    };
    let parsed = match crate::common::js::from_json_str::<Value>(&content) {
        Ok(Value::Null) => {
            Err("Cannot read properties of null (reading 'min_session_length')".to_string())
        }
        Ok(value) => Ok(value),
        Err(error) => Err(error.to_string()),
    };
    let result = parsed.and_then(|value| {
        if let Some(min) = value.get("min_session_length").filter(|v| !v.is_null()) {
            config.min_session_length = coerce_number(min);
        }
        config.stop_nudge_opt_in = value.get("stop_nudge_opt_in") == Some(&Value::Bool(true));
        match value.get("learned_skills_path").filter(|v| js_truthy(v)) {
            Some(Value::String(path)) => {
                config.learned_skills_path = match path.strip_prefix('~') {
                    Some(rest) => format!("{}{rest}", root::home_dir(env).display()),
                    None => path.clone(),
                };
                Ok(())
            }
            Some(_) => Err("config.learned_skills_path.replace is not a function".to_string()),
            None => Ok(()),
        }
    });
    if let Err(message) = result {
        log(&format!(
            "[ContinuousLearning] Failed to parse config: {message}, using defaults"
        ));
    }
}

fn main(ctx: &HookCtx, env: &Env) -> Result<Option<String>, String> {
    let parsed = crate::common::js::from_json_str::<Value>(ctx.raw).ok();
    let input = parsed.as_ref().filter(|v| !v.is_null());
    let transcript = match &parsed {
        Some(Value::Null) | None => env.get("CLAUDE_TRANSCRIPT_PATH").cloned(),
        Some(value) => value
            .get("transcript_path")
            .and_then(Value::as_str)
            .map(str::to_string),
    };
    let mut config = Config {
        min_session_length: 10.0,
        learned_skills_path: agent_data_home(env)
            .join("skills")
            .join("learned")
            .display()
            .to_string(),
        stop_nudge_opt_in: false,
    };
    read_config(ctx, env, &mut config);
    ensure_dir(Path::new(&config.learned_skills_path))?;
    let Some(transcript) = transcript.filter(|t| !t.is_empty() && Path::new(t).exists()) else {
        return Ok(None);
    };
    let count = read_file(Path::new(&transcript))
        .map_or(0, |content| USER_TYPE.find_iter(&content).count());
    if (count as f64) < config.min_session_length {
        log(&format!(
            "[ContinuousLearning] Session too short ({count} messages), skipping"
        ));
        return Ok(None);
    }
    let path = &config.learned_skills_path;
    log(&format!(
        "[ContinuousLearning] Session has {count} messages - evaluate for extractable patterns"
    ));
    log(&format!(
        "[ContinuousLearning] Save learned skills to: {path}"
    ));
    if !config.stop_nudge_opt_in {
        log("[ContinuousLearning] Stop nudge opt-in is off, skipping delivery");
        return Ok(None);
    }
    if let Some(event) = input
        .and_then(|i| i.get("hook_event_name"))
        .filter(|v| js_truthy(v))
    {
        if event.as_str() != Some("Stop") {
            log(&format!(
                "[ContinuousLearning] Skipping delivery: hook event is {}, not Stop",
                js_string(event).unwrap_or_default()
            ));
            return Ok(None);
        }
    }
    if input.and_then(|i| i.get("stop_hook_active")) == Some(&Value::Bool(true)) {
        log("[ContinuousLearning] Skipping delivery: Stop hook already fired for this stop");
        return Ok(None);
    }
    let session_id = sanitize_session_id(&hook_session_id(ctx.raw, env)).unwrap_or_default();
    if session_id.is_empty() {
        log("[ContinuousLearning] Skipping delivery: no session id available");
        return Ok(None);
    }
    if !has_registered_session_lease(input, &session_id, env) {
        log("[ContinuousLearning] Skipping delivery: no SessionStart lease for this session");
        return Ok(None);
    }
    if !claim_delivery_marker(&session_id, env) {
        return Ok(None);
    }
    let payload = json!({
        "decision": "block",
        "reason": format!("[ContinuousLearning] Session has {count} messages - evaluate for extractable patterns. Save learned skills to: {path}"),
    });
    Ok(Some(format!("{payload}\n")))
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let Some(env) = lifecycle_env(ctx) else {
        return HookResult::Empty;
    };
    match main(ctx, &env) {
        Ok(Some(stdout)) => HookResult::Text(stdout),
        Ok(None) => HookResult::Empty,
        Err(message) => {
            log(&format!("[ContinuousLearning] Error: {message}"));
            HookResult::Empty
        }
    }
}
