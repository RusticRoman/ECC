use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::Value;

use crate::common::env::{
    env_plugin_root, first_trimmed, is_truthy_flag, truthy_var, var_is, ENABLE,
};
use crate::flags::{self, check_hook};
use crate::hooks::gateguard_fact_force::gateguard_disabled;
use crate::input::{self, Input};
use crate::output::{self, write_stderr, write_stderr_line, write_stdout};
use crate::registry::{self, Hook, Launch, Route};
use crate::root;
use crate::watchdog;
use crate::{Env, HookCtx, HookResult};

const BOOTSTRAP_TIMEOUT_MS: u64 = 30_000;
const LIFECYCLE_MAX_TIMEOUT_MS: u64 = 300_000;
const GATEGUARD_HOOKS: [&str; 3] = [
    "pre:bash:gateguard-fact-force",
    "pre:powershell:gateguard-fact-force",
    "pre:edit-write:gateguard-fact-force",
];

pub fn run_guarded(args: &[String]) -> i32 {
    panic::catch_unwind(|| run(args)).unwrap_or_else(|_| {
        write_stderr("[Hook] ecc-hook panic\n");
        args.get(1)
            .and_then(|id| registry::find(id))
            .map_or(0, |hook| panic_exit_code(hook, &crate::env_snapshot()))
    })
}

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
        && is_truthy_flag(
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
    let Route::Native(handler) = hook.route;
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
    let start = Instant::now();
    let result = panic::catch_unwind(AssertUnwindSafe(|| handler(&ctx)));
    let us = micros_since(start);
    let returned = result.is_ok();
    let (stdout, code) = match result {
        Ok(HookResult::Object {
            stdout,
            stderr,
            exit_code,
            ..
        }) => {
            write_stderr(stderr.as_deref().unwrap_or(""));
            (stdout.unwrap_or_default(), exit_code.unwrap_or(0))
        }
        Ok(other) => resolve_hook_result(other),
        Err(payload) => {
            write_stderr(&format!(
                "[Hook] PostToolUse dispatcher failed: {}\n",
                panic_message(payload.as_ref())
            ));
            (String::new(), panic_exit_code(hook, env))
        }
    };
    write_stdout(stdout.as_bytes());
    let ran = hook.id != "--list"
        && flags::is_hook_enabled(hook.flag_id, Some(hook.profiles), env)
        && !flags::is_dry_run(env);
    let run = NativeRun {
        stdout,
        code,
        us,
        returned,
        ran,
    };
    record_native(hook, &run, &input, env);
    code
}

fn run_bootstrap(hook: &Hook, mut env: Env) -> i32 {
    watchdog::install("plugin hook bootstrap", &env);
    let (input, max_stdin) = read_input(&env, false);
    let root_dir = first_trimmed(
        &env,
        &["QODER_PLUGIN_ROOT", "CLAUDE_PLUGIN_ROOT", "ECC_PLUGIN_ROOT"],
    )
    .unwrap_or_default();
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
    let Route::Native(handler) = hook.route;
    let run = run_native(hook, handler, &input, max_stdin, &root_dir, &env);
    output::bootstrap_passthrough(raw, run.stdout.as_bytes(), Some(run.code));
    record_native(hook, &run, &input, &env);
    run.code
}

fn run_lifecycle(hook: &Hook, budget_ms: u64, mut env: Env) -> i32 {
    let timeout = if budget_ms == 0 {
        BOOTSTRAP_TIMEOUT_MS
    } else {
        budget_ms.min(LIFECYCLE_MAX_TIMEOUT_MS)
    };
    let now = watchdog::now_ms();
    env.insert(
        "ECC_HOOK_DEADLINE_MS".to_string(),
        watchdog::resolve_deadline(now, &env)
            .min(now + timeout)
            .to_string(),
    );
    watchdog::install("lifecycle hook bootstrap", &env);
    let (input, max_stdin) = read_input(&env, true);
    let Some(resolved) = env_plugin_root(&env)
        .map(|plugin_root| root::resolve(&root::cwd(), &plugin_root))
        .filter(|resolved| resolved.join(root::LAUNCHER).is_file())
    else {
        write_stderr(
            "[Hook] lifecycle bootstrap could not resolve ECC plugin root; skipping hook\n",
        );
        return 0;
    };
    if input.truncated {
        write_stderr(&format!(
            "[Hook] lifecycle stdin exceeded {max_stdin} bytes; forwarded a bounded prefix\n"
        ));
    }
    let root_text = resolved.display().to_string();
    let env = child_env(&env, &root_text, max_stdin, &input);
    if !input.truncated && disabled(hook, &env) {
        return 0;
    }
    let Route::Native(handler) = hook.route;
    let run = run_native(hook, handler, &input, max_stdin, &root_text, &env);
    if run.stdout != input.raw {
        write_stdout(run.stdout.as_bytes());
    }
    record_native(hook, &run, &input, &env);
    run.code
}

fn micros_since(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX)
}

pub struct NativeRun {
    pub stdout: String,
    pub code: i32,
    pub us: u64,
    pub returned: bool,
    pub ran: bool,
}

impl NativeRun {
    fn skipped(code: i32) -> NativeRun {
        NativeRun {
            stdout: String::new(),
            code,
            us: 0,
            returned: false,
            ran: false,
        }
    }
}

pub struct HookRun<'a> {
    pub id: &'a str,
    pub event: &'a str,
    pub us: u64,
    pub stdout: &'a str,
    pub code: i32,
    pub returned: bool,
    pub cwd: &'a str,
    pub session_id: &'a str,
}

fn is_catch(run: &HookRun) -> bool {
    if !run.returned {
        return false;
    }
    if run.code == 2 {
        return true;
    }
    let Ok(out) = serde_json::from_str::<Value>(run.stdout.trim()) else {
        return false;
    };
    out.pointer("/hookSpecificOutput/permissionDecision")
        .and_then(Value::as_str)
        == Some("deny")
        || (out.get("decision").and_then(Value::as_str) == Some("block")
            && matches!(run.event, "PreToolUse" | "PostToolUse"))
}

pub fn record_hook(run: &HookRun, env: &Env) {
    let get = |k: &str| env.get(k).cloned();
    if ecc_gain::write_path(get).is_none() {
        return;
    }
    let cwd = if run.cwd.is_empty() {
        root::cwd()
    } else {
        PathBuf::from(run.cwd)
    };
    let hook = ecc_gain::Event {
        v: ecc_gain::SCHEMA,
        ts: ecc_gain::now_secs(),
        tool: "hook".to_string(),
        kind: run.id.to_string(),
        project: ecc_gain::project_of(&cwd),
        session_id: ecc_gain::session_id(run.session_id, get),
        measured: ecc_gain::Amount {
            tokens: 0,
            us: run.us,
            calls: 1,
        },
        tests: None,
        ok: run.code == 0,
    };
    let _ = ecc_gain::record(&hook, get);
    if is_catch(run) {
        let catch = ecc_gain::Event {
            tool: "catch".to_string(),
            measured: ecc_gain::Amount {
                calls: 1,
                ..ecc_gain::Amount::default()
            },
            ..hook
        };
        let _ = ecc_gain::record(&catch, get);
    }
}

fn record_safely(run: &HookRun, env: &Env) {
    let _ = panic::catch_unwind(AssertUnwindSafe(|| record_hook(run, env)));
}

fn record_native(hook: &Hook, run: &NativeRun, input: &Input, env: &Env) {
    if !run.ran {
        return;
    }
    record_safely(
        &HookRun {
            id: hook.id,
            event: &input.context.hook_event_name,
            us: run.us,
            stdout: &run.stdout,
            code: run.code,
            returned: run.returned,
            cwd: &input.context.cwd,
            session_id: &input.context.session_id,
        },
        env,
    );
}

pub fn showing_recovery_hints(env: &Env) -> bool {
    var_is(env, "ECC_SHOW_RECOVERY_HINTS", &ENABLE)
}

pub fn fails_closed(hook: &Hook, env: &Env) -> bool {
    hook.fail_closed
        && !(GATEGUARD_HOOKS.contains(&hook.flag_id) && gateguard_disabled(env))
        && !(hook.flag_id == "pre:mcp-health-check" && truthy_var(env, "ECC_MCP_HEALTH_FAIL_OPEN"))
}

pub fn panic_exit_code(hook: &Hook, env: &Env) -> i32 {
    if fails_closed(hook, env) {
        2
    } else {
        0
    }
}

pub fn truncation_block(hook: &Hook, max_stdin: usize, env: &Env) -> Option<String> {
    if !fails_closed(hook, env) {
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
    if let Ok(Value::Object(payload)) = crate::common::js::from_json_str::<Value>(raw) {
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
) -> NativeRun {
    if input.truncated {
        write_stderr(&format!(
            "[Hook] stdin exceeded {max_stdin} bytes for {}; suppressing raw passthrough\n",
            hook.flag_id
        ));
    }
    if !flags::is_hook_enabled(hook.flag_id, Some(hook.profiles), env) {
        return NativeRun::skipped(0);
    }
    if flags::is_dry_run(env) {
        write_stderr(&dry_run_preview(hook, hook.id, &input.raw));
        return NativeRun::skipped(0);
    }
    if input.truncated {
        if let Some(block) = truncation_block(hook, max_stdin, env) {
            write_stderr_line(&block);
            return NativeRun::skipped(2);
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
    let start = Instant::now();
    let result = panic::catch_unwind(AssertUnwindSafe(|| handler(&ctx)));
    let us = micros_since(start);
    let returned = result.is_ok();
    let (stdout, code) = match result {
        Ok(result) => resolve_hook_result(result),
        Err(payload) => {
            write_stderr(&format!(
                "[Hook] run() error for {}: {}\n",
                hook.flag_id,
                panic_message(payload.as_ref())
            ));
            (String::new(), panic_exit_code(hook, env))
        }
    };
    let stdout = if input.truncated && stdout == input.raw {
        String::new()
    } else {
        stdout
    };
    NativeRun {
        stdout,
        code,
        us,
        returned,
        ran: true,
    }
}
