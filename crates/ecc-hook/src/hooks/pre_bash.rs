use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;

use crate::common::js::{Json, JS_SPACE_CLASS};
use crate::dispatch::panic_message;
use crate::flags::{is_hook_enabled, js_truthy};
use crate::hooks::{block_no_verify, dev_command, pre_bash_commit_quality};
use crate::node_fallback::run_command;
use crate::output::{
    build_pretooluse_additional_context, normalize_additional_context, write_stderr,
};
use crate::{Env, HookCtx, HookResult};

const GATEGUARD_TIMEOUT: Duration = Duration::from_secs(30);
const GATEGUARD_BRIDGE: &str = r#"const raw = require('fs').readFileSync(0, 'utf8');
const { run } = require(process.argv[1]);
const has = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
let envelope;
try {
  const r = run(raw);
  if (typeof r === 'string' || Buffer.isBuffer(r)) {
    envelope = { kind: 'string', value: String(r) };
  } else if (r && typeof r === 'object') {
    envelope = {
      kind: 'object',
      hasStdout: has(r, 'stdout'),
      stdout: has(r, 'stdout') ? String(r.stdout ?? '') : null,
      stderr: typeof r.stderr === 'string' ? r.stderr : null,
      exitCode: Number.isInteger(r.exitCode) ? r.exitCode : null,
      hasAdditionalContext: has(r, 'additionalContext'),
      additionalContext: r.additionalContext === undefined ? null : r.additionalContext
    };
  } else {
    envelope = { kind: 'none' };
  }
} catch (error) {
  envelope = { kind: 'error', message: String(error && error.message) };
}
process.stdout.write('\n' + JSON.stringify(envelope) + '\n');
"#;

type SubHook = fn(&str, &HookCtx) -> Step;

struct PreBashHook {
    id: &'static str,
    profiles: Option<&'static str>,
    run: SubHook,
}

const PRE_BASH_HOOKS: &[PreBashHook] = &[
    PreBashHook {
        id: "pre:bash:block-no-verify",
        profiles: Some("minimal,standard,strict"),
        run: |raw, ctx| Step::from(block_no_verify::run(raw, ctx.env)),
    },
    PreBashHook {
        id: "pre:bash:auto-tmux-dev",
        profiles: None,
        run: |raw, _| Step::from(HookResult::Text(auto_tmux_dev(raw))),
    },
    PreBashHook {
        id: "pre:bash:tmux-reminder",
        profiles: Some("strict"),
        run: |raw, ctx| Step::from(tmux_reminder(raw, ctx.env)),
    },
    PreBashHook {
        id: "pre:bash:git-push-reminder",
        profiles: Some("strict"),
        run: |raw, _| Step::from(git_push_reminder(raw)),
    },
    PreBashHook {
        id: "pre:bash:commit-quality",
        profiles: Some("strict"),
        run: |raw, ctx| Step::from(pre_bash_commit_quality::run(raw, ctx.env)),
    },
    PreBashHook {
        id: "pre:bash:gateguard-fact-force",
        profiles: Some("standard,strict"),
        run: gateguard_fact_force,
    },
];

#[derive(Default)]
struct Step {
    is_string: bool,
    has_stdout: bool,
    stdout: String,
    stderr: String,
    exit_code: Option<i32>,
    has_additional_context: bool,
    additional_context: Option<Value>,
    error: Option<String>,
}

impl From<HookResult> for Step {
    fn from(result: HookResult) -> Step {
        match result {
            HookResult::Empty => Step::default(),
            HookResult::Text(text) => Step {
                is_string: true,
                stdout: text,
                ..Step::default()
            },
            HookResult::Object {
                stdout,
                stderr,
                exit_code,
                additional_context,
            } => Step {
                has_stdout: stdout.is_some(),
                stdout: stdout.unwrap_or_default(),
                stderr: stderr.unwrap_or_default(),
                exit_code,
                has_additional_context: additional_context.is_some(),
                additional_context,
                ..Step::default()
            },
        }
    }
}

impl Step {
    fn next_raw(&self, previous: &str) -> String {
        if self.is_string || (!self.has_additional_context && self.has_stdout) {
            return self.stdout.clone();
        }
        if self.has_additional_context || self.exit_code.is_none_or(|code| code == 0) {
            return previous.to_string();
        }
        String::new()
    }
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let mut current = ctx.raw.to_string();
    let mut modified = false;
    let mut stderr = String::new();
    let mut context = String::new();
    for hook in PRE_BASH_HOOKS {
        if !is_hook_enabled(hook.id, hook.profiles, ctx.env) {
            continue;
        }
        let step = match panic::catch_unwind(AssertUnwindSafe(|| (hook.run)(&current, ctx))) {
            Ok(step) => step,
            Err(payload) => Step {
                error: Some(panic_message(payload.as_ref())),
                ..Step::default()
            },
        };
        if let Some(message) = &step.error {
            stderr.push_str(&format!("[Hook] {} failed: {message}\n", hook.id));
            continue;
        }
        let next = step.next_raw(&current);
        if next != current {
            modified = true;
        }
        current = next;
        if !step.stderr.is_empty() {
            stderr.push_str(&step.stderr);
            if !step.stderr.ends_with('\n') {
                stderr.push('\n');
            }
        }
        if let Some(value) = step.additional_context.as_ref().filter(|v| js_truthy(v)) {
            context = combine_additional_context(&context, value);
        }
        let code = step.exit_code.unwrap_or(0);
        if code == 0 && modified && is_permission_deny(&current) {
            return finish(current, stderr, 0);
        }
        if code != 0 {
            return finish(if modified { current } else { String::new() }, stderr, code);
        }
    }
    let output = if !context.is_empty() {
        build_pretooluse_additional_context(&Value::String(context))
    } else if modified {
        current
    } else {
        String::new()
    };
    finish(output, stderr, 0)
}

fn finish(stdout: String, stderr: String, code: i32) -> HookResult {
    HookResult::Object {
        stdout: Some(stdout),
        stderr: (!stderr.is_empty()).then_some(stderr),
        exit_code: Some(code),
        additional_context: None,
    }
}

fn combine_additional_context(current: &str, next: &Value) -> String {
    let current = normalize_additional_context(&Value::String(current.to_string()));
    let next = normalize_additional_context(next);
    if current.is_empty() {
        return next;
    }
    if next.is_empty() {
        return current;
    }
    format!("{current}\n{next}")
}

fn is_permission_deny(raw: &str) -> bool {
    if !raw.contains("permissionDecision") {
        return false;
    }
    serde_json::from_str::<Value>(raw)
        .ok()
        .is_some_and(|parsed| parsed["hookSpecificOutput"]["permissionDecision"] == "deny")
}

fn tool_command(input: &Json) -> Option<Option<&Json>> {
    match input {
        Json::Null => None,
        Json::Obj(_) => Some(input.get("tool_input").and_then(|t| match t {
            Json::Null => None,
            other => other.get("command"),
        })),
        _ => Some(None),
    }
}

fn command_text(input: &Json) -> Option<String> {
    let command = tool_command(input)?;
    Some(
        command
            .filter(|c| c.truthy())
            .map(Json::to_js_string)
            .unwrap_or_default(),
    )
}

pub fn auto_tmux_dev(raw: &str) -> String {
    let Some(mut input) = Json::parse(raw) else {
        return raw.to_string();
    };
    let Some(command) = tool_command(&input).map(|c| c.filter(|c| c.truthy()).cloned()) else {
        return raw.to_string();
    };
    let text = command.as_ref().map(Json::to_js_string).unwrap_or_default();
    if !dev_command::is_dev_server_command(&text) {
        return input.stringify();
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let base = cwd
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut session = String::new();
    for c in base.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            session.push(c);
        } else {
            session.extend(std::iter::repeat_n('_', c.len_utf16()));
        }
    }
    if session.is_empty() {
        session = "dev".to_string();
    }
    if !cfg!(windows) && !tmux_available() {
        return input.stringify();
    }
    let Some(Json::Str(cmd)) = command else {
        return raw.to_string();
    };
    let rewritten = if cfg!(windows) {
        format!(
            "start \"DevServer-{session}\" cmd /k \"{}\"",
            cmd.replace('"', "\"\"")
        )
    } else {
        format!(
            "SESSION=\"{session}\"; tmux kill-session -t \"$SESSION\" 2>/dev/null || true; tmux new-session -d -s \"$SESSION\" '{}' && echo \"[Hook] Dev server started in tmux session '{session}'. View logs: tmux capture-pane -t {session} -p -S -100\"",
            cmd.replace('\'', "'\\''")
        )
    };
    if let Json::Obj(fields) = &mut input {
        if let Some((_, Json::Obj(tool))) = fields.iter_mut().find(|(k, _)| k == "tool_input") {
            match tool.iter_mut().find(|(k, _)| k == "command") {
                Some((_, value)) => *value = Json::Str(rewritten),
                None => tool.push(("command".to_string(), Json::Str(rewritten))),
            }
        }
    }
    input.stringify()
}

fn tmux_available() -> bool {
    Command::new("which")
        .arg("tmux")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.code() == Some(0))
}

fn reminder(lines: [&str; 2]) -> HookResult {
    HookResult::Object {
        stdout: None,
        stderr: None,
        exit_code: Some(0),
        additional_context: Some(Value::Array(
            lines.iter().map(|l| Value::String(l.to_string())).collect(),
        )),
    }
}

pub fn tmux_reminder(raw: &str, env: &Env) -> HookResult {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        Regex::new(r"(npm (install|test)|pnpm (install|test)|yarn (install|test)|bun (install|test)|cargo build|make(?-u:\b)|docker(?-u:\b)|pytest|vitest|playwright)").unwrap()
    });
    let tmux_set = env.get("TMUX").is_some_and(|v| !v.is_empty());
    match Json::parse(raw).as_ref().and_then(command_text) {
        Some(cmd) if !cfg!(windows) && !tmux_set && pattern.is_match(&cmd) => reminder([
            "[Hook] Consider running in tmux for session persistence",
            "[Hook] tmux new -s dev  |  tmux attach -t dev",
        ]),
        _ => HookResult::Text(raw.to_string()),
    }
}

pub fn git_push_reminder(raw: &str) -> HookResult {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN
        .get_or_init(|| Regex::new(&format!(r"(?-u:\b)git{JS_SPACE_CLASS}+push(?-u:\b)")).unwrap());
    match Json::parse(raw).as_ref().and_then(command_text) {
        Some(cmd) if pattern.is_match(&cmd) => reminder([
            "[Hook] Review changes before push...",
            "[Hook] Continuing with push (remove this hook to add interactive review)",
        ]),
        _ => HookResult::Text(raw.to_string()),
    }
}

fn gateguard_fact_force(raw: &str, ctx: &HookCtx) -> Step {
    let script = Path::new(&ctx.plugin_root).join("scripts/hooks/gateguard-fact-force.js");
    let mut cmd = Command::new("node");
    cmd.arg("-e")
        .arg(GATEGUARD_BRIDGE)
        .arg(&script)
        .env_clear()
        .envs(ctx.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let outcome = run_command(cmd, "node", raw.as_bytes(), Some(GATEGUARD_TIMEOUT));
    write_stderr(&String::from_utf8_lossy(&outcome.stderr));
    let stdout = String::from_utf8_lossy(&outcome.stdout);
    let envelope = stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .and_then(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|_| outcome.status == Some(0));
    let Some(envelope) = envelope else {
        let reason = outcome
            .failure_reason("terminated by signal ")
            .unwrap_or_else(|| format!("node exited with status {}", outcome.status.unwrap_or(-1)));
        return Step {
            error: Some(format!("GateGuard bridge failed: {reason}")),
            ..Step::default()
        };
    };
    let text = |key: &str| envelope[key].as_str().map(str::to_string);
    match envelope["kind"].as_str() {
        Some("string") => Step::from(HookResult::Text(text("value").unwrap_or_default())),
        Some("object") => Step {
            has_stdout: envelope["hasStdout"] == true,
            stdout: text("stdout").unwrap_or_default(),
            stderr: text("stderr").unwrap_or_default(),
            exit_code: envelope["exitCode"].as_i64().map(|c| c as i32),
            has_additional_context: envelope["hasAdditionalContext"] == true,
            additional_context: Some(envelope["additionalContext"].clone()),
            ..Step::default()
        },
        Some("error") => Step {
            error: Some(text("message").unwrap_or_default()),
            ..Step::default()
        },
        _ => Step::default(),
    }
}
