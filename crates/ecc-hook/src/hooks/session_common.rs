use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::common::fs::ensure_dir;
use crate::common::js::string_to_number;
use crate::flags::{js_string, js_truthy};
use crate::output::write_stderr;
use crate::root;
use crate::watchdog;
use crate::{Env, HookCtx, HookResult};

pub const SUMMARY_START_MARKER: &str = "<!-- ECC:SUMMARY:START -->";
pub const SUMMARY_END_MARKER: &str = "<!-- ECC:SUMMARY:END -->";
const LEGACY_HOOK_BUDGET_MS: u64 = 30_000;

pub fn log(message: &str) {
    write_stderr(&format!("{message}\n"));
}

pub fn is_safe_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0
}

pub fn js_text(value: Option<&Value>) -> String {
    value
        .filter(|v| js_truthy(v))
        .and_then(js_string)
        .unwrap_or_default()
}

pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

pub fn local_now() -> LocalTime {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    LocalTime {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
    }
}

pub fn date_string(t: &LocalTime) -> String {
    format!("{:04}-{:02}-{:02}", t.year, t.month, t.day)
}

pub fn time_string(t: &LocalTime) -> String {
    format!("{:02}:{:02}", t.hour, t.minute)
}

pub fn datetime_string(t: &LocalTime) -> String {
    format!("{} {}:{:02}", date_string(t), time_string(t), t.second)
}

fn parent_of(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("."))
}

pub fn write_file(path: &Path, content: &str) -> Result<(), String> {
    ensure_dir(parent_of(path))?;
    fs::write(path, content).map_err(|e| e.to_string())
}

pub fn append_file(path: &Path, content: &str) -> Result<(), String> {
    ensure_dir(parent_of(path))?;
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(content.as_bytes()))
        .map_err(|e| e.to_string())
}

pub fn base_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn agent_data_home(env: &Env) -> PathBuf {
    let mut warnings = String::new();
    let home = root::resolve_agent_data_home(env, &mut warnings);
    write_stderr(&warnings);
    home
}

pub fn sessions_dir(env: &Env) -> PathBuf {
    agent_data_home(env).join("session-data")
}

pub fn find_session_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(PathBuf, f64)> = entries
        .flatten()
        .filter(|entry| entry.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .ends_with("-session.tmp")
        })
        .filter_map(|entry| {
            let modified = fs::metadata(entry.path()).ok()?.modified().ok()?;
            let mtime = modified
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs_f64() * 1000.0)
                .unwrap_or(0.0);
            Some((entry.path(), mtime))
        })
        .collect();
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    found.into_iter().map(|(path, _)| path).collect()
}

pub fn lifecycle_env(ctx: &HookCtx) -> Option<Env> {
    let now = watchdog::now_ms();
    let inherited = ctx
        .env
        .get("ECC_HOOK_DEADLINE_MS")
        .map(|v| string_to_number(v))
        .filter(|d| is_safe_integer(*d) && *d > 0.0);
    let own = now + LEGACY_HOOK_BUDGET_MS;
    let deadline = inherited.map_or(own, |d| own.min(d as u64));
    if deadline <= now {
        log(&format!(
            "[Hook] lifecycle time budget exhausted for {}; skipping legacy hook",
            ctx.hook_id
        ));
        return None;
    }
    let mut env = ctx.env.clone();
    env.insert("ECC_HOOK_ID".to_string(), ctx.hook_id.to_string());
    env.insert(
        "ECC_HOOK_INPUT_TRUNCATED".to_string(),
        if ctx.truncated { "1" } else { "0" }.to_string(),
    );
    env.insert("ECC_HOOK_DEADLINE_MS".to_string(), deadline.to_string());
    Some(env)
}

pub fn replace_summary_block(content: &str, block: &str) -> Option<String> {
    let start = content.find(SUMMARY_START_MARKER)?;
    let end_search = start + SUMMARY_START_MARKER.len();
    let end = content[end_search..].find(SUMMARY_END_MARKER)? + end_search;
    Some(format!(
        "{}{block}{}",
        &content[..start],
        &content[end + SUMMARY_END_MARKER.len()..]
    ))
}

pub fn run_lifecycle(
    ctx: &HookCtx,
    label: &str,
    main: fn(&HookCtx, &Env) -> Result<(), String>,
) -> HookResult {
    let Some(env) = lifecycle_env(ctx) else {
        return HookResult::Empty;
    };
    if let Err(message) = main(ctx, &env) {
        log(&format!("[{label}] Error: {message}"));
    }
    HookResult::Empty
}
