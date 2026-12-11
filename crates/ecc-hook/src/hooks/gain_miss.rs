use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::common::js::Json;
use crate::common::shell::{read_word, split_shell_segments};
use crate::common::shell_scan::is_identifier;
use crate::root;
use crate::{Env, HookCtx, HookResult};

const MIN_NAME: usize = 5;
const VALUE_FLAGS: [&str; 9] = ["-A", "-B", "-C", "-m", "-g", "-t", "-T", "-f", "-j"];
const VALUE_LONG: [&str; 5] = ["--include", "--exclude", "--glob", "--type", "--regexp"];
const SKIP_DIRS: [&str; 2] = ["target", "node_modules"];

fn words(segment: &str) -> Vec<String> {
    let s: Vec<char> = segment.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == '|' {
            break;
        }
        if c.is_whitespace() || "&;()<>".contains(c) {
            i += 1;
            continue;
        }
        let Some(word) = read_word(&s, i) else {
            return Vec::new();
        };
        out.push(word.word.unwrap_or_default());
        i = word.end.max(i + 1);
    }
    out
}

fn name_of(pattern: &str) -> Option<String> {
    let p = pattern.trim().trim_matches(|c| c == '"' || c == '\'');
    let p = p.replace("\\b", "");
    let p = p.trim();
    let p = p.strip_prefix("fn ").unwrap_or(p).trim_start();
    let p = p.strip_prefix("::").unwrap_or(p);
    let p = p
        .strip_suffix("\\(")
        .or_else(|| p.strip_suffix('('))
        .unwrap_or(p);
    let last = p.rsplit("::").next()?;
    let segments_ok = p.split("::").all(is_identifier);
    (segments_ok && last.len() >= MIN_NAME).then(|| last.to_string())
}

fn glob_is_rust(glob: &str) -> bool {
    glob.ends_with("rs")
}

fn path_is_rust(word: &str) -> bool {
    Path::new(word).extension().is_none_or(|ext| ext == "rs")
}

fn flag_value_ok(flag: &str, value: &str) -> bool {
    match flag {
        "-t" | "--type" => value == "rust",
        "-g" | "--glob" | "--include" => glob_is_rust(value),
        _ => true,
    }
}

fn segment_symbol(segment: &str) -> Option<String> {
    let words = words(segment);
    let mut rest: &[String] = &words;
    if rest.first().map(String::as_str) == Some("rtk") {
        rest = &rest[1..];
        if rest.first().map(String::as_str) == Some("proxy") {
            rest = &rest[1..];
        }
    }
    if rest.first().map(String::as_str) == Some("git") {
        rest = &rest[1..];
    }
    let (tool, args) = rest.split_first()?;
    if !matches!(tool.as_str(), "grep" | "rg" | "ag") {
        return None;
    }
    let mut pattern: Option<String> = None;
    let mut paths: Vec<String> = Vec::new();
    let mut flags_done = false;
    let mut i = 0;
    while i < args.len() {
        let word = args[i].as_str();
        i += 1;
        if flags_done || !word.starts_with('-') || word == "-" {
            if pattern.is_none() {
                pattern = Some(word.to_string());
            } else {
                paths.push(word.to_string());
            }
            continue;
        }
        if word == "--" {
            flags_done = true;
            continue;
        }
        let (flag, value) =
            if let Some((long, value)) = word.split_once('=').filter(|_| word.starts_with("--")) {
                (long, Some(value.to_string()))
            } else if VALUE_LONG.contains(&word) || VALUE_FLAGS.contains(&word) || word == "-e" {
                let value = args.get(i).cloned();
                i += 1;
                (word, value)
            } else if let Some((head, rest)) = word.split_at_checked(2).filter(|(head, rest)| {
                !rest.is_empty()
                    && !word.starts_with("--")
                    && (VALUE_FLAGS.contains(head) || *head == "-e")
            }) {
                (head, Some(rest.to_string()))
            } else {
                continue;
            };
        let value = value.unwrap_or_default();
        if matches!(flag, "-e" | "--regexp") {
            paths.extend(pattern.replace(value));
            continue;
        }
        if !flag_value_ok(flag, &value) {
            return None;
        }
    }
    if !paths.iter().all(|p| path_is_rust(p)) {
        return None;
    }
    name_of(&pattern?)
}

pub fn grep_symbol(command: &str) -> Option<String> {
    split_shell_segments(command)
        .iter()
        .find_map(|segment| segment_symbol(segment))
}

pub fn tool_symbol(tool_input: &Json) -> Option<String> {
    if let Some(glob) = tool_input.get_str("glob") {
        if !glob_is_rust(glob) {
            return None;
        }
    }
    if let Some(kind) = tool_input.get_str("type") {
        if kind != "rust" {
            return None;
        }
    }
    if !tool_input.get_str("path").is_none_or(path_is_rust) {
        return None;
    }
    name_of(tool_input.get_str("pattern")?)
}

fn clean_dir(dir: &str) -> String {
    dir.split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect::<Vec<_>>()
        .join("/")
}

fn contains(dir: &str, rel: &str) -> bool {
    dir.is_empty() || rel == dir || rel.starts_with(&format!("{dir}/"))
}

fn mtime_secs(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

fn all_rust_files(dir: &Path, ok: &mut impl FnMut(&Path) -> bool) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return true;
    };
    entries.flatten().all(|entry| {
        let Ok(kind) = entry.file_type() else {
            return true;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() {
            name.starts_with('.')
                || SKIP_DIRS.contains(&name.as_ref())
                || all_rust_files(&entry.path(), ok)
        } else {
            !name.ends_with(".rs") || ok(&entry.path())
        }
    })
}

pub fn index_fresh(git_root: &Path) -> bool {
    let Ok(text) = fs::read_to_string(git_root.join(".ecc-graph").join("manifest.json")) else {
        return false;
    };
    let Ok(manifest) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    if !manifest.get("last_failure").is_none_or(Value::is_null) {
        return false;
    }
    let Some(roots) = manifest.get("roots").and_then(Value::as_object) else {
        return false;
    };
    let mut built: Vec<(String, u64)> = Vec::new();
    for root in roots.values() {
        let (Some(dir), Some(at)) = (
            root.get("dir").and_then(Value::as_str),
            root.get("built_at").and_then(Value::as_u64),
        ) else {
            return false;
        };
        let files = root.get("files").and_then(Value::as_object);
        if !files.is_some_and(|f| f.keys().all(|k| git_root.join(k).is_file())) {
            return false;
        }
        built.push((clean_dir(dir), at));
    }
    let Some(newest) = built.iter().map(|(_, at)| *at).max() else {
        return false;
    };
    all_rust_files(git_root, &mut |file| {
        let rel = file
            .strip_prefix(git_root)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let limit = built
            .iter()
            .filter(|(dir, _)| contains(dir, &rel))
            .max_by_key(|(dir, _)| dir.len())
            .map_or(newest, |(_, at)| *at);
        mtime_secs(file).is_some_and(|m| m <= limit)
    })
}

fn git_root_of(cwd: &Path) -> Option<PathBuf> {
    let start = cwd.canonicalize().ok()?;
    start
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

fn has_symbol(git_root: &Path, name: &str) -> bool {
    fs::read_to_string(git_root.join(".ecc-graph").join("symbols.txt"))
        .is_ok_and(|text| text.lines().any(|line| line.trim() == name))
}

pub fn check(raw: &str, env: &Env) {
    let get = |k: &str| env.get(k).cloned();
    if ecc_gain::write_path(get).is_none() {
        return;
    }
    let Some(payload) = Json::parse(raw) else {
        return;
    };
    let input = payload.get("tool_input");
    let name = match payload.get_str("tool_name") {
        Some("Bash") => input
            .and_then(|i| i.get_str("command"))
            .and_then(grep_symbol),
        Some("Grep") => input.and_then(tool_symbol),
        _ => None,
    };
    let Some(name) = name else {
        return;
    };
    let cwd = payload
        .get_str("cwd")
        .filter(|c| !c.is_empty())
        .map_or_else(root::cwd, PathBuf::from);
    let Some(git_root) = git_root_of(&cwd) else {
        return;
    };
    if !has_symbol(&git_root, &name) {
        return;
    }
    let project = ecc_gain::project_of(&git_root);
    let session_id = ecc_gain::session_id(payload.get_str("session_id").unwrap_or(""), get);
    let now = ecc_gain::now_secs();
    let recent = ecc_gain::ledger_path(get)
        .is_some_and(|ledger| ecc_gain::recent_graph_query(&ledger, &session_id, &project, now));
    if recent || !index_fresh(&git_root) {
        return;
    }
    let bytes = payload
        .get("tool_response")
        .map_or(0, |r| r.stringify().len());
    let event = ecc_gain::Event {
        v: ecc_gain::SCHEMA,
        ts: now,
        tool: "miss".to_string(),
        kind: "grep".to_string(),
        project,
        session_id,
        measured: ecc_gain::Amount {
            tokens: ecc_gain::tokens_of(bytes),
            us: 0,
            calls: 1,
        },
        tests: None,
        ok: true,
    };
    let _ = ecc_gain::record(&event, get);
}

pub fn run(ctx: &HookCtx) -> HookResult {
    if !ctx.truncated {
        let _ = panic::catch_unwind(AssertUnwindSafe(|| check(ctx.raw, ctx.env)));
    }
    HookResult::Empty
}
