use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::flags::{self, check_hook};
use crate::input::{self, Input};
use crate::node_fallback::{self, NodeCall, NodeOutcome};
use crate::output::{self, write_stderr, write_stderr_line, write_stdout};
use crate::registry::{self, Hook, Launch, Route};
use crate::root;
use crate::watchdog;
use crate::{Env, HookCtx, HookResult};

const BOOTSTRAP_TIMEOUT_MS: u64 = 30_000;
const LIFECYCLE_MAX_TIMEOUT_MS: u64 = 300_000;
const RUN_WITH_FLAGS: &str = "scripts/hooks/run-with-flags.js";
const GATEGUARD_HOOKS: [&str; 3] = [
    "pre:bash:gateguard-fact-force",
    "pre:powershell:gateguard-fact-force",
    "pre:edit-write:gateguard-fact-force",
];

pub fn run(args: &[String]) -> i32 {
    let Some(hook) = args.get(1).and_then(|id| registry::find(id)) else {
        write_stderr("[ecc-hook] unknown hook id\n");
        return 0;
    };
    let mut env = crate::env_snapshot();
    let root = root::plugin_root(&env);
    env.insert("CLAUDE_PLUGIN_ROOT".to_string(), root.display().to_string());
    match hook.launch {
        Launch::Direct => run_direct(hook, &root, &env),
        Launch::Lifecycle(budget) => run_lifecycle(hook, budget, env),
        Launch::Flags | Launch::Bootstrap => run_bootstrap(hook, env),
    }
}

fn first_trimmed(env: &Env, keys: &[&str]) -> String {
    keys.iter()
        .filter_map(|k| env.get(*k))
        .map(|v| v.trim().to_string())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

fn read_input(env: &Env, honor_upstream: bool) -> (Input, usize) {
    let mut diagnostic = |message: &str| input::stderr_diagnostic(message);
    let max_stdin = input::resolve_max_stdin(
        env.get("ECC_HOOK_INPUT_MAX_BYTES").map(String::as_str),
        &mut diagnostic,
    );
    let idle = input::resolve_idle_timeout(
        env.get("ECC_HOOK_INPUT_IDLE_TIMEOUT_MS")
            .map(String::as_str),
        &mut diagnostic,
    );
    let upstream = honor_upstream
        && input::is_truthy_flag(
            env.get("ECC_HOOK_INPUT_TRUNCATED_UPSTREAM")
                .map(String::as_str),
        );
    let input = input::read_bounded(std::io::stdin(), max_stdin, upstream, idle, &mut diagnostic);
    (input, max_stdin)
}

fn child_env(env: &Env, root: &str, max_stdin: usize, input: &Input) -> Env {
    let mut child = env.clone();
    child.insert("CLAUDE_PLUGIN_ROOT".to_string(), root.to_string());
    child.insert("ECC_PLUGIN_ROOT".to_string(), root.to_string());
    child.insert(
        "ECC_HOOK_INPUT_MAX_BYTES".to_string(),
        max_stdin.to_string(),
    );
    child.insert(
        "ECC_HOOK_INPUT_TRUNCATED_UPSTREAM".to_string(),
        if input.truncated { "1" } else { "0" }.to_string(),
    );
    child.insert("ECC_HOOK_CONTEXT_JSON".to_string(), input.context.to_json());
    child
}

fn disabled(hook: &Hook, env: &Env) -> bool {
    let gate = check_hook(hook.flag_id, Some(hook.profiles), env);
    if gate.enabled {
        return false;
    }
    if let Some(warning) = gate.warning {
        write_stderr(&warning);
    }
    true
}

fn run_direct(hook: &Hook, root: &Path, env: &Env) -> i32 {
    let handler = match hook.route {
        Route::Native(handler) => handler,
        Route::Node(script) => {
            let reason = node_fallback::exec(root.join(script), hook.args, env);
            write_stderr(&format!("[ecc-hook] {reason}\n"));
            return 0;
        }
    };
    watchdog::install("PostToolUse dispatcher", env);
    let (input, max_stdin) = read_input(env, true);
    let ctx = HookCtx {
        hook_id: hook.flag_id,
        raw: &input.raw,
        truncated: input.truncated,
        max_stdin,
        plugin_root: root.to_path_buf(),
        env,
        context: &input.context,
    };
    match panic::catch_unwind(AssertUnwindSafe(|| handler(&ctx))) {
        Ok(HookResult::Object {
            stdout,
            stderr,
            exit_code,
            ..
        }) => {
            write_stderr(stderr.as_deref().unwrap_or(""));
            write_stdout(stdout.as_deref().unwrap_or("").as_bytes());
            exit_code.unwrap_or(0)
        }
        Ok(other) => {
            let (stdout, code) = resolve_hook_result(other);
            write_stdout(stdout.as_bytes());
            code
        }
        Err(payload) => {
            write_stderr(&format!(
                "[Hook] PostToolUse dispatcher failed: {}\n",
                panic_message(payload.as_ref())
            ));
            0
        }
    }
}

fn runner_args(hook: &Hook, script: &str) -> Vec<String> {
    vec![
        hook.flag_id.to_string(),
        script.to_string(),
        hook.profiles.to_string(),
    ]
}

fn run_bootstrap(hook: &Hook, mut env: Env) -> i32 {
    watchdog::install("plugin hook bootstrap", &env);
    let (input, max_stdin) = read_input(&env, false);
    let root_dir = first_trimmed(
        &env,
        &["QODER_PLUGIN_ROOT", "CLAUDE_PLUGIN_ROOT", "ECC_PLUGIN_ROOT"],
    );
    if input.truncated {
        write_stderr(&format!(
            "[Hook] bootstrap: stdin exceeded {max_stdin} bytes; forwarded a bounded prefix\n"
        ));
    }
    write_stderr(&root::ensure_agent_data_home_env(&mut env));
    let env = child_env(&env, &root_dir, max_stdin, &input);
    let raw = input.raw.as_bytes();
    if hook.launch == Launch::Flags && !input.truncated && disabled(hook, &env) {
        output::bootstrap_passthrough(raw, b"", Some(0));
        return 0;
    }
    let script = match hook.route {
        Route::Native(handler) => {
            let (stdout, code) = run_native(hook, handler, &input, max_stdin, &root_dir, &env);
            output::bootstrap_passthrough(raw, stdout.as_bytes(), Some(code));
            return code;
        }
        Route::Node(script) => script,
    };
    let outcome = match hook.launch {
        Launch::Flags => node_fallback::run(NodeCall {
            script: PathBuf::from(&root_dir).join(RUN_WITH_FLAGS),
            args: runner_args(hook, script),
            stdin: raw,
            env: &env,
            timeout: None,
            capture_stdout: true,
            capture_stderr: false,
        }),
        _ => node_fallback::run(NodeCall {
            script: PathBuf::from(&root_dir).join(script),
            args: hook.args.iter().map(|a| a.to_string()).collect(),
            stdin: raw,
            env: &env,
            timeout: Some(Duration::from_millis(BOOTSTRAP_TIMEOUT_MS)),
            capture_stdout: true,
            capture_stderr: true,
        }),
    };
    output::bootstrap_passthrough(raw, &outcome.stdout, outcome.status);
    write_stderr(&String::from_utf8_lossy(&outcome.stderr));
    if let Some(reason) = outcome.failure_reason("terminated by signal ") {
        write_stderr(&format!("[Hook] bootstrap execution failed: {reason}\n"));
        return 0;
    }
    outcome.status.unwrap_or(0)
}

fn run_lifecycle(hook: &Hook, budget_ms: u64, env: Env) -> i32 {
    watchdog::install("lifecycle hook bootstrap", &env);
    let (input, max_stdin) = read_input(&env, true);
    let plugin_root = ["CLAUDE_PLUGIN_ROOT", "ECC_PLUGIN_ROOT"]
        .iter()
        .filter_map(|k| env.get(*k))
        .find(|v| !v.is_empty())
        .cloned()
        .unwrap_or_default();
    let resolved = root::resolve(&root::cwd(), Path::new(&plugin_root));
    let runner = resolved.join(RUN_WITH_FLAGS);
    if plugin_root.is_empty() || !runner.exists() {
        write_stderr(
            "[Hook] lifecycle bootstrap could not resolve ECC plugin root; skipping hook\n",
        );
        return 0;
    }
    if input.truncated {
        write_stderr(&format!(
            "[Hook] lifecycle stdin exceeded {max_stdin} bytes; forwarded a bounded prefix\n"
        ));
    }
    let timeout = if budget_ms == 0 {
        BOOTSTRAP_TIMEOUT_MS
    } else {
        budget_ms.min(LIFECYCLE_MAX_TIMEOUT_MS)
    };
    let root_text = resolved.display().to_string();
    let mut env = child_env(&env, &root_text, max_stdin, &input);
    if !input.truncated && disabled(hook, &env) {
        return 0;
    }
    env.insert(
        "ECC_HOOK_DEADLINE_MS".to_string(),
        (watchdog::now_ms() + timeout).to_string(),
    );
    let script = match hook.route {
        Route::Native(handler) => {
            let (stdout, code) = run_native(hook, handler, &input, max_stdin, &root_text, &env);
            if stdout != input.raw {
                write_stdout(stdout.as_bytes());
            }
            return code;
        }
        Route::Node(script) => script,
    };
    let outcome: NodeOutcome = node_fallback::run(NodeCall {
        script: runner,
        args: runner_args(hook, script),
        stdin: input.raw.as_bytes(),
        env: &env,
        timeout: Some(Duration::from_millis(timeout)),
        capture_stdout: true,
        capture_stderr: true,
    });
    let failure = outcome.failure_reason("signal ");
    let mut stderr = String::from_utf8_lossy(&outcome.stderr).into_owned();
    let mut code = outcome.status.unwrap_or(0);
    if let Some(reason) = &failure {
        stderr.push_str(&format!(
            "[Hook] lifecycle runner failed for {}: {reason}\n",
            hook.id
        ));
        code = 1;
    }
    if failure.is_none() && outcome.stdout != input.raw.as_bytes() {
        write_stdout(&outcome.stdout);
    }
    write_stderr(&stderr);
    code
}

pub fn showing_recovery_hints(env: &Env) -> bool {
    matches!(
        env.get("ECC_SHOW_RECOVERY_HINTS")
            .map(|v| v.trim().to_lowercase())
            .as_deref(),
        Some("1" | "true" | "on" | "enabled" | "enable" | "yes")
    )
}

pub fn truncation_block(hook: &Hook, max_stdin: usize, env: &Env) -> Option<String> {
    if !hook.fail_closed {
        return None;
    }
    if GATEGUARD_HOOKS.contains(&hook.flag_id) {
        let value = env
            .get("ECC_GATEGUARD")
            .map(|v| v.trim().to_lowercase())
            .unwrap_or_default();
        let legacy = env.get("GATEGUARD_DISABLED").map(|v| v.trim()) == Some("1");
        if legacy || ["0", "false", "off", "disabled", "disable"].contains(&value.as_str()) {
            return None;
        }
    }
    if hook.flag_id == "pre:mcp-health-check"
        && input::is_truthy_flag(env.get("ECC_MCP_HEALTH_FAIL_OPEN").map(String::as_str))
    {
        return None;
    }
    let tail = if showing_recovery_hints(env) {
        " Retry with a smaller tool input or explicitly disable this hook."
    } else {
        " Retry with a smaller tool input."
    };
    Some(format!(
        "BLOCKED: Hook input exceeded {max_stdin} bytes, so {} could not safely inspect the complete request.{tail}",
        hook.flag_id
    ))
}

fn dry_run_preview(hook: &Hook, script: &str, raw: &str) -> String {
    let mut parts = vec![
        format!("[DryRun] Hook \"{}\" would execute: {script}", hook.flag_id),
        format!("(enabled=true, profiles={})", hook.profiles),
    ];
    if let Ok(Value::Object(payload)) = serde_json::from_str::<Value>(raw) {
        let text = |v: Option<&Value>| v.map(output::js_or_empty).unwrap_or_default();
        let tool = text(payload.get("tool"));
        let (mut target, mut command) = (String::new(), String::new());
        if let Some(Value::Object(tool_input)) = payload.get("tool_input") {
            let file_path = tool_input.get("file_path").filter(|v| flags::js_truthy(v));
            target = text(file_path.or_else(|| tool_input.get("path")));
            command = text(tool_input.get("command"));
        }
        for (label, value) in [("tool", tool), ("target", target), ("command", command)] {
            if !value.is_empty() {
                parts.push(format!("{label}={value}"));
            }
        }
    }
    format!("{}\n", parts.join(" "))
}

pub fn resolve_hook_result(result: HookResult) -> (String, i32) {
    match result {
        HookResult::Empty => (String::new(), 0),
        HookResult::Text(text) => (text, 0),
        HookResult::Object {
            stdout,
            stderr,
            exit_code,
            additional_context,
        } => {
            write_stderr_line(stderr.as_deref().unwrap_or(""));
            let code = exit_code.unwrap_or(0);
            if let Some(context) = additional_context {
                return (output::build_pretooluse_additional_context(&context), code);
            }
            (stdout.unwrap_or_default(), code)
        }
    }
}

pub(crate) fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_string())
}

pub fn run_native(
    hook: &Hook,
    handler: fn(&HookCtx) -> HookResult,
    input: &Input,
    max_stdin: usize,
    plugin_root: &str,
    env: &Env,
) -> (String, i32) {
    if input.truncated {
        write_stderr(&format!(
            "[Hook] stdin exceeded {max_stdin} bytes for {}; suppressing raw passthrough\n",
            hook.flag_id
        ));
    }
    if !flags::is_hook_enabled(hook.flag_id, Some(hook.profiles), env) {
        return (String::new(), 0);
    }
    if flags::is_dry_run(env) {
        write_stderr(&dry_run_preview(hook, hook.id, &input.raw));
        return (String::new(), 0);
    }
    if input.truncated {
        if let Some(block) = truncation_block(hook, max_stdin, env) {
            write_stderr_line(&block);
            return (String::new(), 2);
        }
    }
    let ctx = HookCtx {
        hook_id: hook.flag_id,
        raw: &input.raw,
        truncated: input.truncated,
        max_stdin,
        plugin_root: PathBuf::from(plugin_root),
        env,
        context: &input.context,
    };
    let (stdout, code) = match panic::catch_unwind(AssertUnwindSafe(|| handler(&ctx))) {
        Ok(result) => resolve_hook_result(result),
        Err(payload) => {
            write_stderr(&format!(
                "[Hook] run() error for {}: {}\n",
                hook.flag_id,
                panic_message(payload.as_ref())
            ));
            (String::new(), 0)
        }
    };
    if input.truncated && stdout == input.raw {
        return (String::new(), code);
    }
    (stdout, code)
}
