mod support;

use std::path::PathBuf;

use serde_json::{json, Value};
use support::{run_hook, Run, TempDir};

use ecc_hook::hooks::posttooluse_dispatcher::{merge_hook_stdout, run_hooks, Runner, SubHook};
use ecc_hook::input::HookContext;
use ecc_hook::{Env, HookCtx, HookResult};

const SYNC: &str = "post:dispatcher:sync";
const ASYNC: &str = "post:dispatcher:async";

fn payload(tool: &str) -> String {
    let input = if ["Bash", "PowerShell"].contains(&tool) {
        json!({ "command": "true" })
    } else {
        json!({ "file_path": std::env::temp_dir().join("ecc-posttooluse-test.txt") })
    };
    json!({
        "hook_event_name": "PostToolUse",
        "tool_name": tool,
        "tool_input": input,
        "tool_response": {}
    })
    .to_string()
}

fn dispatch(id: &str, raw: &str, home: &TempDir, extra: &[(&str, &str)]) -> Run {
    run_hook(
        id,
        raw.as_bytes(),
        home.path(),
        &home.path().join("home"),
        extra,
    )
}

fn dry(id: &str, tool: &str, extra: &[(&str, &str)]) -> Run {
    let home = TempDir::new("post-dispatch");
    let mut env = vec![("ECC_DRY_RUN", "1")];
    env.extend_from_slice(extra);
    dispatch(id, &payload(tool), &home, &env)
}

fn previewed(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .filter_map(|line| line.split_once("Hook \""))
        .filter_map(|(_, rest)| rest.split_once('"'))
        .map(|(id, _)| id.to_string())
        .collect()
}

#[test]
fn dry_run_selects_original_ids_by_tool_and_phase() {
    //! Dry run previews the same child hook ids per tool and phase as the JS dispatcher.
    let cases: [(&str, &[&str], &[&str]); 6] = [
        (
            "Edit",
            &[
                "post:hookify-runtime",
                "post:edit:design-quality-check",
                "post:edit:accumulator",
                "post:edit:console-warn",
                "post:governance-capture",
                "post:session-activity-tracker",
                "post:ecc-metrics-bridge",
                "post:ecc-context-monitor",
            ],
            &["post:quality-gate", "post:observe:continuous-learning"],
        ),
        (
            "Write",
            &[
                "post:hookify-runtime",
                "post:edit:design-quality-check",
                "post:edit:accumulator",
                "post:governance-capture",
                "post:session-activity-tracker",
                "post:ecc-metrics-bridge",
                "post:ecc-context-monitor",
            ],
            &["post:quality-gate", "post:observe:continuous-learning"],
        ),
        (
            "Bash",
            &[
                "post:hookify-runtime",
                "post:governance-capture",
                "post:session-activity-tracker",
                "post:ecc-metrics-bridge",
                "post:ecc-context-monitor",
            ],
            &["post:bash:dispatcher", "post:observe:continuous-learning"],
        ),
        (
            "PowerShell",
            &[
                "post:hookify-runtime",
                "post:governance-capture",
                "post:session-activity-tracker",
                "post:ecc-metrics-bridge",
                "post:ecc-context-monitor",
            ],
            &["post:observe:continuous-learning"],
        ),
        (
            "powershell",
            &[
                "post:hookify-runtime",
                "post:governance-capture",
                "post:session-activity-tracker",
                "post:ecc-metrics-bridge",
                "post:ecc-context-monitor",
            ],
            &["post:observe:continuous-learning"],
        ),
        (
            "Read",
            &[
                "post:hookify-runtime",
                "post:session-activity-tracker",
                "post:ecc-metrics-bridge",
                "post:ecc-context-monitor",
            ],
            &["post:observe:continuous-learning"],
        ),
    ];
    for (tool, sync, asynchronous) in cases {
        for (id, expected) in [(SYNC, sync), (ASYNC, asynchronous)] {
            let run = dry(id, tool, &[]);
            assert_eq!(run.status, 0, "{}", run.stderr);
            assert_eq!(previewed(&run.stderr), expected, "{tool} {id}");
            assert_eq!(run.stdout, "");
        }
    }
}

#[test]
fn truncated_input_is_never_echoed() {
    //! Oversized stdin reports truncation and suppresses pass-through in both phases.
    let raw = json!({
        "hook_event_name": "PostToolUse",
        "tool_name": "Read",
        "tool_input": { "value": "x".repeat(1024 * 1024 + 1024) },
        "tool_response": {}
    })
    .to_string();
    for id in [SYNC, ASYNC] {
        let home = TempDir::new("post-dispatch");
        let run = dispatch(id, &raw, &home, &[("ECC_DRY_RUN", "1")]);
        assert_eq!(run.status, 0, "{}", run.stderr);
        assert_eq!(run.stdout, "");
        assert!(run.stderr.contains("stdin exceeded"), "{}", run.stderr);
    }
}

#[test]
fn legacy_passthrough_env_is_ignored() {
    //! ECC_POSTTOOLUSE_PASSTHROUGH cannot restore raw output.
    for id in [SYNC, ASYNC] {
        let run = dry(id, "Read", &[("ECC_POSTTOOLUSE_PASSTHROUGH", "1")]);
        assert_eq!(run.status, 0, "{}", run.stderr);
        assert_eq!(run.stdout, "");
    }
}

#[test]
fn profiles_and_disabled_ids_stay_scoped_to_each_hook() {
    //! Profiles and ECC_DISABLED_HOOKS gate individual child hooks.
    let minimal = dry(SYNC, "Edit", &[("ECC_HOOK_PROFILE", "minimal")]);
    assert_eq!(
        previewed(&minimal.stderr),
        ["post:hookify-runtime", "post:ecc-metrics-bridge"]
    );
    let minimal_async = dry(ASYNC, "Bash", &[("ECC_HOOK_PROFILE", "minimal")]);
    assert_eq!(previewed(&minimal_async.stderr), ["post:bash:dispatcher"]);
    let disabled = dry(
        SYNC,
        "Edit",
        &[("ECC_DISABLED_HOOKS", "post:edit:accumulator")],
    );
    let ids = previewed(&disabled.stderr);
    assert!(!ids.contains(&"post:edit:accumulator".to_string()));
    assert!(ids.contains(&"post:edit:design-quality-check".to_string()));
    assert!(ids.contains(&"post:ecc-context-monitor".to_string()));
}

#[test]
fn plugin_hooks_disabled_and_dispatcher_ids_suppress_phases() {
    //! hooks_enabled=false and a disabled dispatcher id select no child hooks.
    for id in [SYNC, ASYNC] {
        let off = dry(
            id,
            "Edit",
            &[("CLAUDE_PLUGIN_OPTION_HOOKS_ENABLED", "false")],
        );
        assert_eq!(off.status, 0, "{}", off.stderr);
        assert!(previewed(&off.stderr).is_empty(), "{}", off.stderr);
        let disabled = dry(id, "Edit", &[("ECC_DISABLED_HOOKS", id)]);
        assert_eq!(disabled.status, 0, "{}", disabled.stderr);
        assert!(
            previewed(&disabled.stderr).is_empty(),
            "{}",
            disabled.stderr
        );
        assert_eq!(disabled.stdout, "");
    }
}

#[test]
fn dry_run_has_no_side_effects() {
    //! Dry run writes nothing under HOME.
    let home = TempDir::new("post-dispatch");
    let home_dir = home.path().join("home");
    let run = dispatch(
        SYNC,
        &payload("Edit"),
        &home,
        &[
            ("ECC_DRY_RUN", "1"),
            ("CLAUDE_SESSION_ID", "dry-run-session"),
        ],
    );
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(std::fs::read_dir(home_dir).unwrap().count(), 0);
}

#[test]
fn empty_and_malformed_input_fail_open() {
    //! Empty and malformed stdin exit 0.
    for raw in ["", "{not-json"] {
        let home = TempDir::new("post-dispatch");
        let run = dispatch(SYNC, raw, &home, &[]);
        assert_eq!(run.status, 0, "{}", run.stderr);
    }
}

#[test]
fn async_bash_reports_created_pull_request() {
    //! gh pr create output with a PR URL logs the PR and a review command.
    let home = TempDir::new("post-dispatch");
    let raw = json!({
        "hook_event_name": "PostToolUse",
        "tool_name": "Bash",
        "tool_input": { "command": "gh pr create --title \"Test\"" },
        "tool_output": { "output": "Creating pull request...\nhttps://github.com/owner/repo/pull/123" }
    })
    .to_string();
    let run = dispatch(ASYNC, &raw, &home, &[]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert!(
        run.stderr
            .contains("[Hook] PR created: https://github.com/owner/repo/pull/123"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr
            .contains("[Hook] To review: gh pr review 123 --repo owner/repo"),
        "{}",
        run.stderr
    );
}

#[test]
fn edit_hooks_warn_about_design_and_console_log() {
    //! Frontend edits get a design check and console.log lines are listed.
    let home = TempDir::new("post-dispatch");
    let file = home.path().join("app.jsx");
    std::fs::write(&file, "const a = 1;\nconsole.log(a);\n").unwrap();
    let raw = json!({
        "hook_event_name": "PostToolUse",
        "tool_name": "Edit",
        "tool_input": { "file_path": file },
        "tool_response": {}
    })
    .to_string();
    let run = dispatch(SYNC, &raw, &home, &[]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert!(
        run.stderr
            .contains("[Hook] DESIGN CHECK: frontend file(s) modified:"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr.contains(&format!(
            "[Hook] WARNING: console.log found in {}",
            file.display()
        )),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("2: console.log(a);"), "{}", run.stderr);
    assert!(!run.stdout.contains("tool_input"), "{}", run.stdout);
}

fn envelope(context: &str) -> String {
    json!({ "hookSpecificOutput": { "hookEventName": "PostToolUse", "additionalContext": context } })
        .to_string()
}

fn echo(ctx: &HookCtx) -> HookResult {
    HookResult::Text(ctx.raw.to_string())
}

fn broken(_: &HookCtx) -> HookResult {
    panic!("boom")
}

fn nonzero(_: &HookCtx) -> HookResult {
    HookResult::Object {
        stdout: None,
        stderr: None,
        exit_code: Some(7),
        additional_context: None,
    }
}

fn last(_: &HookCtx) -> HookResult {
    HookResult::Object {
        stdout: Some(envelope("context warning")),
        stderr: Some("last warning".to_string()),
        exit_code: None,
        additional_context: None,
    }
}

fn block(_: &HookCtx) -> HookResult {
    HookResult::Object {
        stdout: Some(json!({ "decision": "block", "reason": "" }).to_string()),
        stderr: None,
        exit_code: None,
        additional_context: None,
    }
}

fn context_one(_: &HookCtx) -> HookResult {
    HookResult::Object {
        stdout: None,
        stderr: None,
        exit_code: None,
        additional_context: Some(json!("first warning")),
    }
}

fn context_two(_: &HookCtx) -> HookResult {
    HookResult::Object {
        stdout: None,
        stderr: None,
        exit_code: None,
        additional_context: Some(json!("second warning")),
    }
}

fn test_hook(id: &'static str, handler: fn(&HookCtx) -> HookResult) -> SubHook {
    SubHook {
        id,
        matcher: "*",
        profiles: "standard,strict",
        script: "scripts/hooks/test.js",
        runner: Runner::Native(handler),
    }
}

fn run_list(hooks: &[SubHook]) -> ecc_hook::hooks::posttooluse_dispatcher::Outcome {
    let env: Env = [("ECC_HOOK_PROFILE".to_string(), "standard".to_string())].into();
    let context = HookContext::default();
    let raw = json!({ "tool_name": "Read" }).to_string();
    let ctx = HookCtx {
        hook_id: SYNC,
        raw: &raw,
        truncated: false,
        max_stdin: 1024 * 1024,
        plugin_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        env: &env,
        context: &context,
    };
    run_hooks(&ctx, hooks, "Read")
}

#[test]
fn failures_are_isolated_and_explicit_output_and_exit_are_kept() {
    //! A panicking or nonzero hook does not stop later hooks; the first nonzero exit is kept.
    let result = run_list(&[
        test_hook("post:test:first", echo),
        test_hook("post:test:broken", broken),
        test_hook("post:test:nonzero", nonzero),
        test_hook("post:test:last", last),
    ]);
    assert_eq!(result.stdout, envelope("context warning"));
    assert!(result.stderr.contains("post:test:broken"));
    assert!(result.stderr.contains("boom"));
    assert!(result
        .stderr
        .contains("post:test:nonzero exited with code 7"));
    assert!(result.stderr.find("post:test:broken") < result.stderr.find("last warning"));
    assert_eq!(result.exit_code, 7);
}

#[test]
fn context_outputs_merge_and_raw_conflicts_warn() {
    //! Multiple additionalContext outputs merge; raw stdout conflicts keep the last and warn.
    let merged = run_list(&[
        test_hook("post:test:one", context_one),
        test_hook("post:test:two", context_two),
    ]);
    assert_eq!(merged.stdout, envelope("first warning\nsecond warning"));
    assert!(!merged.stderr.contains("dropped"), "{}", merged.stderr);
    let (stdout, warning) = merge_hook_stdout(&[
        ("post:test:raw", "plain output".to_string()),
        ("post:test:ctx", envelope("kept warning")),
    ]);
    assert_eq!(stdout, envelope("kept warning"));
    assert!(warning.contains("post:test:raw"));
    assert!(warning.contains("post:test:ctx"));
}

#[test]
fn empty_block_reason_stays_blocking() {
    //! A block decision with an empty reason wins, keeps sibling context and exits 0.
    let result = run_list(&[
        test_hook("post:test:block", block),
        test_hook("post:test:context", context_one),
        test_hook("post:test:failure", nonzero),
    ]);
    let output: Value = serde_json::from_str(&result.stdout).unwrap();
    assert_eq!(output["decision"], "block");
    assert_eq!(output["reason"], "");
    assert_eq!(
        output["hookSpecificOutput"]["additionalContext"],
        "first warning"
    );
    assert_eq!(result.exit_code, 0);
}
