mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde_json::{json, Value};
use support::{run_hook, Run, TempDir};

use ecc_hook::hooks::harness_ids::{dev_server_block, post_edit_format};
use ecc_hook::input::HookContext;
use ecc_hook::{Env, HookCtx, HookResult};

fn shim(dir: &Path, name: &str) {
    let path = dir.join("bin").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!("#!/bin/sh\nprintf '%s|{name} %s\\n' \"$(pwd -P)\" \"$*\" >> \"$CALL_LOG\"\n"),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn run(tmp: &TempDir, id: &str, input: &str, extra: &[(&str, &str)]) -> Run {
    let path = format!(
        "{}:{}",
        tmp.path().join("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let log = tmp.path().join("calls.log").display().to_string();
    let mut env: Vec<(&str, &str)> = vec![("PATH", &path), ("CALL_LOG", &log)];
    env.extend_from_slice(extra);
    run_hook(
        id,
        input.as_bytes(),
        tmp.path(),
        &tmp.path().join("home"),
        &env,
    )
}

fn calls(tmp: &TempDir) -> Vec<String> {
    fs::read_to_string(tmp.path().join("calls.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn direct(handler: fn(&HookCtx) -> HookResult, raw: &str) -> HookResult {
    let env = Env::new();
    let context = HookContext::default();
    handler(&HookCtx {
        hook_id: "test",
        raw,
        truncated: false,
        max_stdin: 1024 * 1024,
        plugin_root: support::repo_root(),
        env: &env,
        context: &context,
    })
}

fn file_input(path: &Path) -> String {
    json!({ "tool_input": { "file_path": path.display().to_string() } }).to_string()
}

#[test]
fn format_runs_prettier_from_config_root_for_nested_file() {
    //! post-edit-format: formatter config in a parent dir without package.json, run from that root
    let tmp = TempDir::new("harness-format-nested");
    let root = tmp.path().join("config-only-repo");
    let file = root.join("src/nested/component.ts");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(root.join(".prettierrc"), "{}").unwrap();
    fs::write(&file, "export const value = 1;\n").unwrap();
    shim(tmp.path(), "npx");
    let out = run(&tmp, "post:edit:format", &file_input(&file), &[]);
    assert_eq!(out.status, 0, "{}", out.stderr);
    let real_root = fs::canonicalize(&root).unwrap();
    assert_eq!(
        calls(&tmp),
        vec![format!(
            "{}|npx prettier --write {}",
            real_root.display(),
            file.display()
        )]
    );
}

#[test]
fn format_uses_configured_package_manager_runner() {
    //! post-edit-format: CLAUDE_PACKAGE_MANAGER=pnpm selects pnpm dlx for the fallback runner
    let tmp = TempDir::new("harness-format-pnpm");
    let root = tmp.path().join("pnpm-repo");
    let file = root.join("index.ts");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join(".prettierrc"), "{}").unwrap();
    fs::write(&file, "export const value = 1;\n").unwrap();
    shim(tmp.path(), "pnpm");
    let out = run(
        &tmp,
        "post:edit:format",
        &file_input(&file),
        &[("CLAUDE_PACKAGE_MANAGER", "pnpm")],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    let log = calls(&tmp);
    assert_eq!(log.len(), 1);
    assert!(log[0].ends_with(&format!("|pnpm dlx prettier --write {}", file.display())));
}

#[test]
fn format_uses_biome_check_write() {
    //! post-edit-format: a biome config runs `biome check --write <file>`, module extensions included
    let tmp = TempDir::new("harness-format-biome");
    let root = tmp.path().join("biome-repo");
    let file = root.join("index.mts");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("biome.json"), "{}").unwrap();
    fs::write(&file, "const a=1\n").unwrap();
    shim(tmp.path(), "npx");
    let out = run(&tmp, "post:edit:format", &file_input(&file), &[]);
    assert_eq!(out.status, 0, "{}", out.stderr);
    let log = calls(&tmp);
    assert_eq!(log.len(), 1);
    assert!(log[0].ends_with(&format!(
        "|npx @biomejs/biome check --write {}",
        file.display()
    )));
}

#[test]
fn format_skips_non_js_files_and_odd_input() {
    //! post-edit-format: only JS/TS paths are formatted, every input exits 0 with empty stdout
    let tmp = TempDir::new("harness-format-skip");
    fs::write(tmp.path().join(".prettierrc"), "{}").unwrap();
    shim(tmp.path(), "npx");
    let py = file_input(&tmp.path().join("test.py"));
    for input in [
        py.as_str(),
        "",
        "not json",
        r#"{"tool_input":null}"#,
        r#"{"tool_input":{}}"#,
    ] {
        let out = run(&tmp, "post:edit:format", input, &[]);
        assert_eq!(out.status, 0, "input {input:?}: {}", out.stderr);
        assert!(matches!(direct(post_edit_format, input), HookResult::Empty));
        assert!(!out.stderr.contains("raw input"), "{}", out.stderr);
    }
    assert!(calls(&tmp).is_empty());
}

#[test]
fn format_missing_file_exits_zero() {
    //! post-edit-format: a nonexistent path with no formatter config exits 0
    let tmp = TempDir::new("harness-format-missing");
    let out = run(
        &tmp,
        "post:edit:format",
        r#"{"tool_input":{"file_path":"/nonexistent/path/file.ts"}}"#,
        &[],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
}

#[test]
fn dev_server_block_blocks_bare_and_wrapped_dev_servers() {
    //! pre-bash-dev-server-block: dev servers outside tmux exit 2 with the tmux hint on stderr
    let tmp = TempDir::new("harness-dev-block");
    for command in [
        "npm run dev",
        "/usr/bin/env npm run dev",
        "nohup npm run dev >/tmp/dev.log 2>&1 &",
    ] {
        let input = json!({ "tool_input": { "command": command } }).to_string();
        let out = run(&tmp, "pre:bash:dev-server-block", &input, &[]);
        assert_eq!(out.status, 2, "{command}");
        assert_eq!(
            out.stderr,
            "[Hook] BLOCKED: Dev server must run in tmux for log access\n\
             [Hook] Use: tmux new-session -d -s dev \"npm run dev\"\n\
             [Hook] Then: tmux attach -t dev\n"
        );
    }
}

#[test]
fn dev_server_block_allows_heredoc_mentions() {
    //! pre-bash-dev-server-block: non-dev commands whose heredoc text mentions npm run dev pass silently
    let command = "gh pr create --title \"fix: docs\" --body \"$(cat <<'EOF'\n## Test plan\n- run npm run dev to verify the site starts\nEOF\n)\"";
    let input = json!({ "tool_input": { "command": command } }).to_string();
    let tmp = TempDir::new("harness-dev-allow");
    let out = run(&tmp, "pre:bash:dev-server-block", &input, &[]);
    assert_eq!(out.status, 0);
    assert!(!out.stderr.contains("BLOCKED"));
    assert!(!out.stderr.contains("raw input"), "{}", out.stderr);
    assert!(matches!(
        direct(dev_server_block, &input),
        HookResult::Empty
    ));
}

#[test]
fn block_no_verify_id_blocks_with_exit_two() {
    //! Cursor beforeShellExecution: pre:bash:block-no-verify blocks --no-verify with exit 2
    let tmp = TempDir::new("harness-no-verify");
    let blocked = run(
        &tmp,
        "pre:bash:block-no-verify",
        r#"{"tool_input":{"command":"git commit --no-verify -m x"}}"#,
        &[],
    );
    assert_eq!(blocked.status, 2);
    assert!(blocked.stderr.contains("--no-verify"), "{}", blocked.stderr);
    let allowed = run(
        &tmp,
        "pre:bash:block-no-verify",
        r#"{"tool_input":{"command":"git status"}}"#,
        &[],
    );
    assert_eq!(allowed.status, 0, "{}", allowed.stderr);
}

#[test]
fn console_warn_id_reports_console_log_on_stderr() {
    //! Cursor afterFileEdit: post:edit:console-warn warns about console.log on stderr
    let tmp = TempDir::new("harness-console-warn");
    let file = tmp.path().join("app.ts");
    fs::write(&file, "const a = 1;\nconsole.log(a);\n").unwrap();
    let out = run(&tmp, "post:edit:console-warn", &file_input(&file), &[]);
    assert_eq!(out.status, 0);
    assert!(out.stderr.contains(&format!(
        "[Hook] WARNING: console.log found in {}",
        file.display()
    )));
    assert!(out.stderr.contains("2: console.log(a);"));
}

#[test]
fn list_prints_registry_and_dispatcher_sub_hooks() {
    //! dashboard-web: `ecc-hook --list` prints JSON with registry hooks and PostToolUse sub-hooks
    let tmp = TempDir::new("harness-list");
    let out = run(&tmp, "--list", "", &[]);
    assert_eq!(out.status, 0, "{}", out.stderr);
    let value: Value = serde_json::from_str(out.stdout.trim()).unwrap();
    let ids = |key: &str| -> Vec<String> {
        value[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["id"].as_str().unwrap().to_string())
            .collect()
    };
    let hooks = ids("hooks");
    assert!(hooks.contains(&"pre:bash:dispatcher".to_string()));
    assert!(hooks.contains(&"post:edit:format".to_string()));
    assert!(!hooks.iter().any(|id| id.starts_with("--")));
    let dispatcher = &value["dispatcher"];
    let quality = dispatcher
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["id"] == "post:quality-gate")
        .unwrap();
    assert_eq!(quality["mode"], "async");
    let accumulator = dispatcher
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["id"] == "post:edit:accumulator")
        .unwrap();
    assert_eq!(accumulator["mode"], "sync");
    assert_eq!(accumulator["matcher"], "Edit|Write|MultiEdit");
    assert!(ids("dispatcher").contains(&"post:ecc-context-monitor".to_string()));
}
