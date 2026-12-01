use std::fs::OpenOptions;
use std::io::Write;
use std::sync::LazyLock;

use regex::Regex;

use crate::common::fs::{node_tmpdir, read_file};
use crate::common::js::{js_trim, sha1_hex, Json};
use crate::common::session::hook_session_id;
use crate::{root, HookCtx, HookResult};

static FRONTEND_EXTENSIONS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\.(astro|css|html|jsx|scss|svelte|tsx|vue)$").unwrap());
static GENERIC_SIGNALS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (r"(?i-u)\bget started\b", "\"Get Started\" CTA copy"),
        (r"(?i-u)\blearn more\b", "\"Learn more\" CTA copy"),
        (r"(?-u)\bgrid-cols-(3|4)\b", "uniform multi-card grid"),
        (
            r"(?-u)\bbg-gradient-to-[trbl]",
            "stock gradient utility usage",
        ),
        (r"(?-u)\btext-center\b", "centered default layout cues"),
        (r"(?i-u)\bfont-(sans|inter)\b", "default font utility"),
    ]
    .into_iter()
    .map(|(pattern, label)| (Regex::new(pattern).unwrap(), label))
    .collect()
});
static JS_TS_EXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\.(?:[cm]?[jt]s|[jt]sx)$").unwrap());
static CONSOLE_WARN_EXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\.(ts|tsx|js|jsx)$").unwrap());

const CHECKLIST: [&str; 5] = [
    "visual hierarchy with real contrast",
    "intentional spacing rhythm",
    "depth, layering, or overlap",
    "purposeful hover and focus states",
    "color and typography that feel specific",
];

fn object(stdout: &str, stderr: String) -> HookResult {
    HookResult::Object {
        stdout: Some(stdout.to_string()),
        stderr: Some(stderr),
        exit_code: Some(0),
        additional_context: None,
    }
}

fn tool_input(input: &Json) -> Option<&Json> {
    input.get("tool_input").filter(|v| v.truthy())
}

fn edit_paths(tool_input: Option<&Json>) -> Vec<String> {
    match tool_input.and_then(|t| t.get("edits")) {
        Some(Json::Arr(edits)) => edits
            .iter()
            .filter_map(|edit| edit.get("file_path").filter(|v| v.truthy()))
            .map(Json::to_js_string)
            .filter(|p| !p.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

pub fn design_quality_check(ctx: &HookCtx) -> HookResult {
    let input = if js_trim(ctx.raw).is_empty() {
        Json::Obj(Vec::new())
    } else {
        match Json::parse(ctx.raw) {
            Some(input) => input,
            None => return HookResult::Text(ctx.raw.to_string()),
        }
    };
    let tool_input = tool_input(&input);
    let file_paths = match tool_input
        .and_then(|t| t.get("file_path"))
        .filter(|v| v.truthy())
    {
        Some(path) => vec![path.to_js_string()],
        None => edit_paths(tool_input),
    };
    let frontend: Vec<String> = file_paths
        .into_iter()
        .filter(|p| FRONTEND_EXTENSIONS.is_match(p))
        .collect();
    if frontend.is_empty() {
        return HookResult::Text(ctx.raw.to_string());
    }
    let mut findings = Vec::new();
    for path in &frontend {
        let content = read_file(&root::resolve(&root::cwd(), path.as_ref())).unwrap_or_default();
        findings.extend(
            GENERIC_SIGNALS
                .iter()
                .filter(|(re, _)| re.is_match(&content))
                .map(|(_, label)| *label),
        );
    }
    let signal_lines = if findings.is_empty() {
        "  - no obvious canned-template strings detected".to_string()
    } else {
        findings
            .iter()
            .map(|f| format!("  - {f}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let warning = [
        "[Hook] DESIGN CHECK: frontend file(s) modified:".to_string(),
        frontend
            .iter()
            .map(|p| format!("  - {p}"))
            .collect::<Vec<_>>()
            .join("\n"),
        "[Hook] Review for generic/template drift. Frontend should have:".to_string(),
        CHECKLIST
            .iter()
            .map(|c| format!("  - {c}"))
            .collect::<Vec<_>>()
            .join("\n"),
        "[Hook] Heuristic signals:".to_string(),
        signal_lines,
    ]
    .join("\n");
    object(ctx.raw, warning)
}

pub fn accumulator(ctx: &HookCtx) -> HookResult {
    let Some(input) = Json::parse(ctx.raw) else {
        return HookResult::Text(ctx.raw.to_string());
    };
    if matches!(input, Json::Null) {
        return HookResult::Text(ctx.raw.to_string());
    }
    let session = hook_session_id(ctx.raw, ctx.env);
    let raw_id = if session.is_empty() {
        sha1_hex(root::cwd().display().to_string().as_str())[..12].to_string()
    } else {
        session
    };
    let id: String = raw_id
        .chars()
        .flat_map(|c| {
            let keep = c.is_ascii_alphanumeric() || c == '_' || c == '-';
            let (ch, count) = if keep { (c, 1) } else { ('_', c.len_utf16()) };
            std::iter::repeat_n(ch, count)
        })
        .take(64)
        .collect();
    let file = node_tmpdir(ctx.env).join(format!("ecc-edited-{id}.txt"));
    let tool_input = input.get("tool_input");
    let mut paths: Vec<String> = tool_input
        .and_then(|t| t.get("file_path"))
        .filter(|v| v.truthy())
        .map(Json::to_js_string)
        .into_iter()
        .collect();
    if let Some(Json::Arr(edits)) = tool_input.and_then(|t| t.get("edits")) {
        paths.extend(
            edits
                .iter()
                .filter_map(|e| e.get("file_path").filter(|v| v.truthy()))
                .map(Json::to_js_string),
        );
    }
    for path in paths.iter().filter(|p| JS_TS_EXT.is_match(p)) {
        let appended = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)
            .and_then(|mut f| f.write_all(format!("{path}\n").as_bytes()));
        if appended.is_err() {
            break;
        }
    }
    HookResult::Text(ctx.raw.to_string())
}

pub fn console_warn(ctx: &HookCtx) -> HookResult {
    let mut warnings: Vec<String> = Vec::new();
    let file_path = Json::parse(ctx.raw).and_then(|input| {
        input
            .get("tool_input")
            .and_then(|t| t.get("file_path"))
            .and_then(Json::as_str)
            .map(str::to_string)
    });
    if let Some(path) = file_path.filter(|p| CONSOLE_WARN_EXT.is_match(p)) {
        let content = read_file(path.as_ref()).unwrap_or_default();
        let matches: Vec<String> = content
            .split('\n')
            .enumerate()
            .filter(|(_, line)| line.contains("console.log"))
            .map(|(i, line)| format!("{}: {}", i + 1, js_trim(line)))
            .collect();
        if !matches.is_empty() {
            warnings.push(format!("[Hook] WARNING: console.log found in {path}"));
            warnings.extend(matches.into_iter().take(5));
            warnings.push("[Hook] Remove console.log before committing".to_string());
        }
    }
    object(ctx.raw, warnings.join("\n"))
}
