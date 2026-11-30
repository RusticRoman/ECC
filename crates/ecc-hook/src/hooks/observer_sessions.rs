use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use regex::Regex;

use crate::hooks::js_json::{date_parse, is_js_space, js_trim, sha256_hex, JsError, Json};
use crate::output::write_stderr;
use crate::root;
use crate::Env;

const WINDOWS_RESERVED_SESSION_IDS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub struct Context {
    pub project_id: String,
    pub project_dir: PathBuf,
    pub alias_project_ids: Vec<String>,
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static regex"))
}

fn os_home(env: &Env) -> PathBuf {
    env.get("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn homunculus_dir(env: &Env) -> PathBuf {
    if let Some(value) = env.get("CLV2_HOMUNCULUS_DIR").filter(|v| !v.is_empty()) {
        if Path::new(value).is_absolute() {
            return PathBuf::from(value);
        }
        write_stderr(&format!(
            "[ecc] CLV2_HOMUNCULUS_DIR={value} is not absolute; ignoring\n"
        ));
    }
    if let Some(value) = env.get("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        if Path::new(value).is_absolute() {
            return root::normalize(&Path::new(value).join("ecc-homunculus"));
        }
        write_stderr(&format!(
            "[ecc] XDG_DATA_HOME={value} is not absolute; ignoring\n"
        ));
    }
    root::normalize(&os_home(env).join(".local/share/ecc-homunculus"))
}

fn projects_dir(env: &Env) -> PathBuf {
    root::normalize(&homunculus_dir(env).join("projects"))
}

fn run_git(args: &[&str], cwd: &Path) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(out) if out.status.success() => {
            js_trim(&String::from_utf8_lossy(&out.stdout)).to_string()
        }
        _ => String::new(),
    }
}

fn strip_remote_credentials(url: &str) -> String {
    static CREDS: OnceLock<Regex> = OnceLock::new();
    regex(&CREDS, r"://[^@]+@").replace(url, "://").into_owned()
}

pub fn normalize_remote_url(url: &str) -> String {
    static SCP: OnceLock<Regex> = OnceLock::new();
    static SCP_REPLACE: OnceLock<Regex> = OnceLock::new();
    static SCHEME: OnceLock<Regex> = OnceLock::new();
    static GIT_SUFFIX: OnceLock<Regex> = OnceLock::new();
    static TRAILING: OnceLock<Regex> = OnceLock::new();
    if url.is_empty() {
        return String::new();
    }
    let is_network = !url.starts_with("file://")
        && (url.contains("://") || regex(&SCP, r"^[^@/:]+@[^:/]+:").is_match(url));
    let stripped = strip_remote_credentials(url);
    let no_scheme = regex(&SCHEME, r"^[A-Za-z][A-Za-z0-9+.\-]*://").replace(&stripped, "");
    let scp = regex(&SCP_REPLACE, r"^[^@/:]+@([^:/]+):").replace(&no_scheme, "$1/");
    let no_git = regex(&GIT_SUFFIX, r"\.git/?$").replace(&scp, "");
    let normalized = regex(&TRAILING, r"/+$").replace(&no_git, "").into_owned();
    if is_network {
        normalized.to_lowercase()
    } else {
        normalized
    }
}

fn resolve_project_root(env: &Env) -> Option<PathBuf> {
    let cwd = root::cwd();
    if let Some(dir) = env.get("CLAUDE_PROJECT_DIR").filter(|v| !v.is_empty()) {
        if Path::new(dir).exists() {
            return Some(root::resolve(&cwd, Path::new(dir)));
        }
    }
    let git_root = run_git(&["rev-parse", "--show-toplevel"], &cwd);
    (!git_root.is_empty()).then(|| root::resolve(&cwd, Path::new(&git_root)))
}

fn main_worktree_root(project_root: &Path) -> String {
    run_git(&["worktree", "list", "--porcelain"], project_root)
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .find_map(|line| line.strip_prefix("worktree "))
        .unwrap_or_default()
        .to_string()
}

fn compute_project_id(project_root: &Path) -> String {
    let remote = strip_remote_credentials(&run_git(&["remote", "get-url", "origin"], project_root));
    let normalized = normalize_remote_url(&remote);
    let input = if !normalized.is_empty() {
        normalized
    } else if !remote.is_empty() {
        remote
    } else {
        let main = main_worktree_root(project_root);
        if main.is_empty() {
            project_root.to_string_lossy().into_owned()
        } else {
            main
        }
    };
    sha256_hex(input.as_bytes())[..12].to_string()
}

fn has_observer_data(project_id: &str, env: &Env) -> bool {
    projects_dir(env)
        .join(project_id)
        .join("instincts")
        .exists()
}

fn is_safe_project_id(id: &str) -> bool {
    static SAFE: OnceLock<Regex> = OnceLock::new();
    id.encode_utf16().count() <= 128
        && regex(&SAFE, r"^[A-Za-z0-9][A-Za-z0-9._\-]*$").is_match(id)
        && !id.contains("..")
}

fn unique(ids: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

fn last_seen(entry: &Json) -> f64 {
    let text = match entry.get("last_seen") {
        Some(value) if value.truthy() => value.to_js_string(),
        _ => String::new(),
    };
    date_parse(&text).filter(|n| *n != 0.0).unwrap_or(0.0)
}

fn entry_id(entry: &Json) -> String {
    entry
        .get("id")
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string()
}

fn pick_root_project_id(entries: &[&Json], project_root: &Path, env: &Env) -> String {
    let computed = compute_project_id(project_root);
    let ids = unique(entries.iter().map(|e| entry_id(e)));
    let chosen = if ids.contains(&computed) || has_observer_data(&computed, env) {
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
        let all: Vec<&str> = std::iter::once(chosen.as_str())
            .chain(others.iter().map(|s| s.as_str()))
            .collect();
        write_stderr(&format!(
            "[ecc] {} has project ids {}; using {chosen}. Inspect with instinct-cli.py projects; do not merge live project storage. The merge command removes the source directory.\n",
            project_root.display(),
            all.join(", ")
        ));
    }
    chosen
}

fn canonical_project_root(value: Option<&Json>) -> Option<PathBuf> {
    let text = value?.as_str()?;
    if !Path::new(text).is_absolute() {
        return None;
    }
    fs::canonicalize(text).ok()
}

fn ensure_dir(dir: &Path) -> Result<(), JsError> {
    if dir.exists() {
        return Ok(());
    }
    match fs::create_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(JsError::plain(&format!(
            "Failed to create directory '{}': {}",
            dir.display(),
            JsError::io(&e, "mkdir", dir).message
        ))),
    }
}

fn read_registry(env: &Env) -> Json {
    let path = homunculus_dir(env).join("projects.json");
    fs::read(&path)
        .ok()
        .and_then(|bytes| Json::parse(&String::from_utf8_lossy(&bytes)))
        .unwrap_or(Json::Obj(Vec::new()))
}

pub fn resolve_project_context(env: &Env) -> Result<Context, JsError> {
    let Some(project_root) = resolve_project_root(env) else {
        let project_dir = homunculus_dir(env);
        ensure_dir(&project_dir)?;
        return Ok(Context {
            project_id: "global".to_string(),
            project_dir,
            alias_project_ids: Vec::new(),
        });
    };
    let registry = read_registry(env);
    let canonical_root = fs::canonicalize(&project_root).ok();
    let values: Vec<&Json> = match &registry {
        Json::Null => return Err(JsError::plain("Cannot convert undefined or null to object")),
        Json::Obj(entries) => entries.iter().map(|(_, v)| v).collect(),
        Json::Arr(items) => items.iter().collect(),
        _ => Vec::new(),
    };
    let root_entries: Vec<&Json> = values
        .into_iter()
        .filter(|entry| {
            entry.truthy()
                && entry
                    .get("id")
                    .and_then(Json::as_str)
                    .is_some_and(is_safe_project_id)
                && canonical_root.is_some()
                && canonical_project_root(entry.get("root")) == canonical_root
        })
        .collect();
    let project_id = if root_entries.is_empty() {
        compute_project_id(&project_root)
    } else {
        pick_root_project_id(&root_entries, &project_root, env)
    };
    let project_dir = projects_dir(env).join(&project_id);
    ensure_dir(&project_dir)?;
    let alias_project_ids = unique(root_entries.iter().map(|e| entry_id(e)))
        .into_iter()
        .filter(|id| *id != project_id)
        .collect();
    Ok(Context {
        project_id,
        project_dir,
        alias_project_ids,
    })
}

pub fn alias_contexts(context: &Context, env: &Env) -> Vec<Context> {
    unique(
        context
            .alias_project_ids
            .iter()
            .filter(|id| is_safe_project_id(id))
            .cloned(),
    )
    .into_iter()
    .map(|project_id| Context {
        project_dir: projects_dir(env).join(&project_id),
        project_id,
        alias_project_ids: Vec::new(),
    })
    .collect()
}

pub fn sanitize_session_id(raw: &str) -> Option<String> {
    static PUNCT: OnceLock<Regex> = OnceLock::new();
    if raw.is_empty() {
        return None;
    }
    let has_non_ascii = raw.chars().any(|c| c as u32 > 0x7f);
    let normalized = raw.trim_start_matches('.');
    let mut replaced = String::new();
    for c in normalized.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            replaced.push(c);
        } else {
            replaced.push_str(&"-".repeat(c.len_utf16()));
        }
    }
    let mut collapsed = String::new();
    for c in replaced.chars() {
        if !(c == '-' && collapsed.ends_with('-')) {
            collapsed.push(c);
        }
    }
    let sanitized = collapsed.trim_matches('-');
    if !sanitized.is_empty() {
        let suffix = &sha256_hex(normalized.as_bytes())[..6];
        let upper = sanitized.to_uppercase();
        if WINDOWS_RESERVED_SESSION_IDS.contains(&upper.as_str()) || has_non_ascii {
            return Some(format!("{sanitized}-{suffix}"));
        }
        return Some(sanitized.to_string());
    }
    let without_punct = regex(&PUNCT, r"\p{P}").replace_all(normalized, "");
    if without_punct.chars().all(is_js_space) {
        return None;
    }
    Some(sha256_hex(normalized.as_bytes())[..8].to_string())
}

fn lease_dir(context: &Context) -> PathBuf {
    context.project_dir.join(".observer-sessions")
}

pub fn remove_session_lease(context: &Context, session_id: &str) {
    if let Some(id) = sanitize_session_id(session_id) {
        let _ = fs::remove_file(lease_dir(context).join(format!("{id}.json")));
    }
}

pub fn count_session_leases(context: &Context) -> Result<usize, JsError> {
    let dir = lease_dir(context);
    if !dir.exists() {
        return Ok(0);
    }
    let listing = fs::read_dir(&dir).map_err(|e| JsError::io(&e, "scandir", &dir))?;
    Ok(listing
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".json"))
        .count())
}

fn rm_force(path: &Path) -> Result<(), JsError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(JsError::io(&e, "rm", path)),
    }
}

fn signal(pid: &str, sig: libc::c_int) -> bool {
    match pid.parse::<i32>() {
        Ok(pid) if pid > 0 => unsafe { libc::kill(pid, sig) == 0 },
        _ => false,
    }
}

pub fn stop_observer(context: &Context) -> Result<bool, JsError> {
    let pid_file = context.project_dir.join(".observer.pid");
    if !pid_file.exists() {
        return Ok(false);
    }
    let bytes = fs::read(&pid_file).map_err(|e| JsError::io(&e, "read", &pid_file))?;
    let text = String::from_utf8_lossy(&bytes);
    let pid = js_trim(&text);
    let numeric = !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit());
    if !numeric || pid == "0" || pid == "1" {
        rm_force(&pid_file)?;
        return Ok(false);
    }
    let pid = pid.trim_start_matches('0');
    if !signal(pid, 0) {
        rm_force(&pid_file)?;
        return Ok(false);
    }
    if !signal(pid, libc::SIGTERM) {
        return Ok(false);
    }
    rm_force(&pid_file)?;
    rm_force(&context.project_dir.join(".observer-signal-counter"))?;
    Ok(true)
}
