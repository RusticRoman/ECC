use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Value};

use crate::flags::{js_string, js_truthy};
use crate::hooks::session_common::{
    agent_data_home, ensure_dir, git, iso_now, js_number, js_trim, lifecycle_env, log, read_file,
    sanitize_session_id, sha256_hex,
};
use crate::root;
use crate::{Env, HookCtx, HookResult};

const DELIVERY_MARKER_PREFIX: &str = "claude-continuous-learning-delivered-";

static USER_TYPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""type"[\s\x{FEFF}]*:[\s\x{FEFF}]*"user""#).unwrap());
static SAFE_PROJECT_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").unwrap());
static REMOTE_CREDENTIALS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"://[^@]+@").unwrap());
static SCP_REMOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[^@/:]+@[^:/]+:").unwrap());
static URL_SCHEME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]*://").unwrap());
static SCP_HOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[^@/:]+@([^:/]+):").unwrap());
static GIT_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.git/?$").unwrap());
static TRAILING_SLASHES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/+$").unwrap());
static ISO_DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([+-]\d{6}|\d{4})(?:-(\d{2})(?:-(\d{2}))?)?(?:T(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,9}))?)?(Z|[+-]\d{2}:\d{2})?)?$").unwrap()
});

struct ProjectContext {
    project_dir: PathBuf,
    alias_ids: Vec<String>,
}

fn homunculus_dir(env: &Env) -> PathBuf {
    if let Some(value) = env.get("CLV2_HOMUNCULUS_DIR").filter(|v| !v.is_empty()) {
        if Path::new(value).is_absolute() {
            return PathBuf::from(value);
        }
        crate::output::write_stderr(&format!(
            "[ecc] CLV2_HOMUNCULUS_DIR={value} is not absolute; ignoring\n"
        ));
    }
    if let Some(value) = env.get("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        if Path::new(value).is_absolute() {
            return root::normalize(&Path::new(value).join("ecc-homunculus"));
        }
        crate::output::write_stderr(&format!(
            "[ecc] XDG_DATA_HOME={value} is not absolute; ignoring\n"
        ));
    }
    root::normalize(&root::home_dir(env).join(".local/share/ecc-homunculus"))
}

fn run_git(args: &[&str], cwd: &Path, env: &Env) -> String {
    git(args, Some(cwd), env).unwrap_or_default()
}

fn strip_remote_credentials(url: &str) -> String {
    REMOTE_CREDENTIALS.replace(url, "://").into_owned()
}

pub fn normalize_remote_url(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    let is_network =
        !url.starts_with("file://") && (url.contains("://") || SCP_REMOTE.is_match(url));
    let stripped = strip_remote_credentials(url);
    let no_scheme = URL_SCHEME.replace(&stripped, "");
    let host_path = SCP_HOST.replace(&no_scheme, "$1/");
    let no_suffix = GIT_SUFFIX.replace(&host_path, "");
    let normalized = TRAILING_SLASHES.replace(&no_suffix, "").into_owned();
    if is_network {
        normalized.to_lowercase()
    } else {
        normalized
    }
}

fn main_worktree_root(project_root: &Path, env: &Env) -> String {
    run_git(&["worktree", "list", "--porcelain"], project_root, env)
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .find_map(|line| line.strip_prefix("worktree "))
        .unwrap_or("")
        .to_string()
}

fn compute_project_id(project_root: &Path, env: &Env) -> String {
    let remote = strip_remote_credentials(&run_git(
        &["remote", "get-url", "origin"],
        project_root,
        env,
    ));
    let normalized = normalize_remote_url(&remote);
    let non_empty = |s: String| (!s.is_empty()).then_some(s);
    let hash_input = non_empty(normalized)
        .or_else(|| non_empty(remote))
        .or_else(|| non_empty(main_worktree_root(project_root, env)))
        .unwrap_or_else(|| project_root.display().to_string());
    sha256_hex(&hash_input)[..12].to_string()
}

fn is_safe_project_id(id: &str) -> bool {
    id.encode_utf16().count() <= 128 && SAFE_PROJECT_ID.is_match(id) && !id.contains("..")
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn local_offset_ms(utc_ms: i64) -> i64 {
    let secs = (utc_ms.div_euclid(1000)) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    tm.tm_gmtoff * 1000
}

pub fn date_parse(text: &str) -> f64 {
    let Some(c) = ISO_DATE.captures(text) else {
        return f64::NAN;
    };
    let num = |i: usize, default: i64| {
        c.get(i)
            .map_or(Some(default), |m| m.as_str().parse::<i64>().ok())
    };
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (
        num(1, 0),
        num(2, 1),
        num(3, 1),
        num(4, 0),
        num(5, 0),
        num(6, 0),
    ) else {
        return f64::NAN;
    };
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 24
        || minute > 59
        || second > 59
    {
        return f64::NAN;
    }
    let millis = c.get(7).map_or(0, |m| {
        let digits: String = m.as_str().chars().chain("00".chars()).take(3).collect();
        digits.parse::<i64>().unwrap_or(0)
    });
    let utc = ((days_from_civil(year, month, day) * 24 + hour) * 60 + minute) * 60_000
        + second * 1000
        + millis;
    let has_time = c.get(4).is_some();
    let offset = match c.get(8).map(|m| m.as_str()) {
        Some("Z") => 0,
        Some(zone) => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let hours: i64 = zone[1..3].parse().unwrap_or(0);
            let minutes: i64 = zone[4..6].parse().unwrap_or(0);
            sign * (hours * 60 + minutes) * 60_000
        }
        None if has_time => local_offset_ms(utc),
        None => 0,
    };
    (utc - offset) as f64
}

fn last_seen(entry: &Value) -> f64 {
    let raw = entry
        .get("last_seen")
        .filter(|v| js_truthy(v))
        .and_then(js_string)
        .unwrap_or_default();
    let parsed = date_parse(&raw);
    if parsed.is_nan() || parsed == 0.0 {
        0.0
    } else {
        parsed
    }
}

fn entry_id(entry: &Value) -> String {
    entry
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn pick_root_project_id(entries: &[&Value], project_root: &Path, env: &Env) -> String {
    let computed = compute_project_id(project_root, env);
    let mut ids: Vec<String> = Vec::new();
    for entry in entries {
        let id = entry_id(entry);
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let chosen = if ids.contains(&computed)
        || homunculus_dir(env)
            .join("projects")
            .join(&computed)
            .join("instincts")
            .exists()
    {
        computed
    } else if entries.len() == 1 {
        return ids[0].clone();
    } else {
        let mut latest = entries[0];
        for entry in &entries[1..] {
            if last_seen(entry) > last_seen(latest) {
                latest = entry;
            }
        }
        entry_id(latest)
    };
    let others: Vec<&String> = ids.iter().filter(|id| **id != chosen).collect();
    if !others.is_empty() {
        let listed = std::iter::once(&chosen)
            .chain(others)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        crate::output::write_stderr(&format!(
            "[ecc] {} has project ids {listed}; using {chosen}. Inspect with instinct-cli.py projects; do not merge live project storage. The merge command removes the source directory.\n",
            project_root.display()
        ));
    }
    chosen
}

fn canonical_project_root(root: &str) -> String {
    if !Path::new(root).is_absolute() {
        return String::new();
    }
    fs::canonicalize(root)
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

fn resolve_project_root(cwd: &Path, env: &Env) -> Option<PathBuf> {
    if let Some(dir) = env.get("CLAUDE_PROJECT_DIR").filter(|v| !v.is_empty()) {
        if Path::new(dir).exists() {
            return Some(root::resolve(&root::cwd(), Path::new(dir)));
        }
    }
    let top = run_git(&["rev-parse", "--show-toplevel"], cwd, env);
    (!top.is_empty()).then(|| root::resolve(&root::cwd(), Path::new(&top)))
}

fn registry_values(env: &Env) -> Result<Vec<Value>, String> {
    let path = homunculus_dir(env).join("projects.json");
    let registry = read_file(&path)
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or_else(|| json!({}));
    match registry {
        Value::Null => Err("Cannot convert undefined or null to object".to_string()),
        Value::Object(map) => Ok(map.into_iter().map(|(_, v)| v).collect()),
        Value::Array(items) => Ok(items),
        _ => Ok(Vec::new()),
    }
}

fn resolve_project_context(cwd: &Path, env: &Env) -> Result<ProjectContext, String> {
    let Some(project_root) = resolve_project_root(cwd, env) else {
        let project_dir = homunculus_dir(env);
        ensure_dir(&project_dir)?;
        return Ok(ProjectContext {
            project_dir,
            alias_ids: Vec::new(),
        });
    };
    let values = registry_values(env)?;
    let canonical = canonical_project_root(&project_root.display().to_string());
    let entries: Vec<&Value> = values
        .iter()
        .filter(|entry| js_truthy(entry))
        .filter(|entry| {
            entry
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(is_safe_project_id)
        })
        .filter(|entry| {
            !canonical.is_empty()
                && entry
                    .get("root")
                    .and_then(Value::as_str)
                    .is_some_and(|r| canonical_project_root(r) == canonical)
        })
        .collect();
    let project_id = if entries.is_empty() {
        compute_project_id(&project_root, env)
    } else {
        pick_root_project_id(&entries, &project_root, env)
    };
    let project_dir = homunculus_dir(env).join("projects").join(&project_id);
    ensure_dir(&project_dir)?;
    let mut alias_ids: Vec<String> = Vec::new();
    for id in entries.iter().map(|e| entry_id(e)) {
        if id != project_id && !alias_ids.contains(&id) {
            alias_ids.push(id);
        }
    }
    Ok(ProjectContext {
        project_dir,
        alias_ids,
    })
}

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
        let context = resolve_project_context(&cwd, env)?;
        let mut dirs = vec![context.project_dir];
        for id in context.alias_ids.iter().filter(|id| is_safe_project_id(id)) {
            dirs.push(homunculus_dir(env).join("projects").join(id));
        }
        for dir in dirs {
            if has_lease(&dir, session_id)? {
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

fn hook_session_id(raw: &str, env: &Env) -> String {
    let from_input = serde_json::from_str::<Value>(raw)
        .ok()
        .filter(Value::is_object)
        .and_then(|input| {
            input
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    [
        from_input,
        env.get("ECC_SESSION_ID").cloned(),
        env.get("CLAUDE_SESSION_ID").cloned(),
    ]
    .into_iter()
    .flatten()
    .find(|v| !js_trim(v).is_empty())
    .unwrap_or_default()
}

fn coerce_number(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Object(_) => f64::NAN,
        other => js_number(&js_string(other).unwrap_or_default()),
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
    let parsed = match serde_json::from_str::<Value>(&content) {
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
    let parsed = serde_json::from_str::<Value>(ctx.raw).ok();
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
