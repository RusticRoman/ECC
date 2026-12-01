use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;

use crate::common::fs::relative;
use crate::common::git::git_timeout;
use crate::common::js::{
    is_js_space, js_number, js_trim, parse_hook_input, random_hex, utf16_len, utf16_prefix, Json,
    JS_SPACE_CLASS,
};
use crate::common::session_bridge::resolve_session_id;
use crate::common::time::{iso_now, now_ms};
use crate::flags::strip_ansi;
use crate::hooks::session_common::{agent_data_home, append_file};
use crate::{root, Env, HookCtx, HookResult};

const METRICS_FILE_NAME: &str = "tool-usage.jsonl";
const FILE_PATH_KEYS: [&str; 6] = [
    "file_path",
    "file_paths",
    "source_path",
    "destination_path",
    "old_file_path",
    "new_file_path",
];
const MAX_RELEVANT_PATCH_LINES: usize = 6;
const GIT_TIMEOUT: Duration = Duration::from_millis(2500);
const JS_DOT: &str = r"[^\n\r\x{2028}\x{2029}]";

struct Patterns {
    credential: Regex,
    spaces: Regex,
    token_flag: Regex,
    authorization: Regex,
    akia: Regex,
    asia: Regex,
    password: Regex,
    jwt: Regex,
    private_key: Regex,
    github: Regex,
    github_pat: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let re = |p: &str| Regex::new(p).expect("valid regex");
        Patterns {
            credential: re(
                r"secret|passw(?:or)?d|api[_-]?key|access[_-]?key|private[_-]?key|credential|auth\b|auth[_-]?config",
            ),
            spaces: re(&format!("{JS_SPACE_CLASS}+")),
            token_flag: re(r"--token[= ][^ ]*"),
            authorization: re(r"(?i-u:authorization):[: ]*[^ ]*[: ]*[^ ]*"),
            akia: re(r"(?-u:\b)AKIA[A-Z0-9]{16}(?-u:\b)"),
            asia: re(r"(?-u:\b)ASIA[A-Z0-9]{16}(?-u:\b)"),
            password: re(r"(?i-u:password)[= ][^ ]*"),
            jwt: re(
                r"(?-u:\b)eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
            ),
            private_key: re(&format!("-----BEGIN [A-Z ]*PRIVATE KEY-----{JS_DOT}*")),
            github: re(r"(?-u:\b)gh[pousr]_[A-Za-z0-9_]+(?-u:\b)"),
            github_pat: re(r"(?-u:\b)github_pat_[A-Za-z0-9_]+(?-u:\b)"),
        }
    })
}

fn is_assignment_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn is_credential_word(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let token = lower.match_indices("token").any(|(index, _)| {
        let rest = &lower[index + 5..];
        !rest.starts_with('s') && !rest.starts_with("iz")
    });
    token || patterns().credential.is_match(&lower)
}

fn skip_spaces(text: &str, mut at: usize) -> usize {
    while let Some(c) = text[at..].chars().next().filter(|c| is_js_space(*c)) {
        at += c.len_utf8();
    }
    at
}

fn assignment_at(text: &str, start: usize) -> Option<(usize, bool, char, usize)> {
    let name_end = text[start..]
        .char_indices()
        .find(|(_, c)| !is_assignment_word(*c))
        .map_or(text.len(), |(i, _)| start + i);
    let operator = |at: usize| {
        let at = skip_spaces(text, at);
        text[at..]
            .chars()
            .next()
            .filter(|c| matches!(c, ':' | '='))
            .map(|c| (c, skip_spaces(text, at + 1)))
    };
    let quoted = text[name_end..]
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\''))
        .and_then(|_| operator(name_end + 1))
        .map(|(op, end)| (true, op, end));
    let (has_quote, op, end) =
        quoted.or_else(|| operator(name_end).map(|(op, end)| (false, op, end)))?;
    Some((name_end, has_quote, op, end))
}

fn next_assignment(text: &str, from: usize) -> Option<(usize, usize, bool, char, usize)> {
    let mut previous = text[..from].chars().next_back();
    for (offset, c) in text[from..].char_indices() {
        let start = from + offset;
        if is_assignment_word(c) && !previous.is_some_and(is_assignment_word) {
            if let Some((name_end, quote, op, end)) = assignment_at(text, start) {
                return Some((start, name_end, quote, op, end));
            }
        }
        previous = Some(c);
    }
    None
}

fn quoted_end(text: &str, start: usize, quote: char) -> Option<usize> {
    let mut chars = text[start + 1..].char_indices();
    while let Some((offset, c)) = chars.next() {
        if c == '\\' {
            chars.next().filter(|(_, n)| !is_line_terminator(*n))?;
        } else if c == quote {
            return Some(start + 1 + offset + 1);
        }
    }
    None
}

fn value_end(text: &str, start: usize, json_field: bool) -> Option<usize> {
    let first = text[start..].chars().next()?;
    if matches!(first, '"' | '\'') {
        if let Some(end) = quoted_end(text, start, first) {
            return Some(end);
        }
    }
    if matches!(first, '{' | '[') {
        return Some(
            text[start..]
                .char_indices()
                .find(|(_, c)| is_line_terminator(*c))
                .map_or(text.len(), |(i, _)| start + i),
        );
    }
    let stop =
        |c: char| is_js_space(c) || (json_field && matches!(c, ',' | ';' | '}' | ']' | '"' | '\''));
    let end = text[start..]
        .char_indices()
        .find(|(_, c)| stop(*c))
        .map_or(text.len(), |(i, _)| start + i);
    (end > start).then_some(end)
}

fn redact_credential_values(text: &str) -> String {
    let mut redacted = String::new();
    let mut copied = 0;
    let mut position = 0;
    while let Some((start, name_end, quote, op, end)) = next_assignment(text, position) {
        position = end;
        if !is_credential_word(&text[start..name_end]) {
            continue;
        }
        let Some(value) = value_end(text, end, quote && op == ':') else {
            continue;
        };
        redacted.push_str(&text[copied..end]);
        redacted.push_str("<REDACTED>");
        copied = value;
        position = value;
    }
    redacted.push_str(&text[copied..]);
    redacted
}

pub fn redact_secrets(value: &str) -> String {
    let p = patterns();
    let text = value.replace('\n', " ");
    let text = p.token_flag.replace_all(&text, "--token=<REDACTED>");
    let text = p
        .authorization
        .replace_all(&text, "Authorization:<REDACTED>");
    let text = p.akia.replace_all(&text, "<REDACTED>");
    let text = p.asia.replace_all(&text, "<REDACTED>");
    let text = p.password.replace_all(&text, "password=<REDACTED>");
    let text = redact_credential_values(&text);
    let text = p.jwt.replace_all(&text, "<REDACTED>");
    let text = p.private_key.replace_all(&text, "<REDACTED>");
    let text = p.github.replace_all(&text, "<REDACTED>");
    p.github_pat.replace_all(&text, "<REDACTED>").into_owned()
}

fn shorten(text: String, max_length: usize) -> String {
    if utf16_len(&text) <= max_length {
        text
    } else {
        format!("{}...", utf16_prefix(&text, max_length - 3))
    }
}

pub fn truncate_summary(value: &str, max_length: usize) -> String {
    let stripped = strip_ansi(&redact_secrets(value));
    let normalized = patterns()
        .spaces
        .replace_all(js_trim(&stripped), " ")
        .into_owned();
    shorten(normalized, max_length)
}

fn sanitize_param_value(value: &Json, depth: usize) -> Json {
    if depth >= 4 {
        return Json::Str("[Truncated]".to_string());
    }
    match value {
        Json::Str(s) => Json::Str(truncate_summary(s, 160)),
        Json::Arr(items) => Json::Arr(
            items
                .iter()
                .take(8)
                .map(|item| sanitize_param_value(item, depth + 1))
                .collect(),
        ),
        Json::Obj(entries) => Json::Obj(
            entries
                .iter()
                .take(20)
                .filter(|(k, _)| k != "__proto__")
                .map(|(k, v)| (k.clone(), sanitize_param_value(v, depth + 1)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn sanitize_input_params(tool_input: &Json) -> String {
    match tool_input {
        Json::Obj(_) => sanitize_param_value(tool_input, 0).stringify(),
        _ => "{}".to_string(),
    }
}

fn is_url_like(candidate: &str) -> bool {
    ["http://", "https://", "app://", "plugin://", "mcp://"]
        .iter()
        .any(|p| {
            candidate.len() >= p.len()
                && candidate.as_bytes()[..p.len()].eq_ignore_ascii_case(p.as_bytes())
        })
}

fn is_container(value: &Json) -> bool {
    matches!(value, Json::Arr(_) | Json::Obj(_))
}

fn collect_file_paths(value: &Json, paths: &mut Vec<String>) {
    match value {
        Json::Arr(items) => items
            .iter()
            .for_each(|item| collect_file_paths(item, paths)),
        Json::Str(s) => {
            let candidate = js_trim(s);
            if !candidate.is_empty()
                && !is_url_like(candidate)
                && !paths.iter().any(|p| p == candidate)
            {
                paths.push(candidate.to_string());
            }
        }
        Json::Obj(entries) => {
            for (key, nested) in entries {
                if FILE_PATH_KEYS.contains(&key.as_str()) || is_container(nested) {
                    collect_file_paths(nested, paths);
                }
            }
        }
        _ => {}
    }
}

pub fn extract_file_paths(tool_input: &Json) -> Vec<String> {
    let mut paths = Vec::new();
    if is_container(tool_input) {
        collect_file_paths(tool_input, &mut paths);
    }
    paths
}

fn nonblank(value: Option<&Json>) -> Option<&str> {
    value
        .and_then(Json::as_str)
        .filter(|s| !js_trim(s).is_empty())
}

fn sanitize_diff_text(value: Option<&Json>) -> String {
    nonblank(value).map_or_else(String::new, |s| truncate_summary(s, 96))
}

fn sanitize_patch_lines(value: Option<&Json>) -> Vec<String> {
    let Some(text) = nonblank(value) else {
        return Vec::new();
    };
    strip_ansi(&redact_secrets(text))
        .split('\n')
        .map(js_trim)
        .filter(|line| !line.is_empty())
        .take(4)
        .map(|line| shorten(line.to_string(), 120))
        .collect()
}

fn replacement_preview(old: Option<&Json>, new: Option<&Json>) -> Option<String> {
    let before = sanitize_diff_text(old);
    let after = sanitize_diff_text(new);
    match (before.is_empty(), after.is_empty()) {
        (true, true) => None,
        (true, false) => Some(format!("-> {after}")),
        (false, true) => Some(format!("{before} ->")),
        (false, false) => Some(format!("{before} -> {after}")),
    }
}

fn patch_from_replacement(old: Option<&Json>, new: Option<&Json>) -> Option<String> {
    let before = sanitize_patch_lines(old);
    let after = sanitize_patch_lines(new);
    if before.is_empty() && after.is_empty() {
        return None;
    }
    let mut lines = vec!["@@".to_string()];
    lines.extend(before.iter().map(|l| format!("- {l}")));
    lines.extend(after.iter().map(|l| format!("+ {l}")));
    Some(lines.join("\n"))
}

fn patch_from_content(content: Option<&Json>, prefix: &str) -> Option<String> {
    let lines = sanitize_patch_lines(content);
    (!lines.is_empty()).then(|| {
        lines
            .iter()
            .map(|l| format!("{prefix} {l}"))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn strip_marker(line: Option<&str>) -> &str {
    line.map_or("", |l| {
        let rest = &l[1..];
        rest.strip_prefix(' ').unwrap_or(rest)
    })
}

fn diff_from_patch(patch: Option<&str>) -> Option<String> {
    let patch = patch.filter(|p| !js_trim(p).is_empty())?;
    let lines: Vec<&str> = patch
        .split('\n')
        .map(js_trim)
        .filter(|l| !l.is_empty())
        .collect();
    let removed = lines.iter().find(|l| l.starts_with('-'));
    let added = lines.iter().find(|l| l.starts_with('+'));
    if removed.is_none() && added.is_none() {
        return None;
    }
    let before = strip_marker(removed.copied());
    let after = strip_marker(added.copied());
    Some(match (before.is_empty(), after.is_empty()) {
        (false, false) => format!("{before} -> {after}"),
        (false, true) => format!("{before} ->"),
        _ => format!("-> {after}"),
    })
}

fn infer_default_file_action(tool_name: &str) -> &'static str {
    let normalized = js_trim(tool_name).to_lowercase();
    if normalized.contains("read") {
        "read"
    } else if normalized.contains("write") {
        "create"
    } else if normalized.contains("edit") {
        "modify"
    } else if normalized.contains("delete") || normalized.contains("remove") {
        "delete"
    } else if normalized.contains("move") || normalized.contains("rename") {
        "move"
    } else {
        "touch"
    }
}

fn action_for_file_key(tool_name: &str, key: &str) -> &'static str {
    match key {
        "source_path" | "old_file_path" | "destination_path" | "new_file_path" => "move",
        _ => infer_default_file_action(tool_name),
    }
}

fn first_truthy<'a>(parent: &'a Json, keys: &[&str]) -> Option<&'a Json> {
    keys.iter()
        .find_map(|k| parent.get(k).filter(|v| v.truthy()))
}

fn has_replacement(parent: &Json) -> bool {
    ["old_string", "new_string"]
        .iter()
        .any(|k| matches!(parent.get(k), Some(Json::Str(_))))
}

fn event_diff_preview(parent: Option<&Json>, action: &str) -> Option<String> {
    let parent = parent.filter(|p| matches!(p, Json::Obj(_)))?;
    if has_replacement(parent) {
        return replacement_preview(parent.get("old_string"), parent.get("new_string"));
    }
    if action != "create" {
        return None;
    }
    let normalized = sanitize_diff_text(first_truthy(parent, &["content", "file_text", "text"]));
    (!normalized.is_empty()).then(|| format!("+ {normalized}"))
}

fn event_patch_preview(parent: Option<&Json>, action: &str) -> Option<String> {
    let parent = parent.filter(|p| matches!(p, Json::Obj(_)))?;
    if has_replacement(parent) {
        return patch_from_replacement(parent.get("old_string"), parent.get("new_string"));
    }
    match action {
        "create" => {
            patch_from_content(first_truthy(parent, &["content", "file_text", "text"]), "+")
        }
        "delete" => patch_from_content(
            first_truthy(parent, &["content", "old_string", "file_text"]),
            "-",
        ),
        _ => None,
    }
}

fn set_optional(event: &mut Json, key: &str, value: Option<String>) {
    match value {
        Some(text) => event.set(key, Json::Str(text)),
        None => {
            if let Json::Obj(entries) = event {
                entries.retain(|(k, _)| k != key);
            }
        }
    }
}

fn push_file_event(
    events: &mut Vec<Json>,
    value: &str,
    action: &str,
    diff: Option<String>,
    patch: Option<String>,
) {
    let candidate = js_trim(value);
    if candidate.is_empty() || is_url_like(candidate) {
        return;
    }
    let diff = diff
        .filter(|d| !js_trim(d).is_empty())
        .map(|d| js_trim(&d).to_string());
    let patch = patch
        .filter(|p| !js_trim(p).is_empty())
        .map(|p| js_trim(&p).to_string());
    let field = |event: &Json, key: &str| {
        event
            .get(key)
            .filter(|v| v.truthy())
            .and_then(Json::as_str)
            .map(str::to_string)
    };
    let duplicate = events.iter().any(|event| {
        event.get("path").and_then(Json::as_str) == Some(candidate)
            && event.get("action").and_then(Json::as_str) == Some(action)
            && field(event, "diff_preview") == diff
            && field(event, "patch_preview") == patch
    });
    if duplicate {
        return;
    }
    let mut event = Json::Obj(vec![
        ("path".to_string(), Json::Str(candidate.to_string())),
        ("action".to_string(), Json::Str(action.to_string())),
    ]);
    set_optional(&mut event, "diff_preview", diff);
    set_optional(&mut event, "patch_preview", patch);
    events.push(event);
}

fn collect_file_events(
    tool_name: &str,
    value: &Json,
    events: &mut Vec<Json>,
    key: Option<&str>,
    parent: Option<&Json>,
) {
    match value {
        Json::Arr(items) => {
            for item in items {
                collect_file_events(tool_name, item, events, key, parent);
            }
        }
        Json::Str(s) if !s.is_empty() => {
            if let Some(key) = key.filter(|k| FILE_PATH_KEYS.contains(k)) {
                let action = action_for_file_key(tool_name, key);
                push_file_event(
                    events,
                    s,
                    action,
                    event_diff_preview(parent, action),
                    event_patch_preview(parent, action),
                );
            }
        }
        Json::Obj(entries) => {
            for (nested_key, nested) in entries {
                if FILE_PATH_KEYS.contains(&nested_key.as_str()) {
                    collect_file_events(tool_name, nested, events, Some(nested_key), Some(value));
                } else if is_container(nested) {
                    collect_file_events(tool_name, nested, events, None, Some(nested));
                }
            }
        }
        _ => {}
    }
}

pub fn extract_file_events(tool_name: &str, tool_input: &Json) -> Vec<Json> {
    let mut events = Vec::new();
    if is_container(tool_input) {
        collect_file_events(tool_name, tool_input, &mut events, None, None);
    }
    events
}

fn run_git(args: &[&str], cwd: &Path, env: &Env) -> Option<String> {
    git_timeout(args, Some(cwd), env, Some(GIT_TIMEOUT))
}

fn candidate_git_paths(repo_root: &str, file_path: &str) -> Vec<String> {
    let cwd = root::cwd();
    let resolved_root = root::resolve(&cwd, Path::new(repo_root));
    let target = Path::new(file_path);
    let absolutes = if target.is_absolute() {
        vec![root::normalize(target)]
    } else {
        vec![
            root::resolve(&resolved_root, target),
            root::resolve(&cwd, target),
        ]
    };
    let mut candidates: Vec<String> = Vec::new();
    let mut push = |value: String| {
        let candidate = js_trim(&value).to_string();
        if !candidate.is_empty() && !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    };
    for absolute in absolutes {
        let rel = relative(&resolved_root, &absolute);
        if rel.is_empty() || rel.starts_with("..") || Path::new(&rel).is_absolute() {
            continue;
        }
        push(rel);
        push(absolute.display().to_string());
    }
    candidates
}

fn patch_from_git_diff(repo_root: &Path, candidates: &[String], env: &Env) -> Option<String> {
    for candidate in candidates {
        let Some(patch) = run_git(
            &[
                "diff",
                "--no-ext-diff",
                "--no-color",
                "--unified=1",
                "--",
                candidate,
            ],
            repo_root,
            env,
        )
        .filter(|p| !p.is_empty()) else {
            continue;
        };
        let relevant: Vec<&str> = patch
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .filter(|l| {
                l.starts_with("@@")
                    || (l.starts_with('+') && !l.starts_with("+++"))
                    || (l.starts_with('-') && !l.starts_with("---"))
            })
            .take(MAX_RELEVANT_PATCH_LINES)
            .collect();
        if !relevant.is_empty() {
            return Some(relevant.join("\n"));
        }
    }
    None
}

fn enrich_file_event(tool_name: &str, mut event: Json, repo_root: Option<&str>, env: &Env) -> Json {
    let (Some(path), Some(repo_root)) = (
        event
            .get("path")
            .and_then(Json::as_str)
            .filter(|p| !p.is_empty())
            .map(str::to_string),
        repo_root,
    ) else {
        return event;
    };
    let candidates = candidate_git_paths(repo_root, &path);
    if candidates.is_empty() {
        return event;
    }
    let repo = Path::new(repo_root);
    let tracked = candidates
        .iter()
        .any(|c| run_git(&["ls-files", "--error-unmatch", "--", c], repo, env).is_some());
    let write_tool = js_trim(tool_name).to_lowercase().contains("write");
    if !write_tool && !tracked {
        return event;
    }
    let existing = |key: &str| event.get(key).and_then(Json::as_str).map(str::to_string);
    let patch = patch_from_git_diff(repo, &candidates, env).or_else(|| existing("patch_preview"));
    let diff = diff_from_patch(patch.as_deref()).or_else(|| existing("diff_preview"));
    if write_tool || patch.is_some() {
        if write_tool && tracked {
            event.set("action", Json::Str("modify".to_string()));
        }
        set_optional(&mut event, "diff_preview", diff);
        set_optional(&mut event, "patch_preview", patch);
    }
    event
}

pub fn summarize_input(tool_name: &str, tool_input: &Json, file_paths: &[String]) -> String {
    if tool_name == "Bash" {
        let command = tool_input
            .get("command")
            .filter(|c| c.truthy())
            .map_or_else(|| "bash".to_string(), Json::to_js_string);
        return truncate_summary(&command, 220);
    }
    if !file_paths.is_empty() {
        return truncate_summary(&format!("{tool_name} {}", file_paths.join(", ")), 220);
    }
    let entries: Vec<(String, Json)> = match tool_input {
        Json::Obj(entries) => entries.clone(),
        Json::Arr(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
        _ => return truncate_summary(tool_name, 220),
    };
    let shallow: Vec<(String, Json)> = entries
        .into_iter()
        .filter(|(k, v)| {
            k != "__proto__" && matches!(v, Json::Str(_) | Json::Num(_) | Json::Bool(_))
        })
        .collect();
    let serialized = if shallow.is_empty() {
        tool_name.to_string()
    } else {
        Json::Obj(shallow).stringify()
    };
    truncate_summary(&serialized, 220)
}

pub fn summarize_output(tool_output: Option<&Json>) -> String {
    let text = match tool_output {
        Some(Json::Str(s)) => s.clone(),
        Some(Json::Num(n)) => js_number(*n),
        Some(Json::Bool(b)) => b.to_string(),
        Some(output @ Json::Obj(_)) => match output.get("output") {
            Some(Json::Str(s)) => s.clone(),
            _ => return String::new(),
        },
        _ => return String::new(),
    };
    truncate_summary(&text, 220)
}

pub fn summarize_tool_response(response: &Json) -> String {
    let mut parts: Vec<String> = ["stdout", "stderr"]
        .iter()
        .filter_map(|field| match response.get(field) {
            Some(Json::Str(s)) => Some(format!("{field}: {} chars", utf16_len(s))),
            _ => None,
        })
        .collect();
    if response.get("interrupted") == Some(&Json::Bool(true)) {
        parts.push("interrupted".to_string());
    }
    if response.get("isImage") == Some(&Json::Bool(true)) {
        parts.push("image".to_string());
    }
    parts.join(", ")
}

fn truthy_text(value: Option<&Json>) -> Option<String> {
    value.filter(|v| v.truthy()).map(Json::to_js_string)
}

pub fn build_activity_row(input: &Json, env: &Env) -> Option<Json> {
    let hook_event = truthy_text(input.get("hook_event_name"))
        .or_else(|| {
            env.get("CLAUDE_HOOK_EVENT_NAME")
                .filter(|v| !v.is_empty())
                .cloned()
        })
        .unwrap_or_default();
    let hook_event = js_trim(&hook_event);
    if !hook_event.is_empty() && hook_event != "PostToolUse" {
        return None;
    }
    let tool_name = truthy_text(input.get("tool_name")).unwrap_or_default();
    let tool_name = js_trim(&tool_name).to_string();
    let session_id = resolve_session_id(input, env).unwrap_or_default();
    if tool_name.is_empty() || session_id.is_empty() {
        return None;
    }
    let tool_input = input
        .get("tool_input")
        .filter(|v| v.truthy())
        .cloned()
        .unwrap_or(Json::Obj(Vec::new()));
    let events = extract_file_events(&tool_name, &tool_input);
    let repo_root = if events.is_empty() {
        None
    } else {
        run_git(&["rev-parse", "--show-toplevel"], &root::cwd(), env).filter(|r| !r.is_empty())
    };
    let file_events: Vec<Json> = events
        .into_iter()
        .map(|event| enrich_file_event(&tool_name, event, repo_root.as_deref(), env))
        .collect();
    let file_paths = if file_events.is_empty() {
        extract_file_paths(&tool_input)
    } else {
        let mut unique: Vec<String> = Vec::new();
        for path in file_events
            .iter()
            .filter_map(|e| e.get("path"))
            .map(Json::to_js_string)
        {
            if !unique.contains(&path) {
                unique.push(path);
            }
        }
        unique
    };
    let output_summary = match input.get("tool_response") {
        None => summarize_output(input.get("tool_output")),
        Some(response) => summarize_tool_response(response),
    };
    let text = |s: String| Json::Str(s);
    Some(Json::Obj(vec![
        (
            "id".to_string(),
            text(format!("tool-{}-{}", now_ms() as u64, random_hex(6))),
        ),
        ("timestamp".to_string(), text(iso_now())),
        ("session_id".to_string(), text(session_id)),
        ("tool_name".to_string(), text(tool_name.clone())),
        (
            "input_summary".to_string(),
            text(summarize_input(&tool_name, &tool_input, &file_paths)),
        ),
        (
            "input_params_json".to_string(),
            text(sanitize_input_params(&tool_input)),
        ),
        ("output_summary".to_string(), text(output_summary)),
        ("duration_ms".to_string(), Json::Num(0.0)),
        (
            "file_paths".to_string(),
            Json::Arr(file_paths.into_iter().map(Json::Str).collect()),
        ),
        ("file_events".to_string(), Json::Arr(file_events)),
    ]))
}

pub fn record(raw: &str, env: &Env) {
    let Some(row) = parse_hook_input(raw)
        .as_ref()
        .and_then(|input| build_activity_row(input, env))
    else {
        return;
    };
    let path = agent_data_home(env).join("metrics").join(METRICS_FILE_NAME);
    let _ = append_file(&path, &format!("{}\n", row.stringify()));
}

pub fn run(ctx: &HookCtx) -> HookResult {
    record(ctx.raw, ctx.env);
    HookResult::Empty
}
