use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::flags::{js_string, js_truthy};
use crate::node_fallback::run_command;
use crate::output::write_stderr;
use crate::root;
use crate::watchdog;
use crate::{Env, HookCtx};

pub const SUMMARY_START_MARKER: &str = "<!-- ECC:SUMMARY:START -->";
pub const SUMMARY_END_MARKER: &str = "<!-- ECC:SUMMARY:END -->";
const LEGACY_HOOK_BUDGET_MS: u64 = 30_000;
const WINDOWS_RESERVED_SESSION_IDS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

static ANSI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b(?:\[[0-9;?]*[A-Za-z]|\][^\x07\x1b]*(?:\x07|\x1b\\)|\([A-Z]|[A-Z])").unwrap()
});
static UNSAFE_ID_CHARS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-zA-Z0-9_-]+").unwrap());
static DASH_RUNS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-{2,}").unwrap());
static SPACE_OR_PUNCT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\s\p{P}\x{FEFF}]").unwrap());

pub fn log(message: &str) {
    write_stderr(&format!("{message}\n"));
}

pub fn sha256_hex(input: &str) -> String {
    Sha256::digest(input.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn sanitize_session_id(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let has_non_ascii = raw.chars().any(|c| c as u32 > 0x7f);
    let normalized = raw.trim_start_matches('.');
    let replaced = UNSAFE_ID_CHARS.replace_all(normalized, "-");
    let collapsed = DASH_RUNS.replace_all(&replaced, "-");
    let sanitized = collapsed.trim_matches('-');
    if !sanitized.is_empty() {
        let reserved = WINDOWS_RESERVED_SESSION_IDS.contains(&sanitized.to_uppercase().as_str());
        if !reserved && !has_non_ascii {
            return Some(sanitized.to_string());
        }
        return Some(format!("{sanitized}-{}", &sha256_hex(normalized)[..6]));
    }
    if SPACE_OR_PUNCT.replace_all(normalized, "").is_empty() {
        return None;
    }
    Some(sha256_hex(normalized)[..8].to_string())
}

pub fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{FEFF}')
}

pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn utf16_prefix(text: &str, units: usize) -> String {
    let encoded: Vec<u16> = text.encode_utf16().take(units).collect();
    String::from_utf16_lossy(&encoded)
}

pub fn utf16_suffix(text: &str, units: usize) -> String {
    let encoded: Vec<u16> = text.encode_utf16().collect();
    let start = encoded.len().saturating_sub(units);
    String::from_utf16_lossy(&encoded[start..])
}

pub fn js_number(text: &str) -> f64 {
    let trimmed = js_trim(text);
    if trimmed.is_empty() {
        return 0.0;
    }
    let lower = trimmed.to_ascii_lowercase();
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = lower.strip_prefix(prefix) {
            return u128::from_str_radix(digits, radix)
                .map(|v| v as f64)
                .unwrap_or(f64::NAN);
        }
    }
    let unsigned = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    match unsigned {
        "Infinity" => {
            return if trimmed.starts_with('-') {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            }
        }
        rest if rest
            .chars()
            .any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E') =>
        {
            return f64::NAN
        }
        _ => {}
    }
    trimmed.parse::<f64>().unwrap_or(f64::NAN)
}

pub fn is_safe_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0
}

pub fn js_parse_int(text: &str) -> Option<i64> {
    let trimmed = js_trim(text);
    let (negative, rest) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let value = digits.parse::<i64>().unwrap_or(i64::MAX);
    Some(if negative { -value } else { value })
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

fn broken_down(local: bool) -> (LocalTime, u64) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        if local {
            libc::localtime_r(&secs, &mut tm);
        } else {
            libc::gmtime_r(&secs, &mut tm);
        }
    }
    (
        LocalTime {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec as u32,
        },
        u64::from(now.subsec_millis()),
    )
}

pub fn local_now() -> LocalTime {
    broken_down(true).0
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

pub fn iso_now() -> String {
    let (t, millis) = broken_down(false);
    format!(
        "{}T{}:{:02}.{millis:03}Z",
        date_string(&t),
        time_string(&t),
        t.second
    )
}

pub fn read_file(path: &Path) -> Option<String> {
    fs::read(path)
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

pub fn ensure_dir(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        return Ok(());
    }
    match fs::create_dir_all(dir) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => Err(format!(
            "Failed to create directory '{}': {error}",
            dir.display()
        )),
        _ => Ok(()),
    }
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

pub fn realpath_or(path: &str) -> String {
    fs::canonicalize(path)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.to_string())
}

pub fn base_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn strip_ansi(text: &str) -> String {
    ANSI.replace_all(text, "").into_owned()
}

pub fn git(args: &[&str], cwd: Option<&Path>, env: &Env) -> Option<String> {
    let mut command = Command::new("git");
    command
        .args(args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let outcome = run_command(command, "git", b"", None);
    if outcome.error.is_some() || outcome.status != Some(0) {
        return None;
    }
    Some(js_trim(&String::from_utf8_lossy(&outcome.stdout)).to_string())
}

pub fn project_name(env: &Env) -> Option<String> {
    if let Some(top) = git(&["rev-parse", "--show-toplevel"], None, env) {
        let name = base_name(&top);
        if !name.is_empty() {
            return Some(name);
        }
    }
    Some(base_name(&root::cwd().display().to_string())).filter(|n| !n.is_empty())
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
        .map(|v| js_number(v))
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
