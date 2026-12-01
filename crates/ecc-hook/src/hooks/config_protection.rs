use std::fs;
use std::io;
use std::sync::OnceLock;

use regex::Regex;

use crate::common::fs::posix_basename;
use crate::common::js::Json;
use crate::dispatch::showing_recovery_hints;
use crate::{Env, HookCtx, HookResult};

const PROTECTED_FILES: &[&str] = &[
    ".eslintrc",
    ".eslintrc.js",
    ".eslintrc.cjs",
    ".eslintrc.json",
    ".eslintrc.yml",
    ".eslintrc.yaml",
    "eslint.config.js",
    "eslint.config.mjs",
    "eslint.config.cjs",
    "eslint.config.ts",
    "eslint.config.mts",
    "eslint.config.cts",
    ".prettierrc",
    ".prettierrc.js",
    ".prettierrc.cjs",
    ".prettierrc.json",
    ".prettierrc.yml",
    ".prettierrc.yaml",
    "prettier.config.js",
    "prettier.config.cjs",
    "prettier.config.mjs",
    "biome.json",
    "biome.jsonc",
    ".biome.json",
    ".biome.jsonc",
    ".ruff.toml",
    "ruff.toml",
    ".shellcheckrc",
    ".stylelintrc",
    ".stylelintrc.json",
    ".stylelintrc.yml",
    ".stylelintrc.yaml",
    ".stylelintrc.js",
    ".stylelintrc.cjs",
    ".stylelintrc.mjs",
    "stylelint.config.js",
    "stylelint.config.cjs",
    "stylelint.config.mjs",
    "stylelint.config.ts",
    "stylelint.config.mts",
    "stylelint.config.cts",
    ".markdownlint.json",
    ".markdownlint.jsonc",
    ".markdownlint.yaml",
    ".markdownlint.yml",
    ".markdownlint.cjs",
    ".markdownlint.mjs",
    ".markdownlintrc",
    ".markdownlint-cli2.jsonc",
    ".markdownlint-cli2.yaml",
    ".markdownlint-cli2.cjs",
    ".markdownlint-cli2.mjs",
    ".eslintignore",
    ".prettierignore",
    ".stylelintignore",
    ".markdownlintignore",
];

fn protected_patterns() -> &'static [Regex; 2] {
    static RE: OnceLock<[Regex; 2]> = OnceLock::new();
    RE.get_or_init(|| {
        [
            Regex::new(r"(?i-u)^(eslint|prettier|stylelint|commitlint|oxlint)\.config(\.[A-Za-z0-9_-]+)*\.(js|mjs|cjs|ts|mts|cts)$")
                .expect("config pattern"),
            Regex::new(r"(?i-u)^\.(eslintrc|prettierrc|stylelintrc|markdownlintrc)(\.[A-Za-z0-9_-]+)*\.(js|cjs|mjs|ts|mts|cts|json|jsonc|json5|yml|yaml|toml)$")
                .expect("rc pattern"),
        ]
    })
}

pub fn is_protected_name(basename: &str) -> bool {
    let lower = basename.to_lowercase();
    PROTECTED_FILES.contains(&basename)
        || PROTECTED_FILES.contains(&lower.as_str())
        || protected_patterns().iter().any(|re| re.is_match(basename))
}

fn target_paths(tool_input: Option<&Json>) -> Vec<String> {
    let shared = tool_input.and_then(|t| {
        t.get("file_path")
            .filter(|v| v.truthy())
            .or_else(|| t.get("file").filter(|v| v.truthy()))
    });
    let edits = match tool_input.and_then(|t| t.get("edits")) {
        Some(Json::Arr(items)) => items.iter().map(|edit| edit.get("file_path")).collect(),
        _ => Vec::new(),
    };
    let mut out: Vec<String> = Vec::new();
    for candidate in std::iter::once(shared).chain(edits).flatten() {
        if let Some(path) = candidate.as_str().filter(|p| !p.is_empty()) {
            if !out.iter().any(|seen| seen == path) {
                out.push(path.to_string());
            }
        }
    }
    out
}

fn blocked(stderr: String) -> HookResult {
    HookResult::Object {
        stdout: None,
        stderr: Some(stderr),
        exit_code: Some(2),
        additional_context: None,
    }
}

fn check_target(file_path: &str, env: &Env) -> Option<HookResult> {
    let basename = posix_basename(file_path);
    if !is_protected_name(basename) {
        return None;
    }
    if let Err(e) = fs::symlink_metadata(file_path) {
        if e.kind() == io::ErrorKind::NotFound {
            return None;
        }
    }
    let hint = if showing_recovery_hints(env) {
        " If this is a legitimate config change, disable the config-protection hook temporarily."
    } else {
        ""
    };
    Some(blocked(format!(
        "BLOCKED: Modifying {basename} is not allowed. Fix the source code to satisfy linter/formatter rules instead of weakening the config.{hint}"
    )))
}

pub fn run(ctx: &HookCtx) -> HookResult {
    if ctx.truncated {
        let retry = if showing_recovery_hints(ctx.env) {
            "Retry with a smaller edit or disable the config-protection hook temporarily."
        } else {
            "Retry with a smaller edit."
        };
        return blocked(format!(
            "BLOCKED: Hook input exceeded {} bytes. Refusing to bypass config-protection on a truncated payload. {retry}",
            ctx.max_stdin
        ));
    }
    let input = Json::parse(ctx.raw);
    let tool_input = input.as_ref().and_then(|i| i.get("tool_input"));
    target_paths(tool_input)
        .iter()
        .find_map(|path| check_target(path, ctx.env))
        .unwrap_or(HookResult::Empty)
}
