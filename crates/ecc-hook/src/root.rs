use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::Env;

pub(crate) const LAUNCHER: &str = "bin/ecc-hook";

const PLUGIN_ROOT_SEGMENTS: [&[&str]; 6] = [
    &["ecc"],
    &["ecc@ecc"],
    &["marketplaces", "ecc"],
    &["everything-claude-code"],
    &["everything-claude-code@everything-claude-code"],
    &["marketplaces", "everything-claude-code"],
];
const PLUGIN_CACHE_SLUGS: [&str; 2] = ["ecc", "everything-claude-code"];
const AGENT_DATA_HOME_ENV: &str = "ECC_AGENT_DATA_HOME";

pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                if !out.pop() {
                    out.push(Component::RootDir);
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

pub fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

pub fn resolve(base: &Path, target: &Path) -> PathBuf {
    if target.is_absolute() {
        normalize(target)
    } else {
        let base = if base.is_absolute() {
            base.to_path_buf()
        } else {
            cwd().join(base)
        };
        normalize(&base.join(target))
    }
}

pub fn home_dir(env: &Env) -> PathBuf {
    if let Some(home) = env.get("HOME").filter(|v| !v.trim().is_empty()) {
        return resolve(&cwd(), Path::new(home));
    }
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

pub fn os_home(env: &Env) -> PathBuf {
    env.get("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn is_wsl() -> bool {
    cfg!(target_os = "linux")
        && fs::read_to_string("/proc/version")
            .map(|v| v.to_lowercase().contains("microsoft"))
            .unwrap_or(false)
}

pub fn convert_windows_path_to_wsl(value: &str) -> String {
    let trimmed = value.trim();
    let bytes = trimmed.as_bytes();
    let windows = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\');
    if !windows {
        return trimmed.to_string();
    }
    format!(
        "/mnt/{}{}",
        (bytes[0] as char).to_ascii_lowercase(),
        trimmed[2..].replace('\\', "/")
    )
}

fn expand_config_dir(raw: &str, home: &Path) -> String {
    if raw == "~" {
        return home.display().to_string();
    }
    if raw.starts_with("~/") || raw.starts_with("~\\") {
        return home.join(&raw[2..]).display().to_string();
    }
    raw.to_string()
}

fn claude_dir(env: &Env) -> PathBuf {
    let home = os_home(env);
    let configured = env
        .get("CLAUDE_CONFIG_DIR")
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    let configured = if is_wsl() {
        convert_windows_path_to_wsl(&configured)
    } else {
        configured
    };
    let expanded = expand_config_dir(configured.trim(), &home);
    if expanded.is_empty() {
        home.join(".claude")
    } else {
        resolve(&cwd(), Path::new(&expanded))
    }
}

fn subdirectories(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .collect()
}

pub fn resolve_ecc_root(probe: Option<&str>, env: &Env) -> PathBuf {
    for key in [
        "CLAUDE_PLUGIN_ROOT",
        "ANTIGRAVITY_PLUGIN_ROOT",
        "GEMINI_PLUGIN_ROOT",
    ] {
        if let Some(v) = env.get(key).filter(|v| !v.is_empty()) {
            if !v.trim().is_empty() {
                return PathBuf::from(v.trim());
            }
            break;
        }
    }
    let home = os_home(env);
    let claude = claude_dir(env);
    let is_root = |dir: &Path| match probe {
        Some(p) => dir.join(p).exists(),
        None => {
            dir.join("scripts/lib/utils.js").exists()
                && dir.join("skills/continuous-learning-v2").exists()
        }
    };
    if is_root(&claude) {
        return claude;
    }
    let antigravity = home.join(".gemini/config/plugins/ecc");
    if is_root(&antigravity) {
        return antigravity;
    }
    for segments in PLUGIN_ROOT_SEGMENTS {
        let candidate = segments
            .iter()
            .fold(claude.join("plugins"), |acc, s| acc.join(s));
        if is_root(&candidate) {
            return candidate;
        }
    }
    for slug in PLUGIN_CACHE_SLUGS {
        let base = claude.join("plugins/cache").join(slug);
        for org in subdirectories(&base) {
            for version in subdirectories(&org) {
                if is_root(&version) {
                    return version;
                }
            }
        }
    }
    claude
}

fn inline_candidate(dir: &Path, env: &Env) -> Option<PathBuf> {
    if dir.join("scripts/lib/resolve-ecc-root.js").is_file() {
        Some(resolve_ecc_root(None, env))
    } else {
        None
    }
}

pub fn inline_resolve(env: &Env) -> PathBuf {
    if let Some(root) = ["CLAUDE_PLUGIN_ROOT", "ECC_PLUGIN_ROOT"]
        .iter()
        .filter_map(|key| env.get(*key))
        .map(|v| v.trim())
        .find(|v| !v.is_empty())
    {
        return PathBuf::from(root);
    }
    let base = claude_dir(env);
    if let Some(root) = inline_candidate(&base, env) {
        return root;
    }
    for segments in PLUGIN_ROOT_SEGMENTS {
        let candidate = segments
            .iter()
            .fold(base.join("plugins"), |acc, s| acc.join(s));
        if let Some(root) = inline_candidate(&candidate, env) {
            return root;
        }
    }
    for slug in PLUGIN_CACHE_SLUGS {
        let cache = base.join("plugins/cache").join(slug);
        for org in subdirectories(&cache) {
            for version in subdirectories(&org) {
                if let Some(root) = inline_candidate(&version, env) {
                    return root;
                }
            }
        }
    }
    base
}

pub fn exe_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let root = exe.parent()?.parent()?.parent()?.to_path_buf();
    root.join(LAUNCHER).is_file().then_some(root)
}

pub fn plugin_root(env: &Env) -> PathBuf {
    if let Some(root) = ["CLAUDE_PLUGIN_ROOT", "ECC_PLUGIN_ROOT"]
        .iter()
        .filter_map(|key| env.get(*key))
        .map(|v| v.trim())
        .find(|v| !v.is_empty())
    {
        return PathBuf::from(root);
    }
    exe_root().unwrap_or_else(|| inline_resolve(env))
}

pub fn expand_home_path(value: Option<&str>, base: Option<&Path>, env: &Env) -> Option<PathBuf> {
    let trimmed = value?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('~') {
        let remainder = rest.trim_start_matches(['/', '\\']);
        let home = home_dir(env);
        return Some(if remainder.is_empty() {
            home
        } else {
            normalize(&home.join(remainder))
        });
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Some(normalize(path));
    }
    let base = base.map(|b| resolve(&cwd(), b)).unwrap_or_else(cwd);
    Some(resolve(&base, path))
}

fn realpath_nearest_existing(target: &Path) -> Option<PathBuf> {
    let mut current = resolve(&cwd(), target);
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while fs::symlink_metadata(&current).is_err() {
        let Some(parent) = current.parent().map(Path::to_path_buf) else {
            break;
        };
        if parent == current {
            break;
        }
        if let Some(name) = current.file_name() {
            tail.insert(0, name.to_os_string());
        }
        current = parent;
    }
    let mut real = fs::canonicalize(&current).ok()?;
    for part in tail {
        real.push(part);
    }
    Some(real)
}

fn within_trusted_root(target: &Path, root: &Path) -> Option<PathBuf> {
    let real_root = realpath_nearest_existing(root)?;
    let real_target = realpath_nearest_existing(target)?;
    real_target.starts_with(&real_root).then_some(real_target)
}

fn cursor_default(env: &Env) -> PathBuf {
    home_dir(env).join(".cursor").join("ecc")
}

pub fn claude_default(env: &Env) -> PathBuf {
    expand_home_path(env.get("CLAUDE_CONFIG_DIR").map(String::as_str), None, env)
        .unwrap_or_else(|| home_dir(env).join(".claude"))
}

const UNSAFE_PROJECT_CONFIG: &str = "[ECC] Ignoring unsafe agent data project config: agentDataHome must stay within the default Cursor or Claude data directories. Use ECC_AGENT_DATA_HOME for an explicit trusted override.\n";

fn read_project_config_at(config_path: &Path, env: &Env, warnings: &mut String) -> Option<PathBuf> {
    if !config_path.exists() {
        return None;
    }
    let parsed = fs::read_to_string(config_path)
        .map_err(|e| e.to_string())
        .and_then(|t| crate::common::js::from_json_str::<Value>(&t).map_err(|e| e.to_string()));
    let parsed = match parsed {
        Ok(v) => v,
        Err(message) => {
            warnings.push_str(&format!(
                "[ECC] Failed to read or parse agent data config at {}: {}\n",
                config_path.display(),
                message
            ));
            return None;
        }
    };
    let object = parsed.as_object()?;
    let candidate = ["agentDataHome", "ECC_AGENT_DATA_HOME"]
        .iter()
        .filter_map(|k| object.get(*k))
        .find(|v| crate::flags::js_truthy(v))?
        .as_str()?;
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return None;
    }
    let anchored = trimmed.starts_with('~') || Path::new(trimmed).is_absolute();
    let traversal = trimmed.split(['/', '\\']).any(|s| s == "..");
    if !anchored || traversal {
        warnings.push_str(UNSAFE_PROJECT_CONFIG);
        return None;
    }
    let config_dir = resolve(&cwd(), config_path)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let project_root = if config_dir
        .file_name()
        .map(|n| n == ".cursor")
        .unwrap_or(false)
    {
        config_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or(config_dir)
    } else {
        config_dir
    };
    let resolved = expand_home_path(Some(candidate), Some(&project_root), env)?;
    let allowed = [
        cursor_default(env),
        claude_default(env),
        home_dir(env).join(".claude"),
    ];
    for root in allowed {
        if let Some(real) = within_trusted_root(&resolved, &root) {
            return Some(real);
        }
    }
    warnings.push_str(UNSAFE_PROJECT_CONFIG);
    None
}

fn resolve_project_dir(env: &Env) -> PathBuf {
    let here = cwd();
    for key in ["CURSOR_PROJECT_DIR", "CLAUDE_PROJECT_DIR"] {
        if let Some(v) = env.get(key).filter(|v| !v.is_empty()) {
            let resolved = resolve(&here, Path::new(v));
            if resolved.join(".cursor").exists() {
                return resolved;
            }
        }
    }
    here
}

fn is_cursor_runtime(env: &Env) -> bool {
    ["CURSOR_VERSION", "CURSOR_PROJECT_DIR"]
        .iter()
        .any(|k| env.get(*k).map(|v| !v.trim().is_empty()).unwrap_or(false))
}

pub fn resolve_agent_data_home(env: &Env, warnings: &mut String) -> PathBuf {
    if let Some(from_env) =
        expand_home_path(env.get(AGENT_DATA_HOME_ENV).map(String::as_str), None, env)
    {
        return from_env;
    }
    let project = resolve_project_dir(env);
    let config = resolve(&cwd(), &project)
        .join(".cursor")
        .join("ecc-agent-data.json");
    if let Some(home) = read_project_config_at(&config, env, warnings) {
        return home;
    }
    if is_cursor_runtime(env) {
        return cursor_default(env);
    }
    claude_default(env)
}

pub fn ensure_agent_data_home_env(env: &mut Env) -> String {
    let mut warnings = String::new();
    let resolved = resolve_agent_data_home(env, &mut warnings);
    if expand_home_path(env.get(AGENT_DATA_HOME_ENV).map(String::as_str), None, env).is_none() {
        env.insert(
            AGENT_DATA_HOME_ENV.to_string(),
            resolved.display().to_string(),
        );
    }
    warnings
}
