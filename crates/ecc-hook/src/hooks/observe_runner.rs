use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::common::js::{js_parse_int, js_trim};
use crate::common::spawn::run_command;
use crate::root;
use crate::{Env, HookCtx, HookResult};

const OBSERVE_RELATIVE_PATH: &str = "skills/continuous-learning-v2/hooks/observe.sh";
const DEFAULT_TIMEOUT_MS: u64 = 9000;
const PROBE_TIMEOUT_MS: u64 = 2000;

fn stderr_only(message: String) -> HookResult {
    HookResult::Object {
        stdout: None,
        stderr: Some(message),
        exit_code: Some(0),
        additional_context: None,
    }
}

fn plugin_root(ctx: &HookCtx) -> String {
    let configured = ctx.plugin_root.to_string_lossy();
    let found = [
        Some(configured.as_ref()),
        ctx.env.get("CLAUDE_PLUGIN_ROOT").map(String::as_str),
        ctx.env.get("ECC_PLUGIN_ROOT").map(String::as_str),
    ]
    .into_iter()
    .flatten()
    .map(js_trim)
    .find(|v| !v.is_empty())
    .map(str::to_string)
    .unwrap_or_else(|| root::plugin_root(ctx.env).display().to_string());
    found
}

fn resolve_on_path(candidate: &str, env: &Env) -> Option<PathBuf> {
    if candidate.contains('/') {
        return Some(PathBuf::from(candidate));
    }
    env.get("PATH")?
        .split(':')
        .filter(|dir| !dir.is_empty())
        .map(|dir| Path::new(dir).join(candidate))
        .find(|path| {
            path.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn find_shell(env: &Env) -> Option<(String, PathBuf)> {
    let configured = env
        .get("BASH")
        .map(|v| js_trim(v).to_string())
        .filter(|v| !v.is_empty());
    let probe_timeout = Duration::from_millis(timeout_ms(env).min(PROBE_TIMEOUT_MS));
    configured
        .into_iter()
        .chain(["bash".to_string(), "sh".to_string()])
        .find_map(|candidate| {
            let program = resolve_on_path(&candidate, env)?;
            let mut probe = Command::new(&program);
            probe
                .args(["-c", ":"])
                .env_clear()
                .envs(env)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            (run_command(probe, &candidate, b"", Some(probe_timeout)).status == Some(0))
                .then_some((candidate, program))
        })
}

fn timeout_ms(env: &Env) -> u64 {
    env.get("ECC_OBSERVE_RUNNER_TIMEOUT_MS")
        .and_then(|v| js_parse_int(v))
        .filter(|n| *n > 0)
        .map_or(DEFAULT_TIMEOUT_MS, |n| n as u64)
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let phase = ctx.hook_id.split(':').next().unwrap_or_default();
    if phase != "pre" && phase != "post" {
        return stderr_only(
            "[Hook] observe runner received an unsupported hook id; skipping observation"
                .to_string(),
        );
    }
    let plugin_root = plugin_root(ctx);
    let observe_path =
        root::resolve(&root::cwd(), Path::new(&plugin_root)).join(OBSERVE_RELATIVE_PATH);
    if !observe_path.exists() {
        return stderr_only(format!(
            "[Hook] observe script not found: {}",
            observe_path.display()
        ));
    }
    let Some((label, shell)) = find_shell(ctx.env) else {
        return stderr_only(
            "[Hook] shell runtime unavailable; skipping continuous-learning observation"
                .to_string(),
        );
    };
    let mut command = Command::new(shell);
    command
        .arg(&observe_path)
        .arg(phase)
        .env_clear()
        .envs(ctx.env)
        .env("CLAUDE_PLUGIN_ROOT", &plugin_root)
        .env("ECC_PLUGIN_ROOT", &plugin_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let outcome = run_command(
        command,
        &label,
        ctx.raw.as_bytes(),
        Some(Duration::from_millis(timeout_ms(ctx.env))),
    );
    let stdout = String::from_utf8_lossy(&outcome.stdout).into_owned();
    let mut stderr = String::from_utf8_lossy(&outcome.stderr).into_owned();
    let mut exit_code = outcome.status.unwrap_or(0);
    if let Some(reason) = outcome.failure_reason("terminated by signal ") {
        if !stderr.is_empty() && !stderr.ends_with('\n') {
            stderr.push('\n');
        }
        stderr.push_str(&format!("[Hook] observe runner failed: {reason}\n"));
        exit_code = 0;
    }
    HookResult::Object {
        stdout: Some(stdout),
        stderr: Some(stderr).filter(|s| !s.is_empty()),
        exit_code: Some(exit_code),
        additional_context: None,
    }
}
