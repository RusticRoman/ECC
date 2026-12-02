mod support;

use std::process::Command;

use serde_json::{json, Value};
use support::{additional_context, run_hook, Run, TempDir};

use ecc_hook::hooks::pre_bash::{
    auto_tmux_dev, git_push_reminder, run_hooks, tmux_reminder, PreBashHook,
};
use ecc_hook::input::HookContext;
use ecc_hook::{Env, HookCtx, HookResult};

fn dispatch(input: &Value, extra: &[(&str, &str)]) -> Run {
    let dir = TempDir::new("pre-bash");
    run_hook(
        "pre:bash:dispatcher",
        input.to_string().as_bytes(),
        dir.path(),
        dir.path(),
        extra,
    )
}

fn only_bootstrap_notes(stderr: &str) -> bool {
    stderr
        .lines()
        .all(|line| line.starts_with("[Hook] bootstrap:"))
}

fn tmux_available() -> bool {
    Command::new("which")
        .arg("tmux")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn rewritten_command(input: &Value) -> String {
    let out: Value = serde_json::from_str(&auto_tmux_dev(&input.to_string())).unwrap();
    out["tool_input"]["command"].as_str().unwrap().to_string()
}

fn context_of(result: HookResult) -> Option<String> {
    match result {
        HookResult::Object {
            additional_context: Some(Value::Array(lines)),
            stderr: None,
            exit_code: Some(0),
            ..
        } => Some(
            lines
                .iter()
                .map(|l| l.as_str().unwrap())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        _ => None,
    }
}

fn bash(command: &str) -> String {
    json!({ "tool_input": { "command": command } }).to_string()
}

fn tmux_hint(command: &str, tmux: &str) -> bool {
    let env: Env = [("TMUX".to_string(), tmux.to_string())].into();
    context_of(tmux_reminder(&bash(command), &env))
        .is_some_and(|c| c.contains("Consider running in tmux"))
}

#[test]
fn blocks_no_verify_before_other_checks() {
    //! The dispatcher blocks git --no-verify with exit 2, the reason on stderr and no stdout.
    let run = dispatch(
        &json!({ "tool_input": { "command": "git commit --no-verify -m \"x\"" } }),
        &[("ECC_HOOK_PROFILE", "strict")],
    );
    assert_eq!(run.status, 2, "{}", run.stderr);
    assert!(run.stderr.contains("--no-verify"), "{}", run.stderr);
    assert_eq!(run.stdout, "");
}

#[test]
fn plain_command_emits_no_stdout() {
    //! A pass-through command never echoes the input event to stdout (issue #2239).
    let run = dispatch(&json!({ "tool_input": { "command": "ls -la" } }), &[]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "");
}

#[test]
fn truncated_input_fails_closed() {
    //! A byte cap that truncates the request blocks with exit 2 and no stdout, also at UTF-8 boundaries.
    let echo = json!({ "tool_name": "Bash", "tool_input": { "command": format!("echo {}", "x".repeat(256)) } });
    let run = dispatch(&echo, &[("ECC_HOOK_INPUT_MAX_BYTES", "64")]);
    assert_eq!(run.status, 2, "{}", run.stderr);
    assert_eq!(run.stdout, "");
    assert!(run.stderr.contains("complete request"), "{}", run.stderr);

    let accents = json!({ "tool_name": "Bash", "tool_input": { "command": "\u{e9}".repeat(64) } });
    let run = dispatch(&accents, &[("ECC_HOOK_INPUT_MAX_BYTES", "65")]);
    assert_eq!(run.status, 2, "{}", run.stderr);
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.contains("stdin exceeded 65 bytes"),
        "{}",
        run.stderr
    );
}

#[test]
fn disabled_dispatcher_does_not_block_truncated_input() {
    //! With the dispatcher disabled by id or globally, truncated input exits 0 with no stdout.
    let input = json!({ "tool_name": "Bash", "tool_input": { "command": format!("echo {}", "x".repeat(256)) } });
    for extra in [
        [
            ("ECC_HOOK_INPUT_MAX_BYTES", "64"),
            ("ECC_DISABLED_HOOKS", "pre:bash:dispatcher"),
        ],
        [
            ("ECC_HOOK_INPUT_MAX_BYTES", "64"),
            ("ECC_HOOKS_ENABLED", "false"),
        ],
    ] {
        let run = dispatch(&input, &extra);
        assert_eq!(run.status, 0, "{}", run.stderr);
        assert_eq!(run.stdout, "");
    }
}

#[test]
fn honors_per_hook_disable_flags() {
    //! The strict git push reminder shows as additionalContext unless its id is disabled.
    let input = json!({ "tool_input": { "command": "git push origin main" } });
    let enabled = dispatch(&input, &[("ECC_HOOK_PROFILE", "strict")]);
    assert_eq!(enabled.status, 0, "{}", enabled.stderr);
    assert_eq!(enabled.stderr, "");
    assert!(additional_context(&enabled.stdout).contains("Review changes before push"));

    let disabled = dispatch(
        &input,
        &[
            ("ECC_HOOK_PROFILE", "strict"),
            ("ECC_DISABLED_HOOKS", "pre:bash:git-push-reminder"),
        ],
    );
    assert_eq!(disabled.status, 0, "{}", disabled.stderr);
    assert_eq!(disabled.stdout, "");
    assert!(!disabled.stderr.contains("Review changes before push"));
}

#[test]
fn gateguard_deny_wins_over_advisory_context() {
    //! A GateGuard deny on a force push survives the strict git push reminder's additionalContext.
    let state = TempDir::new("pre-bash-gateguard");
    let run = dispatch(
        &json!({
            "tool_name": "Bash",
            "session_id": "dispatcher-deny-precedence",
            "tool_input": { "command": "git push --force origin main" },
        }),
        &[
            ("ECC_HOOK_PROFILE", "strict"),
            ("GATEGUARD_STATE_DIR", state.path().to_str().unwrap()),
        ],
    );
    assert_eq!(run.status, 0, "{}", run.stderr);
    let output: Value = serde_json::from_str(&run.stdout).unwrap();
    let specific = &output["hookSpecificOutput"];
    assert_eq!(specific["permissionDecision"], "deny", "{}", run.stdout);
    assert!(specific["permissionDecisionReason"]
        .as_str()
        .unwrap()
        .contains("Destructive command"));
}

#[test]
fn minimal_profile_skips_strict_reminders() {
    //! In the minimal profile strict-only reminders stay off and nothing is echoed to stdout.
    let run = dispatch(
        &json!({ "tool_input": { "command": "git push origin main" } }),
        &[("ECC_HOOK_PROFILE", "minimal")],
    );
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert!(only_bootstrap_notes(&run.stderr), "{}", run.stderr);
    assert_eq!(run.stdout, "");
}

#[test]
fn auto_tmux_dev_rewrites_dev_servers() {
    //! Dev server commands, including quoted and option-separated scripts, are wrapped in tmux.
    if cfg!(windows) || !tmux_available() {
        return;
    }
    for command in ["npm run dev", "pnpm dev", "yarn dev", "bun run dev"] {
        let out = rewritten_command(&json!({ "tool_input": { "command": command } }));
        assert!(out.contains("tmux"), "{command}: {out}");
    }
    assert!(
        rewritten_command(&json!({ "tool_input": { "command": "npm run dev" } }))
            .contains("npm run dev")
    );
    for command in [
        "npm run \"dev\"",
        "npm run 'dev'",
        "npm --silent run dev",
        "yarn --cwd app dev",
        "npm --userconfig /tmp/npmrc run dev",
        "npm -d run dev",
        "pnpm -w dev",
    ] {
        let out = rewritten_command(&json!({ "tool_input": { "command": command } }));
        assert_ne!(out, command, "{command} should be rewritten");
    }
}

#[test]
fn auto_tmux_dev_leaves_other_commands() {
    //! Non-dev commands keep their command and invalid or partial input passes through.
    for command in [
        "npm install",
        "npm test",
        "npm run build",
        "npm run develop",
        "npm run dev-build",
        "npm run dev-setup",
        "npm test -- --grep dev",
    ] {
        let out = rewritten_command(&json!({ "tool_input": { "command": command } }));
        assert_eq!(out, command);
    }
    assert_eq!(auto_tmux_dev("not json"), "not json");
    assert_eq!(auto_tmux_dev("{}"), "{}");
    assert_eq!(
        auto_tmux_dev(&json!({ "tool_input": {} }).to_string()),
        "{\"tool_input\":{}}"
    );
}

#[test]
fn git_push_reminder_adds_context_only_for_push() {
    //! git push yields a visible PreToolUse note and git status passes the input through.
    for command in ["git push origin main", "git push"] {
        let context = context_of(git_push_reminder(&bash(command))).unwrap();
        assert!(context.contains("[Hook]"));
        assert!(context.contains("Review changes before push"));
    }
    let raw = bash("git status");
    assert!(matches!(git_push_reminder(&raw), HookResult::Text(t) if t == raw));
}

#[test]
fn tmux_reminder_fires_for_long_running_tools_outside_tmux() {
    //! Install and test runs outside tmux get a tmux hint; ordinary commands and sessions inside tmux do not.
    if cfg!(windows) {
        return;
    }
    for command in [
        "npm install",
        "npm test",
        "yarn install",
        "yarn test",
        "pnpm test",
        "bun install",
    ] {
        assert!(tmux_hint(command, ""), "{command}");
    }
    for command in [
        "ls -la",
        "yarn add react",
        "yarn build",
        "yarn dev",
        "yarn --version",
        "yarn",
        "npm run dev",
    ] {
        assert!(!tmux_hint(command, ""), "{command}");
    }
    assert!(!tmux_hint("yarn install", "/tmp/tmux-1000/default,1,0"));
    let context = context_of(tmux_reminder(&bash("npm install"), &Env::new())).unwrap();
    assert!(context.contains("[Hook]") && context.contains("tmux"));
}

fn sub_hook(
    id: &'static str,
    fail_closed: bool,
    run: fn(&str, &HookCtx) -> HookResult,
) -> PreBashHook {
    PreBashHook {
        id,
        profiles: None,
        fail_closed,
        run,
    }
}

fn exit_after(hooks: &[PreBashHook]) -> (i32, String) {
    let env = Env::new();
    let context = HookContext::default();
    let raw = bash("ls");
    let ctx = HookCtx {
        hook_id: "pre:bash:dispatcher",
        raw: &raw,
        truncated: false,
        max_stdin: 1024,
        plugin_root: std::path::PathBuf::new(),
        env: &env,
        context: &context,
    };
    match run_hooks(&ctx, hooks) {
        HookResult::Object {
            exit_code, stderr, ..
        } => (exit_code.unwrap_or(0), stderr.unwrap_or_default()),
        other => panic!("expected an object result, got {other:?}"),
    }
}

#[test]
fn panicking_fail_closed_sub_hook_blocks() {
    //! A panic in a fail-closed sub-hook exits 2 and skips later hooks; a fail-open panic continues with exit 0.
    let broken: fn(&str, &HookCtx) -> HookResult = |_, _| panic!("boom");
    let deny: fn(&str, &HookCtx) -> HookResult = |_, _| HookResult::Object {
        stdout: None,
        stderr: Some("later".to_string()),
        exit_code: Some(3),
        additional_context: None,
    };
    let (code, stderr) = exit_after(&[
        sub_hook("pre:bash:test-closed", true, broken),
        sub_hook("pre:bash:test-later", false, deny),
    ]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("pre:bash:test-closed failed: boom"),
        "{stderr}"
    );
    assert!(!stderr.contains("later"), "{stderr}");
    let (code, stderr) = exit_after(&[sub_hook("pre:bash:test-open", false, broken)]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("pre:bash:test-open failed: boom"),
        "{stderr}"
    );
}
