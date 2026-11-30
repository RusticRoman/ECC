use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::output::write_stderr;
use crate::{root, Env};

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub struct ProjectContext {
    pub project_root: String,
    pub project_dir: PathBuf,
    pub is_global: bool,
}

pub fn sha256_hex(input: &str) -> String {
    Sha256::digest(input.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn non_empty<'a>(env: &'a Env, key: &str) -> Option<&'a str> {
    env.get(key).map(String::as_str).filter(|v| !v.is_empty())
}

pub fn homunculus_dir(env: &Env) -> PathBuf {
    if let Some(value) = non_empty(env, "CLV2_HOMUNCULUS_DIR") {
        if Path::new(value).is_absolute() {
            return root::normalize(Path::new(value));
        }
        write_stderr(&format!(
            "[ecc] CLV2_HOMUNCULUS_DIR={value} is not absolute; ignoring\n"
        ));
    }
    if let Some(value) = non_empty(env, "XDG_DATA_HOME") {
        if Path::new(value).is_absolute() {
            return root::normalize(&Path::new(value).join("ecc-homunculus"));
        }
        write_stderr(&format!(
            "[ecc] XDG_DATA_HOME={value} is not absolute; ignoring\n"
        ));
    }
    root::home_dir(env)
        .join(".local")
        .join("share")
        .join("ecc-homunculus")
}

pub fn node_error(error: &std::io::Error, syscall: &str, path: &Path) -> String {
    let (code, text) = match error.raw_os_error() {
        Some(libc::ENOENT) => ("ENOENT", "no such file or directory"),
        Some(libc::ENOTDIR) => ("ENOTDIR", "not a directory"),
        Some(libc::EACCES) => ("EACCES", "permission denied"),
        Some(libc::EPERM) => ("EPERM", "operation not permitted"),
        Some(libc::EEXIST) => ("EEXIST", "file already exists"),
        Some(libc::EISDIR) => ("EISDIR", "illegal operation on a directory"),
        Some(libc::EROFS) => ("EROFS", "read-only file system"),
        _ => return error.to_string(),
    };
    format!("{code}: {text}, {syscall} '{}'", path.display())
}

pub fn ensure_dir(path: &Path) -> Result<(), String> {
    if path.exists() {
        return Ok(());
    }
    match fs::create_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(format!(
            "Failed to create directory '{}': {}",
            path.display(),
            node_error(&e, "mkdir", path)
        )),
    }
}

pub fn git_output(args: &[&str], cwd: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn run_git(args: &[&str], cwd: &Path) -> String {
    git_output(args, cwd).unwrap_or_default()
}

fn resolve_project_root(env: &Env, cwd: &Path) -> String {
    if let Some(value) = non_empty(env, "CLAUDE_PROJECT_DIR") {
        if Path::new(value).exists() {
            return root::resolve(cwd, Path::new(value)).display().to_string();
        }
    }
    let git_root = run_git(&["rev-parse", "--show-toplevel"], cwd);
    if git_root.is_empty() {
        return String::new();
    }
    root::resolve(cwd, Path::new(&git_root))
        .display()
        .to_string()
}

fn strip_credentials(url: &str) -> String {
    Regex::new(r"://[^@]+@")
        .expect("regex")
        .replace(url, "://")
        .into_owned()
}

fn normalize_remote(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    let scp = Regex::new(r"^[^@/:]+@[^:/]+:").expect("regex");
    let is_network = !url.starts_with("file://") && (url.contains("://") || scp.is_match(url));
    let stripped = strip_credentials(url);
    let no_scheme = Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]*://")
        .expect("regex")
        .replace(&stripped, "")
        .into_owned();
    let no_scp = Regex::new(r"^[^@/:]+@([^:/]+):")
        .expect("regex")
        .replace(&no_scheme, "$1/")
        .into_owned();
    let no_git = Regex::new(r"\.git/?$")
        .expect("regex")
        .replace(&no_scp, "")
        .into_owned();
    let trimmed = no_git.trim_end_matches('/').to_string();
    if is_network {
        trimmed.to_lowercase()
    } else {
        trimmed
    }
}

fn main_worktree(project_root: &Path) -> String {
    run_git(&["worktree", "list", "--porcelain"], project_root)
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .find_map(|l| l.strip_prefix("worktree "))
        .unwrap_or("")
        .to_string()
}

fn compute_project_id(project_root: &str) -> String {
    let root_path = Path::new(project_root);
    let remote = strip_credentials(&run_git(&["remote", "get-url", "origin"], root_path));
    let normalized = normalize_remote(&remote);
    let input = if !normalized.is_empty() {
        normalized
    } else if !remote.is_empty() {
        remote
    } else {
        let main = main_worktree(root_path);
        if main.is_empty() {
            project_root.to_string()
        } else {
            main
        }
    };
    sha256_hex(&input)[..12].to_string()
}

fn is_safe_project_id(id: &str) -> bool {
    id.encode_utf16().count() <= 128
        && Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
            .expect("regex")
            .is_match(id)
        && !id.contains("..")
}

fn canonical_root(root: Option<&Value>) -> String {
    let Some(Value::String(root)) = root else {
        return String::new();
    };
    if !Path::new(root).is_absolute() {
        return String::new();
    }
    fs::canonicalize(root)
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

fn last_seen(entry: &Value) -> f64 {
    let parsed = js_date_parse(entry.get("last_seen").unwrap_or(&Value::Null));
    if parsed.is_nan() {
        0.0
    } else {
        parsed
    }
}

fn pick_root_project_id(entries: &[&Value], project_root: &str, env: &Env) -> String {
    let computed = compute_project_id(project_root);
    let mut ids: Vec<String> = Vec::new();
    for entry in entries {
        let id = entry["id"].as_str().unwrap_or("").to_string();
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
        latest["id"].as_str().unwrap_or("").to_string()
    };
    let others: Vec<&String> = ids.iter().filter(|id| **id != chosen).collect();
    if !others.is_empty() {
        let listed: Vec<&str> = std::iter::once(chosen.as_str())
            .chain(others.iter().map(|s| s.as_str()))
            .collect();
        write_stderr(&format!(
            "[ecc] {project_root} has project ids {}; using {chosen}. Inspect with instinct-cli.py projects; do not merge live project storage. The merge command removes the source directory.\n",
            listed.join(", ")
        ));
    }
    chosen
}

pub fn resolve_project_context(env: &Env, cwd: &Path) -> Result<ProjectContext, String> {
    let project_root = resolve_project_root(env, cwd);
    if project_root.is_empty() {
        let project_dir = homunculus_dir(env);
        ensure_dir(&project_dir)?;
        return Ok(ProjectContext {
            project_root,
            project_dir,
            is_global: true,
        });
    }
    let registry = fs::read(homunculus_dir(env).join("projects.json"))
        .ok()
        .and_then(|b| serde_json::from_str::<Value>(&String::from_utf8_lossy(&b)).ok())
        .unwrap_or(Value::Null);
    let values: Vec<&Value> = match &registry {
        Value::Object(map) => map.values().collect(),
        Value::Array(items) => items.iter().collect(),
        _ => Vec::new(),
    };
    let canonical = canonical_root(Some(&Value::String(project_root.clone())));
    let entries: Vec<&Value> = values
        .into_iter()
        .filter(|entry| {
            entry["id"].as_str().is_some_and(is_safe_project_id)
                && !canonical.is_empty()
                && canonical_root(entry.get("root")) == canonical
        })
        .collect();
    let project_id = if entries.is_empty() {
        compute_project_id(&project_root)
    } else {
        pick_root_project_id(&entries, &project_root, env)
    };
    let project_dir = homunculus_dir(env).join("projects").join(project_id);
    ensure_dir(&project_dir)?;
    Ok(ProjectContext {
        project_root,
        project_dir,
        is_global: false,
    })
}

pub fn resolve_hook_session_id(raw: &str, env: &Env) -> String {
    let from_input = serde_json::from_str::<Value>(raw)
        .ok()
        .filter(Value::is_object)
        .and_then(|v| v.get("session_id").cloned());
    let candidates = [
        from_input.and_then(|v| v.as_str().map(str::to_string)),
        env.get("ECC_SESSION_ID").cloned(),
        env.get("CLAUDE_SESSION_ID").cloned(),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|v| !v.trim().is_empty())
        .unwrap_or_default()
}

pub fn sanitize_session_id(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let has_non_ascii = raw.chars().any(|c| c as u32 > 0x7f);
    let normalized = raw.trim_start_matches('.');
    let replaced = Regex::new(r"[^a-zA-Z0-9_-]")
        .expect("regex")
        .replace_all(normalized, "-");
    let collapsed = Regex::new(r"-{2,}")
        .expect("regex")
        .replace_all(&replaced, "-");
    let sanitized = collapsed.trim_matches('-');
    if !sanitized.is_empty() {
        let suffix = &sha256_hex(normalized)[..6];
        if RESERVED.contains(&sanitized.to_uppercase().as_str()) || has_non_ascii {
            return Some(format!("{sanitized}-{suffix}"));
        }
        return Some(sanitized.to_string());
    }
    let meaningful = Regex::new(r"[\s\p{P}]")
        .expect("regex")
        .replace_all(normalized, "");
    if meaningful.is_empty() {
        return None;
    }
    Some(sha256_hex(normalized)[..8].to_string())
}

pub fn write_session_lease(
    context: &ProjectContext,
    session_id: &str,
    cwd: &Path,
) -> Result<(), String> {
    let lease_dir = context.project_dir.join(".observer-sessions");
    let lease_file = lease_dir.join(format!("{session_id}.json"));
    ensure_dir(&lease_dir)?;
    let payload = format!(
        "{{\n  \"sessionId\": {},\n  \"cwd\": {},\n  \"pid\": {},\n  \"updatedAt\": {},\n  \"hook\": \"SessionStart\",\n  \"projectRoot\": {}\n}}\n",
        Value::from(session_id),
        Value::from(cwd.display().to_string()),
        std::process::id(),
        Value::from(iso_now()),
        Value::from(context.project_root.clone())
    );
    fs::write(&lease_file, payload).map_err(|e| node_error(&e, "open", &lease_file))
}

pub fn iso_now() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn js_date_parse(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Null => 0.0,
        Value::String(s) => parse_iso(s.trim()).unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

fn parse_iso(s: &str) -> Option<f64> {
    let re = Regex::new(
        r"^(\d{4})(?:-(\d{2})(?:-(\d{2}))?)?(?:[T ](\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,9}))?)?)?(Z|[+-]\d{2}:?\d{2})?$",
    )
    .expect("regex");
    let caps = re.captures(s)?;
    let num = |i: usize, default: i64| {
        caps.get(i)
            .map(|m| m.as_str().parse::<i64>().unwrap_or(default))
            .unwrap_or(default)
    };
    let (y, mo, d) = (num(1, 0), num(2, 1), num(3, 1));
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let (h, mi, sec) = (num(4, 0), num(5, 0), num(6, 0));
    if h > 24 || mi > 59 || sec > 59 {
        return None;
    }
    let frac = caps
        .get(7)
        .map(|m| format!("{:0<3}", &m.as_str()[..m.as_str().len().min(3)]))
        .and_then(|f| f.parse::<i64>().ok())
        .unwrap_or(0);
    let offset_min = match caps.get(8).map(|m| m.as_str()) {
        None | Some("Z") => 0,
        Some(tz) => {
            let sign = if tz.starts_with('-') { -1 } else { 1 };
            let digits: String = tz[1..].chars().filter(char::is_ascii_digit).collect();
            sign * (digits[..2].parse::<i64>().ok()? * 60 + digits[2..].parse::<i64>().ok()?)
        }
    };
    let days = days_from_civil(y, mo, d);
    let ms = ((days * 24 + h) * 60 + mi - offset_min) * 60_000 + sec * 1000 + frac;
    Some(ms as f64)
}

pub fn unique_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .collect()
}
