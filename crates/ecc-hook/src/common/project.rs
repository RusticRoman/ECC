use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::common::fs::ensure_dir;
use crate::common::git::git;
use crate::common::js::{sha256_hex, JsError, Json};
use crate::common::time::date_parse;
use crate::output::write_stderr;
use crate::{root, Env};

pub struct ProjectContext {
    pub project_id: String,
    pub project_root: String,
    pub project_dir: PathBuf,
    pub is_global: bool,
    pub alias_project_ids: Vec<String>,
}

pub fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static regex"))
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
    root::normalize(&root::os_home(env).join(".local/share/ecc-homunculus"))
}

pub fn projects_dir(env: &Env) -> PathBuf {
    root::normalize(&homunculus_dir(env).join("projects"))
}

fn run_git(args: &[&str], cwd: &Path, env: &Env) -> String {
    git(args, Some(cwd), env).unwrap_or_default()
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

fn resolve_project_root(env: &Env, cwd: &Path) -> Option<PathBuf> {
    if let Some(dir) = env.get("CLAUDE_PROJECT_DIR").filter(|v| !v.is_empty()) {
        if Path::new(dir).exists() {
            return Some(root::resolve(&root::cwd(), Path::new(dir)));
        }
    }
    let git_root = run_git(&["rev-parse", "--show-toplevel"], cwd, env);
    (!git_root.is_empty()).then(|| root::resolve(&root::cwd(), Path::new(&git_root)))
}

fn main_worktree_root(project_root: &Path, env: &Env) -> String {
    run_git(&["worktree", "list", "--porcelain"], project_root, env)
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .find_map(|line| line.strip_prefix("worktree "))
        .unwrap_or_default()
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
    let input = non_empty(normalized)
        .or_else(|| non_empty(remote))
        .or_else(|| non_empty(main_worktree_root(project_root, env)))
        .unwrap_or_else(|| project_root.display().to_string());
    sha256_hex(&input)[..12].to_string()
}

pub fn is_safe_project_id(id: &str) -> bool {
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
    let computed = compute_project_id(project_root, env);
    let ids = unique(entries.iter().map(|e| entry_id(e)));
    let chosen = if ids.contains(&computed)
        || projects_dir(env).join(&computed).join("instincts").exists()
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

fn ensure_project_dir(dir: &Path) -> Result<(), JsError> {
    ensure_dir(dir).map_err(|message| JsError::plain(&message))
}

pub fn resolve_project_context(env: &Env, cwd: &Path) -> Result<ProjectContext, JsError> {
    let Some(project_root) = resolve_project_root(env, cwd) else {
        let project_dir = homunculus_dir(env);
        ensure_project_dir(&project_dir)?;
        return Ok(ProjectContext {
            project_id: "global".to_string(),
            project_root: String::new(),
            project_dir,
            is_global: true,
            alias_project_ids: Vec::new(),
        });
    };
    let registry = fs::read(homunculus_dir(env).join("projects.json"))
        .ok()
        .and_then(|bytes| Json::parse(&String::from_utf8_lossy(&bytes)))
        .unwrap_or(Json::Obj(Vec::new()));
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
        compute_project_id(&project_root, env)
    } else {
        pick_root_project_id(&root_entries, &project_root, env)
    };
    let project_dir = projects_dir(env).join(&project_id);
    ensure_project_dir(&project_dir)?;
    let alias_project_ids = unique(root_entries.iter().map(|e| entry_id(e)))
        .into_iter()
        .filter(|id| *id != project_id)
        .collect();
    Ok(ProjectContext {
        project_id,
        project_root: project_root.display().to_string(),
        project_dir,
        is_global: false,
        alias_project_ids,
    })
}

pub fn alias_contexts(context: &ProjectContext, env: &Env) -> Vec<ProjectContext> {
    unique(
        context
            .alias_project_ids
            .iter()
            .filter(|id| is_safe_project_id(id))
            .cloned(),
    )
    .into_iter()
    .map(|project_id| ProjectContext {
        project_dir: projects_dir(env).join(&project_id),
        project_id,
        project_root: context.project_root.clone(),
        is_global: context.is_global,
        alias_project_ids: Vec::new(),
    })
    .collect()
}
