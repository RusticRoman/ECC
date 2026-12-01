use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::sync::OnceLock;

use regex::Regex;

use crate::common::fs::{normalize_for_match, posix_basename};
use crate::common::js::Json;
use crate::common::node_path::{posix, process_cwd, win32};
use crate::common::project::regex;
use crate::Env;

pub fn is_windows_path(path: &str) -> bool {
    let b = path.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\'))
        || path.starts_with("\\\\")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub resolved: String,
    pub is_win: bool,
}

fn env_value<'a>(env: &'a Env, key: &str) -> Option<&'a str> {
    env.get(key).map(String::as_str).filter(|v| !v.is_empty())
}

fn data_cwd(data: &Json) -> Option<&Json> {
    data.get("cwd").filter(|v| v.truthy())
}

pub fn resolve_target_path(file_path: &str, data: &Json, env: &Env) -> Option<Target> {
    let cwd;
    let base = match data_cwd(data) {
        Some(value) => value.as_str()?,
        None => match env_value(env, "CLAUDE_PROJECT_DIR") {
            Some(dir) => dir,
            None => {
                cwd = process_cwd();
                &cwd
            }
        },
    };
    let is_win = is_windows_path(base) || is_windows_path(file_path);
    if is_win {
        if !win32::is_absolute(base) {
            return None;
        }
        return Some(Target {
            resolved: win32::resolve(&[base, file_path]),
            is_win,
        });
    }
    if !posix::is_absolute(base) {
        return None;
    }
    Some(Target {
        resolved: posix::resolve(&[base, file_path]),
        is_win,
    })
}

fn fold_key(native: &str, is_win: bool) -> String {
    let key = native.replace('\\', "/");
    if is_win {
        key.to_lowercase()
    } else {
        key
    }
}

pub fn canonical_path_key(file_path: &str, data: &Json, env: &Env) -> String {
    match resolve_target_path(file_path, data, env) {
        Some(target) => fold_key(&target.resolved, target.is_win),
        None => file_path.to_string(),
    }
}

const INSTRUCTION_BASENAMES: [&str; 8] = [
    "claude.md",
    "agents.md",
    "agent.md",
    "gemini.md",
    "skill.md",
    "copilot-instructions.md",
    ".cursorrules",
    ".windsurfrules",
];
const INSTRUCTION_DIRS: [&str; 9] = [
    ".claude",
    "agents",
    "commands",
    "skills",
    "rules",
    "hooks",
    ".cursor",
    ".codex",
    ".opencode",
];
const INSTRUCTION_EXTS: [&str; 3] = [".md", ".mdx", ".txt"];
const TEST_DIRS: [&str; 3] = ["tests", "test", "__tests__"];
const PROSE_EXTS: [&str; 5] = [".md", ".mdx", ".txt", ".rst", ".adoc"];
const CONFIG_EXTS: [&str; 6] = [".json", ".jsonc", ".yaml", ".yml", ".toml", ".ini"];
const CODE_EXTS: [&str; 9] = [
    ".ts", ".js", ".mjs", ".cjs", ".py", ".go", ".rs", ".java", ".rb",
];

fn split_segments(path: &str) -> Vec<String> {
    path.replace('\\', "/")
        .to_lowercase()
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_env_basename(base: &str) -> bool {
    base == ".env" || base.starts_with(".env.")
}

pub fn classify_target(file_path: &str) -> &'static str {
    static TEST_BASENAME: OnceLock<Regex> = OnceLock::new();
    let mut segments = split_segments(file_path);
    let base = segments.pop().unwrap_or_default();
    let ext = posix::extname(&base);
    let ext = ext.as_str();
    let in_dirs = |dirs: &[&str]| segments.iter().any(|s| dirs.contains(&s.as_str()));
    if INSTRUCTION_BASENAMES.contains(&base.as_str()) || ext == ".mdc" {
        return "instruction";
    }
    if INSTRUCTION_EXTS.contains(&ext) && in_dirs(&INSTRUCTION_DIRS) {
        return "instruction";
    }
    if ext == ".md" && base.contains("instructions") && in_dirs(&[".github"]) {
        return "instruction";
    }
    let test_base = regex(
        &TEST_BASENAME,
        r"\.(test|spec)\.|^test_.*\.py$|_test\.(py|go)$",
    );
    if test_base.is_match(&base) || in_dirs(&TEST_DIRS) {
        return "test";
    }
    if PROSE_EXTS.contains(&ext) {
        return "prose";
    }
    if CONFIG_EXTS.contains(&ext) || (is_env_basename(&base) && !CODE_EXTS.contains(&ext)) {
        return "config";
    }
    "code"
}

struct ProjectRoot {
    key: String,
    native: String,
    is_win: bool,
}

fn canonical_project_root(data: &Json, env: &Env) -> Option<ProjectRoot> {
    let root = match env_value(env, "CLAUDE_PROJECT_DIR") {
        Some(dir) => dir.to_string(),
        None => match data_cwd(data) {
            Some(value) => value.as_str()?.to_string(),
            None => process_cwd(),
        },
    };
    let is_win = is_windows_path(&root);
    let native = if is_win {
        if !win32::is_absolute(&root) {
            return None;
        }
        win32::resolve(&[&root])
    } else {
        if !posix::is_absolute(&root) {
            return None;
        }
        posix::resolve(&[&root])
    };
    Some(ProjectRoot {
        key: fold_key(&native, is_win),
        native,
        is_win,
    })
}

fn is_real_worktree(root_native: &str, is_win: bool, name: &str) -> bool {
    !is_win
        && fs::metadata(posix::join(&[
            root_native,
            ".claude",
            "worktrees",
            name,
            ".git",
        ]))
        .is_ok()
}

fn normalize_windows_segments(class_path: &str, is_win: bool) -> String {
    let segments: Vec<&str> = class_path.split('/').collect();
    let last = segments.len() - 1;
    segments
        .iter()
        .enumerate()
        .map(|(index, segment)| {
            if !is_win && !segment.contains("::$") {
                return segment.to_string();
            }
            let mut name: &str = segment;
            if index == last {
                if let Some(colon) = name.find(':').filter(|c| *c > 0) {
                    name = &name[..colon];
                }
            }
            let name = name.trim_end_matches(['.', ' ']);
            if name.is_empty() {
                segment.to_string()
            } else {
                name.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn project_relative_class_path(key: &str, root: &ProjectRoot, is_win: bool) -> Option<String> {
    static WORKTREE: OnceLock<Regex> = OnceLock::new();
    let target = if is_win {
        key.to_lowercase()
    } else {
        key.to_string()
    };
    let root_key = if is_win {
        root.key.to_lowercase()
    } else {
        root.key.clone()
    };
    let prefix = if root_key.ends_with('/') {
        root_key
    } else {
        format!("{root_key}/")
    };
    if !target.starts_with(&prefix) {
        return None;
    }
    let mut relative: String = key.chars().skip(prefix.chars().count()).collect();
    let worktree = regex(&WORKTREE, r"^\.claude/worktrees/([^/]+)/");
    if let Some(caps) = worktree.captures(&relative) {
        if is_real_worktree(&root.native, root.is_win, &caps[1]) {
            relative = relative[caps[0].len()..].to_string();
        }
    }
    Some(normalize_windows_segments(&relative, is_win))
}

pub fn class_path_for(file_path: &str, data: &Json, env: &Env) -> String {
    let key = canonical_path_key(file_path, data, env);
    let root = canonical_project_root(data, env);
    let is_win = root.as_ref().is_some_and(|r| r.is_win) || is_windows_path(&key);
    match root {
        None => normalize_windows_segments(&key, is_win),
        Some(root) => project_relative_class_path(&key, &root, is_win)
            .unwrap_or_else(|| normalize_windows_segments(&key, is_win)),
    }
}

pub fn classify_target_for(file_path: &str, data: &Json, env: &Env) -> &'static str {
    classify_target(&class_path_for(file_path, data, env))
}

pub const QUOTE_INSTRUCTION: &str = "Quote the user's current instruction verbatim";

pub fn question_text(id: &str) -> &'static str {
    match id {
        "importers" => "List ALL files that import/require this file (search the tree \u{2014} Glob/Grep, or find/grep via Bash)",
        "public-api" => "List the public functions/classes affected by this change",
        "local-callers" => "List the call sites in this file or its module that rely on the changed behaviour (search the tree \u{2014} Glob/Grep, or find/grep via Bash)",
        "callers" => "Name the file(s) and line(s) that will call this new file",
        "no-duplicate" => "Confirm no existing file serves the same purpose (search the tree \u{2014} Glob/Grep, or find/grep via Bash)",
        "data-schema" => "If this file reads/writes data files, show field names, structure, and date format (use redacted or synthetic values, not raw production data)",
        "external-contract" => "Name what outside this repository decides the format, units, timezone or protocol semantics here (the consumer, the producer, or a stated convention), or state that the choice is unconstrained",
        "loader" => "Name the harness/loader that reads this file (Claude Code, Codex, Cursor, OpenCode, \u{2026}) and when it loads it",
        "behaviour-change" => "Describe what agent behaviour changes as a result",
        "no-duplicate-instruction" => "Confirm no existing instruction, skill, or agent file already covers this (search the tree \u{2014} Glob/Grep, or find/grep via Bash)",
        "under-test" => "Name what behaviour is under test and which module/function it exercises",
        "existing-tests" => "Name the existing test file(s) covering this module, or confirm none exist (search the tree \u{2014} Glob/Grep, or find/grep via Bash)",
        "supersedes" => "Name any existing doc this supersedes or duplicates (search the tree \u{2014} Glob/Grep, or find/grep via Bash)",
        "linked-from" => "State where it will be linked or referenced from",
        "why-new-file" => "Explain why a new file rather than editing an existing one",
        "references" => "List other docs or code that reference the section being changed (search the tree \u{2014} Glob/Grep, or find/grep via Bash)",
        "corrects-or-adds" => "State what the change corrects or adds",
        "config-reader" => "Name which process/tool reads this file and when",
        "config-effect" => "Describe the effect of the change",
        "no-plaintext-secrets" => "Confirm no secrets or credentials are being written in plain text",
        "quote-instruction" => QUOTE_INSTRUCTION,
        _ => "",
    }
}

fn class_question_ids(cls: &str, is_write: bool) -> Option<Vec<&'static str>> {
    Some(match cls {
        "instruction" => vec!["loader", "behaviour-change", "no-duplicate-instruction"],
        "test" => vec!["under-test", "existing-tests"],
        "prose" if is_write => vec!["supersedes", "linked-from", "why-new-file"],
        "prose" => vec!["references", "corrects-or-adds"],
        "config" => vec!["config-reader", "config-effect", "no-plaintext-secrets"],
        _ => return None,
    })
}

pub fn class_questions(cls: &str, is_write: bool) -> Option<Vec<&'static str>> {
    class_question_ids(cls, is_write).map(|ids| ids.into_iter().map(question_text).collect())
}

fn profile_known(profile: Option<&Json>) -> bool {
    profile.and_then(|p| p.get("known")) == Some(&Json::Bool(true))
}

fn code_question_ids(
    is_write: bool,
    profile: Option<&Json>,
    external_contract: bool,
) -> Vec<&'static str> {
    let known = profile_known(profile);
    let not_false = |key: &str| profile.and_then(|p| p.get(key)) != Some(&Json::Bool(false));
    let surface = !known || not_false("touchesPublicSurface");
    let data = !known || not_false("touchesData");
    let mut ids = if is_write {
        vec!["callers", "no-duplicate"]
    } else if surface {
        vec!["importers", "public-api"]
    } else {
        vec!["local-callers"]
    };
    if data {
        ids.push("data-schema");
        if external_contract {
            ids.push("external-contract");
        }
    }
    ids
}

fn asks_external_contract(options: Option<&Json>) -> bool {
    options.and_then(|o| o.get("externalContract")) == Some(&Json::Bool(true))
}

pub fn questions_use_profile(cls: &str) -> bool {
    class_question_ids(cls, false).is_none()
}

pub fn question_ids_for(
    cls: &str,
    is_write: bool,
    profile: Option<&Json>,
    options: Option<&Json>,
) -> Vec<&'static str> {
    let mut ids = class_question_ids(cls, is_write)
        .unwrap_or_else(|| code_question_ids(is_write, profile, asks_external_contract(options)));
    ids.push("quote-instruction");
    ids
}

const CODE_CONDENSED_HINT: &str = "briefly state importers/callers, affected API, data schemas if any, and the user's verbatim instruction, then retry.";
const CODE_CONDENSED_HINT_EXTERNAL_CONTRACT: &str = "briefly state importers/callers, affected API, data schemas if any, what outside the repository fixes the format or semantics, and the user's verbatim instruction, then retry.";

pub fn condensed_question_phrase(id: &str) -> &'static str {
    match id {
        "importers" => "the files that import this file",
        "public-api" => "the public functions/classes affected",
        "local-callers" => "the call sites in this file or its module that rely on the change",
        "callers" => "the file(s) and line(s) that will call it",
        "no-duplicate" => "that no existing file serves the same purpose",
        "data-schema" => "the data schemas it reads or writes",
        "external-contract" => "what outside the repository fixes the format or semantics",
        "quote-instruction" => "the user's verbatim instruction",
        _ => "",
    }
}

fn join_phrases(phrases: &[&str]) -> String {
    if phrases.len() <= 2 {
        return phrases.join(" and ");
    }
    let Some((last, head)) = phrases.split_last() else {
        return String::new();
    };
    format!("{}, and {last}", head.join(", "))
}

pub fn class_condensed_hint(cls: &str, is_write: bool) -> Option<&'static str> {
    Some(match cls {
        "instruction" => "briefly state which harness loads this file, the agent behaviour it changes, that no existing instruction file covers it, and the user's verbatim instruction, then retry.",
        "test" => "briefly state the behaviour and module under test, existing test files for it (or none), and the user's verbatim instruction, then retry.",
        "prose" if is_write => "briefly state what this supersedes, where it is linked from, and the user's verbatim instruction, then retry.",
        "prose" => "briefly state what references the changed section, what the change corrects or adds, and the user's verbatim instruction, then retry.",
        "config" => "briefly state which process reads this file, the effect of the change, that no secrets are written in plain text, and the user's verbatim instruction, then retry.",
        _ => return None,
    })
}

pub fn condensed_hint_for(
    cls: &str,
    is_write: bool,
    profile: Option<&Json>,
    options: Option<&Json>,
) -> String {
    if let Some(hint) = class_condensed_hint(cls, is_write) {
        return hint.to_string();
    }
    if !is_write && !profile_known(profile) {
        return if asks_external_contract(options) {
            CODE_CONDENSED_HINT_EXTERNAL_CONTRACT
        } else {
            CODE_CONDENSED_HINT
        }
        .to_string();
    }
    let phrases: Vec<&str> = question_ids_for(cls, is_write, profile, options)
        .into_iter()
        .map(condensed_question_phrase)
        .filter(|p| !p.is_empty())
        .collect();
    format!("briefly state {}, then retry.", join_phrases(&phrases))
}

const SENSITIVE_EXTS: [&str; 4] = [".pem", ".key", ".p12", ".pfx"];
const SENSITIVE_SEGMENTS: [&str; 9] = [
    "auth",
    "authn",
    "authz",
    "security",
    "secrets",
    "payment",
    "payments",
    "billing",
    "migrations",
];

pub fn is_sensitive_target(class_path: &str) -> bool {
    static BASENAME: OnceLock<Regex> = OnceLock::new();
    if class_path.is_empty() {
        return true;
    }
    let segments = split_segments(class_path);
    let base = segments.last().map(String::as_str).unwrap_or("");
    let pattern = regex(
        &BASENAME,
        r"^(\.env($|\.)|id_rsa|id_ed25519|id_ecdsa|id_dsa|\.netrc$|\.pgpass$|credentials|secrets\.)",
    );
    if pattern.is_match(base) || SENSITIVE_EXTS.contains(&posix::extname(base).as_str()) {
        return true;
    }
    if segments
        .iter()
        .any(|s| SENSITIVE_SEGMENTS.contains(&s.as_str()))
    {
        return true;
    }
    format!("/{}", segments.join("/")).contains("/.github/workflows/")
}

fn is_claude_settings_path(class_path: &str) -> bool {
    static SETTINGS: OnceLock<Regex> = OnceLock::new();
    regex(&SETTINGS, r"(^|/)\.claude/settings[^/]*\.json$")
        .is_match(&normalize_for_match(class_path))
}

pub fn is_sensitive_target_for(file_path: &str, data: &Json, env: &Env) -> bool {
    if file_path.is_empty() {
        return true;
    }
    let class_path = class_path_for(file_path, data, env);
    if is_claude_settings_path(&class_path) {
        return true;
    }
    let target = resolve_target_path(file_path, data, env);
    if target
        .as_ref()
        .is_some_and(|t| is_claude_settings_path(&t.resolved))
    {
        return true;
    }
    if is_sensitive_target(&class_path) {
        return true;
    }
    is_sensitive_real_target(target, data, env)
}

fn is_sensitive_real_target(target: Option<Target>, data: &Json, env: &Env) -> bool {
    let Some(target) = target.filter(|t| !t.is_win) else {
        return false;
    };
    let Some(real) = real_target_path(&target.resolved) else {
        return true;
    };
    if is_claude_settings_path(&real) {
        return true;
    }
    let real_key = fold_key(&real, false);
    if real_key == fold_key(&target.resolved, false) {
        return false;
    }
    if let Some(root) = canonical_project_root(data, env).filter(|r| !r.is_win) {
        let Some(real_root) = realpath_of_nearest_ancestor(&root.native) else {
            return true;
        };
        let real_root_info = ProjectRoot {
            key: fold_key(&real_root, false),
            native: real_root,
            is_win: false,
        };
        if let Some(real_class_path) =
            project_relative_class_path(&real_key, &real_root_info, false)
        {
            return is_sensitive_target(&real_class_path);
        }
    }
    is_sensitive_target(&normalize_windows_segments(&real_key, false))
}

fn is_missing_code(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENOENT) | Some(libc::ENOTDIR)
    )
}

fn has_other_links(meta: &fs::Metadata) -> bool {
    !meta.is_dir() && meta.nlink() > 1
}

pub fn is_hard_linked_target_for(file_path: &str, data: &Json, env: &Env) -> bool {
    let Some(target) = resolve_target_path(file_path, data, env) else {
        return true;
    };
    if target.is_win {
        return false;
    }
    let meta = fs::symlink_metadata(&target.resolved).and_then(|meta| {
        if meta.file_type().is_symlink() {
            fs::metadata(&target.resolved)
        } else {
            Ok(meta)
        }
    });
    match meta {
        Ok(meta) => has_other_links(&meta),
        Err(error) => !is_missing_code(&error),
    }
}

pub const COLLAPSIBLE_CLASSES: [&str; 3] = ["code", "test", "prose"];

fn is_collapsible_class_path(class_path: &str, cls: &str) -> bool {
    static SHORT_NAME: OnceLock<Regex> = OnceLock::new();
    if !COLLAPSIBLE_CLASSES.contains(&cls) {
        return false;
    }
    let short_name = regex(&SHORT_NAME, r"~[0-9]");
    let segments: Vec<String> = class_path
        .to_lowercase()
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    !segments.is_empty()
        && !segments
            .iter()
            .any(|s| s.starts_with('.') || short_name.is_match(s))
}

pub fn is_collapsible_target(file_path: &str, data: &Json, env: &Env, cls: &str) -> bool {
    is_collapsible_class_path(&class_path_for(file_path, data, env), cls)
}

fn realpath(path: &str) -> io::Result<String> {
    fs::canonicalize(path).map(|p| p.to_string_lossy().into_owned())
}

fn is_missing_entry(path: &str) -> bool {
    matches!(fs::symlink_metadata(path), Err(e) if e.raw_os_error() == Some(libc::ENOENT))
}

fn realpath_of_nearest_ancestor(native: &str) -> Option<String> {
    let mut missing: Vec<String> = Vec::new();
    let mut current = native.to_string();
    loop {
        match realpath(&current) {
            Ok(real) => {
                if !fs::metadata(&real).ok()?.is_dir() {
                    return None;
                }
                if missing.is_empty() {
                    return Some(real);
                }
                let mut parts: Vec<&str> = vec![&real];
                parts.extend(missing.iter().rev().map(String::as_str));
                return Some(posix::join(&parts));
            }
            Err(error) => {
                if error.raw_os_error() != Some(libc::ENOENT) || !is_missing_entry(&current) {
                    return None;
                }
                let parent = posix::dirname(&current);
                if parent == current {
                    return None;
                }
                missing.push(posix_basename(&current).to_string());
                current = parent;
            }
        }
    }
}

fn real_target_path(resolved: &str) -> Option<String> {
    match realpath(resolved) {
        Ok(real) => return Some(real),
        Err(error) => {
            if error.raw_os_error() != Some(libc::ENOENT) || !is_missing_entry(resolved) {
                return None;
            }
        }
    }
    let real_dir = realpath_of_nearest_ancestor(&posix::dirname(resolved))?;
    Some(posix::join(&[&real_dir, posix_basename(resolved)]))
}

pub fn real_location_of(native: &str, is_win: bool) -> Option<String> {
    if is_win || !posix::is_absolute(native) {
        return None;
    }
    real_target_path(&posix::resolve(&[native]))
}

pub fn collapse_gate_dir(file_path: &str, data: &Json, env: &Env, cls: &str) -> Option<String> {
    if !is_collapsible_target(file_path, data, env, cls) {
        return None;
    }
    let target = resolve_target_path(file_path, data, env).filter(|t| !t.is_win)?;
    let lexical_dir = posix::dirname(&target.resolved);
    let real_dir = realpath_of_nearest_ancestor(&lexical_dir)?;
    let real_key = fold_key(&real_dir, false);
    if real_key == fold_key(&lexical_dir, false) {
        return Some(real_key);
    }
    let root = canonical_project_root(data, env).filter(|r| !r.is_win)?;
    let real_root = realpath_of_nearest_ancestor(&root.native)?;
    let real_target_key = fold_key(
        &posix::join(&[&real_dir, posix_basename(&target.resolved)]),
        false,
    );
    let real_root_info = ProjectRoot {
        key: fold_key(&real_root, false),
        native: real_root,
        is_win: false,
    };
    let real_class_path = project_relative_class_path(&real_target_key, &real_root_info, false)?;
    if classify_target(&real_class_path) != cls || is_sensitive_target(&real_class_path) {
        return None;
    }
    is_collapsible_class_path(&real_class_path, cls).then_some(real_key)
}
