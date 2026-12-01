use std::panic::{self, AssertUnwindSafe};

use super::{
    governance_capture, observe_runner, post_bash, post_edit, quality_gate, skill_run_tracker,
};
use crate::common::js::Json;
use crate::common::js_hooks::{run_batch, JsCall, JsOutcome};
use crate::flags;
use crate::{HookCtx, HookResult};

const STD: &str = "standard,strict";
const ALL: &str = "minimal,standard,strict";

#[derive(Clone, Copy)]
pub enum Runner {
    Native(fn(&HookCtx) -> HookResult),
    Js,
}

#[derive(Clone, Copy)]
pub struct SubHook {
    pub id: &'static str,
    pub matcher: &'static str,
    pub profiles: &'static str,
    pub script: &'static str,
    pub runner: Runner,
}

const fn sub(
    id: &'static str,
    matcher: &'static str,
    profiles: &'static str,
    script: &'static str,
    runner: Runner,
) -> SubHook {
    SubHook {
        id,
        matcher,
        profiles,
        script,
        runner,
    }
}

pub const SYNC_HOOKS: [SubHook; 8] = [
    sub(
        "post:hookify-runtime",
        "*",
        ALL,
        "scripts/hooks/hookify-runtime.js",
        Runner::Js,
    ),
    sub(
        "post:edit:design-quality-check",
        "Edit|Write|MultiEdit",
        STD,
        "scripts/hooks/design-quality-check.js",
        Runner::Native(post_edit::design_quality_check),
    ),
    sub(
        "post:edit:accumulator",
        "Edit|Write|MultiEdit",
        STD,
        "scripts/hooks/post-edit-accumulator.js",
        Runner::Native(post_edit::accumulator),
    ),
    sub(
        "post:edit:console-warn",
        "Edit",
        STD,
        "scripts/hooks/post-edit-console-warn.js",
        Runner::Native(post_edit::console_warn),
    ),
    sub(
        "post:governance-capture",
        "Bash|PowerShell|Write|Edit|MultiEdit",
        STD,
        "scripts/hooks/governance-capture.js",
        Runner::Native(governance_capture::run),
    ),
    sub(
        "post:session-activity-tracker",
        "*",
        STD,
        "scripts/hooks/session-activity-tracker.js",
        Runner::Js,
    ),
    sub(
        "post:ecc-metrics-bridge",
        "*",
        ALL,
        "scripts/hooks/ecc-metrics-bridge.js",
        Runner::Js,
    ),
    sub(
        "post:ecc-context-monitor",
        "*",
        STD,
        "scripts/hooks/ecc-context-monitor.js",
        Runner::Js,
    ),
];

pub const ASYNC_HOOKS: [SubHook; 4] = [
    sub(
        "post:bash:dispatcher",
        "Bash",
        ALL,
        "scripts/hooks/post-bash-dispatcher.js",
        Runner::Native(post_bash::run),
    ),
    sub(
        "post:quality-gate",
        "Edit|Write|MultiEdit",
        STD,
        "scripts/hooks/quality-gate.js",
        Runner::Native(quality_gate::run),
    ),
    sub(
        "post:observe:continuous-learning",
        "*",
        STD,
        "scripts/hooks/observe-runner.js",
        Runner::Native(observe_runner::run),
    ),
    sub(
        "post:skill:track",
        "Skill",
        STD,
        "scripts/hooks/skill-run-tracker.js",
        Runner::Native(skill_run_tracker::run),
    ),
];

pub struct Normalized {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

pub struct Outcome {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

pub fn matches_tool(matcher: &str, tool_name: &str) -> bool {
    let tool = tool_name.to_lowercase();
    matcher == "*"
        || matcher
            .split('|')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .any(|v| v.to_lowercase() == tool)
}

fn extract_tool_name(raw: &str) -> String {
    Json::parse(raw)
        .and_then(|p| {
            p.get("tool_name")
                .filter(|v| v.truthy())
                .map(Json::to_js_string)
        })
        .unwrap_or_default()
}

fn dry_run_preview(hook: &SubHook, raw: &str) -> String {
    let target = Json::parse(raw)
        .and_then(|p| p.get("tool_input").filter(|v| v.truthy()).cloned())
        .and_then(|input| {
            ["file_path", "path", "command"]
                .iter()
                .find_map(|k| input.get(k).filter(|v| v.truthy()).map(Json::to_js_string))
        })
        .unwrap_or_default();
    let suffix = if target.is_empty() {
        String::new()
    } else {
        format!(" target={target}")
    };
    format!(
        "[DryRun] Hook \"{}\" would execute: {} (enabled=true, profiles={}){suffix}\n",
        hook.id, hook.script, hook.profiles
    )
}

fn envelope(context: &str) -> String {
    Json::Obj(vec![(
        "hookSpecificOutput".to_string(),
        Json::Obj(vec![
            (
                "hookEventName".to_string(),
                Json::Str("PostToolUse".to_string()),
            ),
            (
                "additionalContext".to_string(),
                Json::Str(context.to_string()),
            ),
        ]),
    )])
    .stringify()
}

pub fn normalize(raw: &str, result: HookResult) -> Normalized {
    let (stdout, stderr, exit_code) = match result {
        HookResult::Empty => (String::new(), String::new(), 0),
        HookResult::Text(text) => (text, String::new(), 0),
        HookResult::Object {
            stdout,
            stderr,
            exit_code,
            additional_context,
        } => {
            let stdout = match (stdout, additional_context) {
                (Some(stdout), _) => stdout,
                (None, Some(context)) => envelope(&flags::js_string(&context).unwrap_or_default()),
                (None, None) => String::new(),
            };
            (stdout, stderr.unwrap_or_default(), exit_code.unwrap_or(0))
        }
    };
    Normalized {
        stdout: if stdout == raw { String::new() } else { stdout },
        stderr,
        exit_code,
    }
}

pub fn append_line(current: &mut String, next: &str) {
    if next.is_empty() {
        return;
    }
    current.push_str(next);
    if !next.ends_with('\n') {
        current.push('\n');
    }
}

struct Structured {
    blocked: bool,
    reason: String,
    context: String,
}

fn parse_structured(stdout: &str) -> Option<Structured> {
    let parsed = Json::parse(stdout)?;
    let output = parsed.get("hookSpecificOutput");
    let post_context = || {
        output
            .filter(|o| o.get("hookEventName").and_then(Json::as_str) == Some("PostToolUse"))
            .and_then(|o| o.get("additionalContext"))
            .and_then(Json::as_str)
            .map(str::to_string)
    };
    if parsed.get("decision").and_then(Json::as_str) == Some("block") {
        if let Some(reason) = parsed.get("reason").and_then(Json::as_str) {
            return Some(Structured {
                blocked: true,
                reason: reason.to_string(),
                context: post_context().unwrap_or_default(),
            });
        }
    }
    post_context().map(|context| Structured {
        blocked: false,
        reason: String::new(),
        context,
    })
}

fn contexts_output(contexts: &[&str]) -> Option<(String, Json)> {
    if contexts.is_empty() {
        return None;
    }
    Some((
        "hookSpecificOutput".to_string(),
        Json::Obj(vec![
            (
                "hookEventName".to_string(),
                Json::Str("PostToolUse".to_string()),
            ),
            (
                "additionalContext".to_string(),
                Json::Str(contexts.join("\n")),
            ),
        ]),
    ))
}

pub fn merge_hook_stdout(outputs: &[(&str, String)]) -> (String, String) {
    match outputs {
        [] => return (String::new(), String::new()),
        [(_, only)] => return (only.clone(), String::new()),
        _ => {}
    }
    let structured: Vec<Option<Structured>> =
        outputs.iter().map(|(_, s)| parse_structured(s)).collect();
    let contexts: Vec<&str> = structured
        .iter()
        .flatten()
        .map(|s| s.context.as_str())
        .filter(|c| !c.is_empty())
        .collect();
    if structured.iter().flatten().any(|s| s.blocked) {
        let reason = structured
            .iter()
            .flatten()
            .filter(|s| s.blocked)
            .map(|s| s.reason.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut blocked = vec![
            ("decision".to_string(), Json::Str("block".to_string())),
            ("reason".to_string(), Json::Str(reason)),
        ];
        blocked.extend(contexts_output(&contexts));
        let raw_ids: Vec<&str> = outputs
            .iter()
            .zip(&structured)
            .filter(|(_, s)| s.is_none())
            .map(|((id, _), _)| *id)
            .collect();
        let warning = if raw_ids.is_empty() {
            String::new()
        } else {
            format!(
                "[Hook] raw stdout from {} dropped in favor of a blocking decision",
                raw_ids.join(", ")
            )
        };
        return (Json::Obj(blocked).stringify(), warning);
    }
    if structured.iter().all(Option::is_some) {
        let merged: Vec<(String, Json)> = contexts_output(&contexts).into_iter().collect();
        return (Json::Obj(merged).stringify(), String::new());
    }
    let (kept_id, kept) = outputs
        .last()
        .map(|(id, s)| (*id, s.clone()))
        .unwrap_or_default();
    let dropped: Vec<&str> = outputs[..outputs.len() - 1]
        .iter()
        .map(|(id, _)| *id)
        .collect();
    (
        kept,
        format!(
            "[Hook] stdout from {} dropped in favor of {kept_id}; raw stdout cannot be merged",
            dropped.join(", ")
        ),
    )
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_string())
}

pub fn run_hooks(ctx: &HookCtx, hooks: &[SubHook], tool_name: &str) -> Outcome {
    let env = ctx.env;
    let selected: Vec<&SubHook> = hooks
        .iter()
        .filter(|h| {
            matches_tool(h.matcher, tool_name)
                && flags::is_hook_enabled(h.id, Some(h.profiles), env)
        })
        .collect();
    let mut stderr = String::new();
    if flags::is_dry_run(env) {
        for hook in &selected {
            stderr.push_str(&dry_run_preview(hook, ctx.raw));
        }
        return Outcome {
            stdout: String::new(),
            stderr,
            exit_code: 0,
        };
    }
    let js_calls: Vec<JsCall> = selected
        .iter()
        .filter(|h| matches!(h.runner, Runner::Js))
        .map(|h| JsCall {
            id: h.id,
            module: h.script,
            mode: None,
        })
        .collect();
    let options = vec![
        ("hookEventName", Json::Str("PostToolUse".to_string())),
        ("toolName", Json::Str(tool_name.to_string())),
        ("truncated", Json::Bool(ctx.truncated)),
        ("maxStdin", Json::Num(ctx.max_stdin as f64)),
    ];
    let mut js_results = run_batch(&ctx.plugin_root, ctx.raw, &js_calls, options, env).into_iter();
    let mut outputs: Vec<(&str, String)> = Vec::new();
    let mut exit_code = 0;
    for hook in selected {
        let result = match hook.runner {
            Runner::Native(handler) => {
                let sub_ctx = HookCtx {
                    hook_id: hook.id,
                    raw: ctx.raw,
                    truncated: ctx.truncated,
                    max_stdin: ctx.max_stdin,
                    plugin_root: ctx.plugin_root.clone(),
                    env,
                    context: ctx.context,
                };
                panic::catch_unwind(AssertUnwindSafe(|| handler(&sub_ctx)))
                    .map(|r| normalize(ctx.raw, r))
                    .map_err(|p| panic_message(p.as_ref()))
            }
            Runner::Js => match js_results.next() {
                Some(JsOutcome::Done {
                    stdout,
                    stderr,
                    exit_code,
                }) => Ok(normalize(
                    ctx.raw,
                    HookResult::Object {
                        stdout: Some(stdout.unwrap_or_default()),
                        stderr: Some(stderr),
                        exit_code: Some(exit_code),
                        additional_context: None,
                    },
                )),
                Some(JsOutcome::Failed(message)) => Err(message),
                None => Err("node returned no result".to_string()),
            },
        };
        match result {
            Ok(result) => {
                if !result.stdout.is_empty() {
                    outputs.push((hook.id, result.stdout));
                }
                append_line(&mut stderr, &result.stderr);
                if result.exit_code != 0 {
                    if exit_code == 0 {
                        exit_code = result.exit_code;
                    }
                    append_line(
                        &mut stderr,
                        &format!(
                            "[Hook] {} exited with code {}; continuing",
                            hook.id, result.exit_code
                        ),
                    );
                }
            }
            Err(message) => append_line(
                &mut stderr,
                &format!("[Hook] {} failed: {message}", hook.id),
            ),
        }
    }
    let (stdout, warning) = merge_hook_stdout(&outputs);
    append_line(&mut stderr, &warning);
    let blocked = parse_structured(&stdout).is_some_and(|s| s.blocked);
    Outcome {
        stdout,
        stderr,
        exit_code: if blocked { 0 } else { exit_code },
    }
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let mode = if ctx.hook_id.ends_with(":async") {
        "async"
    } else {
        "sync"
    };
    let configured: &[SubHook] = if mode == "async" {
        &ASYNC_HOOKS
    } else {
        &SYNC_HOOKS
    };
    let hooks = if flags::is_hook_enabled(ctx.hook_id, Some(ALL), ctx.env) {
        configured
    } else {
        &[]
    };
    let tool_name = if ctx.truncated && !ctx.context.tool_name.is_empty() {
        ctx.context.tool_name.clone()
    } else {
        extract_tool_name(ctx.raw)
    };
    let outcome = run_hooks(ctx, hooks, &tool_name);
    let mut stderr = String::new();
    if ctx.truncated {
        stderr.push_str(&format!(
            "[Hook] stdin exceeded {} bytes for PostToolUse {mode}; suppressing pass-through\n",
            ctx.max_stdin
        ));
    }
    stderr.push_str(&outcome.stderr);
    HookResult::Object {
        stdout: Some(outcome.stdout),
        stderr: Some(stderr),
        exit_code: Some(outcome.exit_code),
        additional_context: None,
    }
}
