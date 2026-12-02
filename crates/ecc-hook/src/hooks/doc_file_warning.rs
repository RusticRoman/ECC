use std::sync::OnceLock;

use regex::Regex;
use serde_json::json;

use crate::common::fs::posix_basename;
use crate::common::js::Json;
use crate::{HookCtx, HookResult};

fn adhoc_filename() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(NOTES|TODO|SCRATCH|TEMP|DRAFT|BRAINSTORM|SPIKE|DEBUG|WIP)\.(md|txt)$")
            .expect("adhoc")
    })
}

fn structured_dirs() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(^|/)(docs|\.claude|\.github|commands|skills|benchmarks|templates|\.history|memory)/",
        )
        .expect("structured")
    })
}

pub fn is_suspicious_doc_path(file_path: &str) -> bool {
    let normalized = file_path.replace('\\', "/");
    adhoc_filename().is_match(posix_basename(&normalized))
        && !structured_dirs().is_match(&normalized)
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let Some(input) = Json::parse(ctx.raw) else {
        return HookResult::Empty;
    };
    let file_path = input
        .get("tool_input")
        .and_then(|t| t.get("file_path"))
        .filter(|v| v.truthy())
        .map(Json::to_js_string)
        .unwrap_or_default();
    if file_path.is_empty() || !is_suspicious_doc_path(&file_path) {
        return HookResult::Empty;
    }
    HookResult::Object {
        stdout: None,
        stderr: None,
        exit_code: Some(0),
        additional_context: Some(json!([
            "[Hook] WARNING: Ad-hoc documentation filename detected",
            format!("[Hook] File: {file_path}"),
            "[Hook] Consider using a structured path (e.g. docs/, .claude/, skills/, .github/, benchmarks/, templates/)",
        ])),
    }
}
