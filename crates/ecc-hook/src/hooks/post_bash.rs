use std::sync::LazyLock;

use regex::Regex;

use super::governance_capture::tool_result_text;
use super::posttooluse_dispatcher::append_line;
use crate::common::js::Json;
use crate::common::js_hooks::{run_batch, JsCall, JsOutcome};
use crate::flags;
use crate::{HookCtx, HookResult};

type Check = fn(&Json) -> Option<String>;

const COMMAND_LOG: &str = "scripts/hooks/post-bash-command-log.js";
const NOT_EOL: &str = r"[^\n\r\u{2028}\u{2029}]";

static PR_CREATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u:\b)gh\s+pr\s+create(?-u:\b)").unwrap());
static PR_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"https://github\.com/[^/]+/[^/]+/pull/[0-9]+").unwrap());
static PR_REPO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"https://github\.com/([^/]+/[^/]+)/pull/[0-9]+").unwrap());
static PR_NUM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"{NOT_EOL}+/pull/([0-9]+)")).unwrap());
static BUILD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(npm run build|pnpm build|yarn build)").unwrap());

fn command(input: &Json) -> String {
    input
        .get("tool_input")
        .and_then(|t| t.get("command"))
        .filter(|v| v.truthy())
        .map(Json::to_js_string)
        .unwrap_or_default()
}

fn pr_created(input: &Json) -> Option<String> {
    if !PR_CREATE.is_match(&command(input)) {
        return None;
    }
    let text = tool_result_text(input);
    let url = PR_URL.find(&text)?.as_str();
    let repo = PR_REPO.replace(url, "$1");
    let num = PR_NUM.replace(url, "$1");
    Some(format!(
        "[Hook] PR created: {url}\n[Hook] To review: gh pr review {num} --repo {repo}"
    ))
}

fn build_complete(input: &Json) -> Option<String> {
    BUILD
        .is_match(&command(input))
        .then(|| "[Hook] Build completed - async analysis running in background".to_string())
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let env = ctx.env;
    let mut stderr = String::new();
    let logs: Vec<JsCall> = [
        ("post:bash:command-log-audit", "audit"),
        ("post:bash:command-log-cost", "cost"),
    ]
    .into_iter()
    .filter(|(id, _)| flags::is_hook_enabled(id, None, env))
    .map(|(id, mode)| JsCall {
        id,
        module: COMMAND_LOG,
        mode: Some(mode),
    })
    .collect();
    let outcomes = run_batch(&ctx.plugin_root, ctx.raw, &logs, Vec::new(), env);
    for (call, outcome) in logs.iter().zip(outcomes) {
        match outcome {
            JsOutcome::Done { stderr: text, .. } => append_line(&mut stderr, &text),
            JsOutcome::Failed(message) => append_line(
                &mut stderr,
                &format!("[Hook] {} failed: {message}", call.id),
            ),
        }
    }
    let input = Json::parse(ctx.raw).filter(|i| *i != Json::Null);
    let checks: [(&str, Check); 2] = [
        ("post:bash:pr-created", pr_created),
        ("post:bash:build-complete", build_complete),
    ];
    for (id, check) in checks {
        if !flags::is_hook_enabled(id, Some("standard,strict"), env) {
            continue;
        }
        if let Some(text) = input.as_ref().and_then(check) {
            append_line(&mut stderr, &text);
        }
    }
    HookResult::Object {
        stdout: Some(String::new()),
        stderr: Some(stderr),
        exit_code: Some(0),
        additional_context: None,
    }
}
