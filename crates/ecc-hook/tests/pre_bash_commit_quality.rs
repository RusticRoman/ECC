mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use ecc_hook::hooks::pre_bash_commit_quality::{
    evaluate_in, get_linter_invocation, golint_succeeded, is_placeholder_secret, run_in,
    run_linter, validate_commit_message, CommandRun, Evaluation, MessageValidation,
};
use ecc_hook::{env_snapshot, Env, HookResult};
use support::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn repo() -> TempDir {
    let dir = TempDir::new("pre-bash-commit-quality");
    git(dir.path(), &["init"]);
    git(dir.path(), &["config", "user.name", "ECC Test"]);
    git(dir.path(), &["config", "user.email", "ecc@example.com"]);
    dir
}

fn write_and_stage(dir: &Path, relative: &str, content: &str) {
    let file = dir.join(relative);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, content).unwrap();
    git(dir, &["add", relative]);
}

fn write_fake_executable(file: &Path, output: &str, exit_code: i32) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        file,
        format!("#!/bin/sh\necho \"{output}\"\nexit {exit_code}\n"),
    )
    .unwrap();
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn input(command: &str) -> String {
    serde_json::json!({ "tool_input": { "command": command } }).to_string()
}

fn evaluate(dir: &Path, raw: &str) -> Evaluation {
    evaluate_in(raw, &env_snapshot(), dir)
}

fn validate(command: &str) -> MessageValidation {
    validate_commit_message(command).expect("expected a validation result")
}

fn kinds(res: &MessageValidation) -> Vec<&'static str> {
    res.issues.iter().map(|i| i.kind).collect()
}

fn message(command: &str) -> String {
    validate(command).message.unwrap()
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}

#[test]
fn blocks_commits_when_staged_snapshot_contains_debugger() {
    //! evaluate blocks commits when the staged snapshot contains debugger
    let dir = repo();
    write_and_stage(
        dir.path(),
        "index.js",
        "function main() {\n  debugger;\n}\n",
    );
    let raw = input("git commit -m \"fix: test debugger hook\"");
    let result = evaluate(dir.path(), &raw);
    assert_eq!(result.output, raw);
    assert_eq!(result.exit_code, 2);
}

#[test]
fn inspects_staged_snapshot_instead_of_working_tree() {
    //! evaluate inspects the staged snapshot instead of newer working tree content
    let dir = repo();
    write_and_stage(
        dir.path(),
        "index.js",
        "function main() {\n  return 1;\n}\n",
    );
    std::fs::write(
        dir.path().join("index.js"),
        "function main() {\n  debugger;\n  return 1;\n}\n",
    )
    .unwrap();
    let raw = input("git commit -m \"fix: staged snapshot only\"");
    let result = evaluate(dir.path(), &raw);
    assert_eq!(result.output, raw);
    assert_eq!(result.exit_code, 0);
}

#[test]
fn passes_through_non_commit_amend_malformed_and_run_paths() {
    //! non-commit, amend and malformed JSON inputs pass through with exit 0
    let dir = TempDir::new("pre-bash-commit-quality-plain");
    let read = input("git status --short");
    let result = evaluate(dir.path(), &read);
    assert_eq!(
        (result.output.as_str(), result.exit_code),
        (read.as_str(), 0)
    );

    let amend = input("git commit --amend -m \"fix: update\"");
    let result = evaluate(dir.path(), &amend);
    assert_eq!(
        (result.output.as_str(), result.exit_code),
        (amend.as_str(), 0)
    );

    let malformed = "not json {{{";
    match run_in(malformed, &env_snapshot(), dir.path()) {
        HookResult::Object {
            stdout,
            stderr,
            exit_code,
            additional_context,
        } => {
            assert_eq!(stdout.as_deref(), Some(malformed));
            assert_eq!(exit_code, Some(0));
            assert!(stderr.is_none() && additional_context.is_none());
        }
        other => panic!("expected an object result, got {other:?}"),
    }
    let logged = evaluate(dir.path(), malformed);
    assert!(logged.stderr.contains("[Hook] Error:"), "{}", logged.stderr);
}

#[test]
fn allows_commit_when_no_files_are_staged() {
    //! a commit with nothing staged is allowed with a warning
    let dir = repo();
    let raw = input("git commit -m \"fix: no staged files\"");
    let result = evaluate(dir.path(), &raw);
    assert_eq!(result.output, raw);
    assert_eq!(result.exit_code, 0);
    assert!(
        result.stderr.contains("No staged files found"),
        "{}",
        result.stderr
    );
}

#[test]
fn allows_warning_only_issues_while_reporting_them() {
    //! console, TODO and message warnings are reported without blocking
    let dir = repo();
    write_and_stage(
        dir.path(),
        "index.js",
        &[
            "console.log(\"debug only\");",
            "// TODO: clean this up",
            "// TODO: tracked in issue #123",
            "// console.log(\"commented out\");",
            "* console.log(\"doc comment\");",
            "const ok = true;",
            "",
        ]
        .join("\n"),
    );
    let raw = input("git commit -m \"fix: Uppercase subject.\"");
    let result = evaluate(dir.path(), &raw);
    let stderr = &result.stderr;
    assert_eq!(result.output, raw);
    assert_eq!(result.exit_code, 0);
    for needle in [
        "WARNING Line 1",
        "INFO Line 2",
        "Subject should start with lowercase",
        "should not end with a period",
        "Warnings found",
    ] {
        assert!(stderr.contains(needle), "expected {needle}, got: {stderr}");
    }
}

#[test]
fn reports_invalid_and_long_messages_without_blocking() {
    //! invalid and long commit messages warn but do not block clean files
    let dir = repo();
    write_and_stage(dir.path(), "index.js", "const clean = true;\n");
    let long = format!("Bad message {}", "x".repeat(80));
    let raw = input(&format!("git commit --message=\"{long}\""));
    let result = evaluate(dir.path(), &raw);
    assert_eq!(result.output, raw);
    assert_eq!(result.exit_code, 0);
    assert!(result
        .stderr
        .contains("does not follow conventional commit format"));
    assert!(result.stderr.contains("Commit message too long"));
}

#[test]
fn accepts_breaking_change_marker() {
    //! the ! breaking-change marker is conventional with and without a scope
    for subject in [
        "feat!: drop node 18 support",
        "feat(api)!: remove legacy endpoint",
    ] {
        let res = validate(&format!("git commit -m \"{subject}\""));
        assert!(res.issues.is_empty(), "{subject} should be conventional");
    }
}

#[test]
fn blocks_staged_secret_patterns() {
    //! staged secret patterns across checkable files block the commit
    let dir = repo();
    write_and_stage(
        dir.path(),
        "index.js",
        &[
            "const openai = 'sk-abcdefghijklmnopqrstuvwxyz';",
            "const anthropic = 'sk-ant-api03-AbCdEf-GhIjKlMnOpQrStUvWx_Yz012345';",
            "const token = 'ghp_abcdefghijklmnopqrstuvwxyzABCDEFGHIJ';",
            "",
        ]
        .join("\n"),
    );
    write_and_stage(
        dir.path(),
        "app.py",
        "aws = \"AKIAABCDEFGHIJKLMNOP\"\napi_key = \"secret-value\"\n",
    );
    let raw = input("git commit -m \"fix: block secrets\"");
    let result = evaluate(dir.path(), &raw);
    assert_eq!(result.output, raw);
    assert_eq!(result.exit_code, 2);
    for needle in [
        "Potential OpenAI API key",
        "Potential Anthropic API key",
        "Potential GitHub PAT",
        "Potential AWS Access Key",
        "Potential API key",
    ] {
        assert!(
            result.stderr.contains(needle),
            "expected {needle}, got: {}",
            result.stderr
        );
    }
}

#[test]
fn blocks_unquoted_api_key_assignment() {
    //! an unquoted API key assignment blocks the commit
    let dir = repo();
    write_and_stage(
        dir.path(),
        "config.py",
        "API_KEY=sk_live_1234567890abcdef\n",
    );
    let raw = input("git commit -m \"fix: unquoted key\"");
    let result = evaluate(dir.path(), &raw);
    assert_eq!(result.output, raw);
    assert_eq!(result.exit_code, 2);
    assert!(
        result.stderr.contains("Potential API key"),
        "{}",
        result.stderr
    );
}

#[test]
fn does_not_flag_ordinary_api_key_references() {
    //! ordinary unquoted apiKey code references are not secrets
    let dir = repo();
    write_and_stage(
        dir.path(),
        "index.js",
        "const apiKey = getApiKeyFromVault();\nthis.apiKey = options.apiKey;\nconst apiKey2 = process.env.API_KEY;\n",
    );
    let raw = input("git commit -m \"fix: no secret here\"");
    let result = evaluate(dir.path(), &raw);
    assert_eq!(result.output, raw);
    assert_eq!(result.exit_code, 0, "{}", result.stderr);
    assert!(
        !result.stderr.contains("Potential API key"),
        "{}",
        result.stderr
    );
}

#[test]
fn runs_windows_batch_linters_through_cmd() {
    //! Windows batch linters run through cmd with values carried only in the environment
    let env = env_snapshot();
    let command = "C:\\Users\\Jane %team%!\\project\\node_modules\\.bin\\eslint.cmd";
    let args = strings(&[
        "index.js",
        "100%.js",
        "!important!.js",
        "%PATH%.js",
        "!PATH!.js",
        "%1.js",
        "mixed %!^&() name.js",
    ]);
    let invocation = get_linter_invocation(command, &args, "win32", &env).unwrap();
    assert!(invocation.command.to_lowercase().ends_with("cmd.exe"));
    assert_eq!(
        invocation.args,
        strings(&[
            "/d",
            "/v:off",
            "/s",
            "/c",
            "\"\"%ECC_LINTER_TOKEN_0%\" \"%ECC_LINTER_TOKEN_1%\" \"%ECC_LINTER_TOKEN_2%\" \"%ECC_LINTER_TOKEN_3%\" \"%ECC_LINTER_TOKEN_4%\" \"%ECC_LINTER_TOKEN_5%\" \"%ECC_LINTER_TOKEN_6%\" \"%ECC_LINTER_TOKEN_7%\"\"",
        ])
    );
    let child_env = invocation.env.as_ref().unwrap();
    let tokens: Env = child_env
        .iter()
        .filter(|(k, _)| k.starts_with("ECC_LINTER_TOKEN_"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let expected: Env = std::iter::once(command.to_string())
        .chain(args.iter().cloned())
        .enumerate()
        .map(|(i, v)| (format!("ECC_LINTER_TOKEN_{i}"), v))
        .collect();
    assert_eq!(tokens, expected);
    assert!(!invocation.args[4].contains(command));
    assert!(!invocation.args[4].contains(&args[1]));
    assert!(!invocation.shell);
    assert!(invocation.windows_verbatim_arguments);

    let plain = get_linter_invocation("C:\\tools\\eslint.cmd", &[], "win32", &env).unwrap();
    assert!(plain.command.to_lowercase().ends_with("cmd.exe"));
    assert_eq!(
        plain.args,
        strings(&["/d", "/v:off", "/s", "/c", "\"\"%ECC_LINTER_TOKEN_0%\"\""])
    );
    assert!(!plain.shell);

    let batch = get_linter_invocation("C:\\tools\\lint.BAT", &[], "win32", &env).unwrap();
    assert!(batch.command.to_lowercase().ends_with("cmd.exe"));
    assert!(!batch.shell);

    let exe = get_linter_invocation("C:\\Program Files\\eslint.exe", &[], "win32", &env).unwrap();
    assert_eq!(exe.command, "C:\\Program Files\\eslint.exe");
    assert!(!exe.shell);

    let posix =
        get_linter_invocation("/tmp/project with spaces/eslint", &[], "darwin", &env).unwrap();
    assert_eq!(posix.command, "/tmp/project with spaces/eslint");
    assert!(!posix.shell);
}

#[test]
fn isolates_windows_cmd_token_variables() {
    //! cmd token variables are isolated without mutating the parent environment
    let mut env = env_snapshot();
    env.insert("ECC_LINTER_TOKEN_0".to_string(), "parent value".to_string());
    let invocation = get_linter_invocation(
        "C:\\tools\\eslint.cmd",
        &strings(&["100%.js"]),
        "win32",
        &env,
    )
    .unwrap();
    let child_env = invocation.env.unwrap();
    assert_eq!(child_env["ECC_LINTER_TOKEN_0"], "C:\\tools\\eslint.cmd");
    assert_eq!(child_env["ECC_LINTER_TOKEN_1"], "100%.js");
    assert_eq!(env["ECC_LINTER_TOKEN_0"], "parent value");
}

#[test]
fn rejects_characters_that_break_cmd_tokens() {
    //! quotes and line controls are rejected in Windows cmd tokens
    let env = env_snapshot();
    for arg in ["bad\"name.js", "bad\r\nname.js"] {
        let error = get_linter_invocation("C:\\tools\\eslint.cmd", &strings(&[arg]), "win32", &env)
            .unwrap_err();
        assert!(error.contains("Unsafe character"), "{error}");
    }
}

#[test]
fn treats_rejected_or_failed_golint_as_failures() {
    //! golint succeeds only with status 0, no error and empty output
    let run = |status: Option<i32>, stdout: &str, error: Option<&str>| CommandRun {
        status,
        stdout: stdout.to_string(),
        stderr: String::new(),
        error: error.map(str::to_string),
    };
    assert!(golint_succeeded(&run(Some(0), "", None)));
    assert!(!golint_succeeded(&run(
        Some(0),
        "issue.go:1: warning",
        None
    )));
    assert!(!golint_succeeded(&run(None, "", Some("unsafe argument"))));
}

#[test]
fn uses_eslint_without_the_removed_compact_formatter() {
    //! ESLint runs with its bundled formatter, not --format compact
    let dir = repo();
    let eslint = dir.path().join("node_modules/.bin/eslint");
    std::fs::create_dir_all(eslint.parent().unwrap()).unwrap();
    std::fs::write(
        &eslint,
        "#!/bin/sh\ncase \" $* \" in *\" --format compact \"*) exit 9 ;; esac\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&eslint, std::fs::Permissions::from_mode(0o755)).unwrap();
    let result = run_linter(&strings(&["index.js"]), dir.path(), &env_snapshot());
    let eslint = result.eslint.expect("expected ESLint to run");
    assert!(eslint.success, "{}", eslint.output);
}

#[test]
fn reports_eslint_pylint_and_golint_failures() {
    //! ESLint, Pylint and golint failures on staged files block the commit
    let dir = repo();
    write_and_stage(dir.path(), "index.js", "const lint = true;\n");
    write_and_stage(dir.path(), "app.py", "print(\"lint\")\n");
    write_and_stage(dir.path(), "main.go", "package main\n");
    write_fake_executable(
        &dir.path().join("node_modules/.bin/eslint"),
        "eslint failed",
        1,
    );
    let bin = dir.path().join("fake-bin");
    write_fake_executable(&bin.join("pylint"), "pylint failed", 1);
    write_fake_executable(&bin.join("golint"), "main.go:1: lint failed", 0);

    let mut env = env_snapshot();
    let path = env.get("PATH").cloned().unwrap_or_default();
    env.insert("PATH".to_string(), format!("{}:{path}", bin.display()));
    let raw = input("git commit -m \"fix: lint failures\"");
    let result = evaluate_in(&raw, &env, dir.path());
    assert_eq!(result.output, raw);
    assert_eq!(result.exit_code, 2);
    for needle in [
        "ESLint Issues",
        "eslint failed",
        "Pylint Issues",
        "pylint failed",
        "golint Issues",
        "main.go:1: lint failed",
    ] {
        assert!(
            result.stderr.contains(needle),
            "expected {needle}, got: {}",
            result.stderr
        );
    }
}

#[test]
fn truncated_input_passes_through_and_logs_error() {
    //! truncated oversized input passes through unchanged and logs the JSON error
    let dir = TempDir::new("pre-bash-commit-quality-trunc");
    let oversized = serde_json::json!({
        "tool_input": { "command": "git status", "filler": "x".repeat(1024 * 1024 + 1024) }
    })
    .to_string();
    let truncated = &oversized[..1024 * 1024];
    let result = evaluate(dir.path(), truncated);
    assert_eq!(result.exit_code, 0);
    assert!(!result.output.is_empty());
    assert!(result.output.len() <= 1024 * 1024);
    assert_eq!(result.output, oversized[..result.output.len()]);
    assert!(result.stderr.contains("[Hook] Error:"), "{}", result.stderr);
}

#[test]
fn placeholder_secrets_are_suppressed() {
    //! obvious non-secret placeholders are suppressed
    for v in [
        "process.env.API_KEY",
        "${API_KEY}",
        "<YOUR_KEY>",
        "REPLACE_ME",
        "CHANGEME",
        "YOUR_API_KEY",
        "",
    ] {
        assert!(
            is_placeholder_secret(v),
            "should suppress placeholder: {v:?}"
        );
    }
}

#[test]
fn real_secrets_are_not_suppressed() {
    //! real high-entropy secrets are never treated as placeholders
    for v in [
        "sk-live-abcdef0123456789ABCDEF",
        "9F8A7B6C5D4E3F2A1B0C9D8E7F6A5B4C",
        "JBSWY3DPEHPK3PXP",
        "1234567890123456",
        "PROD_7F3A9C2E_LIVE_8821",
        "AbCd1234EfGh5678",
    ] {
        assert!(
            !is_placeholder_secret(v),
            "must NOT suppress real secret: {v}"
        );
    }
}

#[test]
fn quote_aware_message_extraction() {
    //! quoted -m messages are captured in full past inner quotes and apostrophes
    assert_eq!(
        message("git commit -m \"fix: don't crash on empty input\""),
        "fix: don't crash on empty input"
    );
    assert_eq!(
        message("git commit -m 'fix: handle the \"edge\" case'"),
        "fix: handle the \"edge\" case"
    );
    assert_eq!(
        message("git commit -m \"fix: say \\\"hello\\\" to the user\""),
        "fix: say \"hello\" to the user"
    );
    let subject =
        "fix: it's a deliberately long commit subject that comfortably exceeds seventy-two chars";
    let res = validate(&format!("git commit -m \"{subject}\""));
    assert_eq!(res.message.as_deref(), Some(subject));
    assert!(res.issues.iter().any(|i| i.kind == "length"));
}

#[test]
fn checks_only_the_subject_line() {
    //! only the subject line of a multi-line message is checked
    let res = validate(
        "git commit -m \"fix: handle empty input\n\nThe parser crashed on an empty string. It now returns an empty list.\"",
    );
    assert!(res.issues.is_empty());
}

#[test]
fn reads_claude_code_heredoc_message() {
    //! the here-document message Claude Code writes is read as the message
    let body =
        "feat(hooks): add a check\n\nA body line that says why, and quotes \"the case\" it covers.";
    let res = validate(&format!("git commit -m \"$(cat <<'EOF'\n{body}\nEOF\n)\""));
    assert_eq!(res.message.as_deref(), Some(body));
    assert!(res.issues.is_empty());
}

#[test]
fn reports_bad_subject_inside_heredoc() {
    //! a bad subject inside a here-document is still reported
    let res = validate("git commit -m \"$(cat <<EOF\nUpdate stuff.\n\nbody\nEOF\n)\"");
    assert_eq!(kinds(&res), ["format", "punctuation"]);
}

#[test]
fn warns_on_expanding_unquoted_heredoc() {
    //! an unquoted here-document that can expand is unverifiable
    let res = validate("git commit -m \"$(cat <<EOF\nfix: ${EMPTY}\nEOF\n)\"");
    assert_eq!(res.message, None);
    assert_eq!(kinds(&res), ["unverifiable"]);
    assert!(
        validate("git commit -m \"$(cat <<'EOF'\nfix: ${EMPTY}\nEOF\n)\"")
            .issues
            .is_empty()
    );
    assert!(
        validate("git commit -m \"$(cat <<EOF\nfix: \\${EMPTY}\nEOF\n)\"")
            .issues
            .is_empty()
    );
}

#[test]
fn single_quoted_backslash_is_literal() {
    //! a backslash inside a single-quoted message is literal
    let res = validate(r"git commit -m 'Update path\'");
    assert_eq!(res.message.as_deref(), Some("Update path\\"));
    assert!(res.issues.iter().any(|i| i.kind == "format"));
}

#[test]
fn joins_continued_lines_of_unquoted_heredoc() {
    //! an unquoted here-document joins backslash-continued lines as Bash does
    let res = validate("git commit -m \"$(cat <<EOF\nfix: \\\nUpdate input.\nEOF\n)\"");
    assert_eq!(res.message.as_deref(), Some("fix: Update input."));
    assert_eq!(kinds(&res), ["capitalization", "punctuation"]);
    assert_eq!(
        message("git commit -m \"$(cat <<EOF\nfix: a \\\nEOF\nb\nEOF\n)\""),
        "fix: a EOF\nb"
    );
    assert_eq!(
        message("git commit -m \"$(cat <<EOF\nfix: a \\\\\nb \\` c\nEOF\n)\""),
        "fix: a \\\nb ` c"
    );
}

#[test]
fn quoted_heredoc_stays_literal_with_bash32_note() {
    //! a quoted here-document stays literal and notes that Bash 3.2 joins it
    let res = validate("git commit -m \"$(cat <<'EOF'\nfix: \\\nUpdate input.\nEOF\n)\"");
    assert_eq!(res.message.as_deref(), Some("fix: \\\nUpdate input."));
    assert_eq!(kinds(&res), ["shell-dependent"]);
    assert!(validate(
        "git commit -m \"$(cat <<'EOF'\nfix: add a check\n\nA body line \\\nEOF\n)\""
    )
    .issues
    .is_empty());
}

#[test]
fn reads_text_after_the_substitution() {
    //! text after the substitution is part of the message
    let res = validate("git commit -m \"$(cat <<'EOF'\nfix: update input\nEOF\n).\"");
    assert_eq!(res.message.as_deref(), Some("fix: update input."));
    assert_eq!(kinds(&res), ["punctuation"]);
    assert_eq!(
        message("git commit -m \"$(cat <<'EOF'\nfix: a\nEOF\n)\\$HOME\""),
        "fix: a$HOME"
    );
    assert_eq!(
        kinds(&validate(
            "git commit -m \"$(cat <<'EOF'\nfix: a\nEOF\n)$HOME\""
        )),
        ["unverifiable"]
    );
    assert_eq!(
        kinds(&validate(
            "git commit -m \"$(cat <<'EOF'\nfix: a\nEOF\n)$\\\nHOME\""
        )),
        ["unverifiable"]
    );
    assert_eq!(
        message("git commit -m \"$(cat <<'EOF'\nfix: a\nEOF\n)\\$\\\nHOME\""),
        "fix: a$HOME"
    );
}

#[test]
fn matches_message_bash_and_git_record() {
    //! the message read from a here-document matches what Bash and Git record
    let major = Command::new("/bin/bash")
        .args(["-c", "echo \"${BASH_VERSINFO[0]}\""])
        .output()
        .unwrap();
    let bash_major: u32 = String::from_utf8_lossy(&major.stdout)
        .trim()
        .parse()
        .unwrap();
    let forms: [(&str, &str, &str); 10] = [
        ("EOF", "fix: \\\nUpdate input.", ""),
        ("EOF", "fix: a \\\nEOF\nb", ""),
        ("EOF", "fix: a \\\\\nb \\` c", ""),
        ("-EOF", "\tfix: \\\n\tUpdate input.", ""),
        ("-EOF", "\tfix: a\n\t\\\n\tb", ""),
        ("'EOF'", "fix: \\\nUpdate input.", ""),
        ("\"EOF\"", "fix: keep \\\\ and \\$HOME", ""),
        ("'EOF'", "fix: update input", "."),
        ("'EOF'", "fix: update input\n\nbody line", " and more"),
        ("'EOF'", "fix: a", "\\$\\\nHOME"),
    ];
    let dir = repo();
    for (delimiter, body, suffix) in forms {
        let command = format!(
            "git commit -q --allow-empty -m \"$(cat <<{delimiter}\n{body}\nEOF\n){suffix}\""
        );
        let run = Command::new("/bin/bash")
            .args(["-c", &command])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let log = git(dir.path(), &["log", "-1", "--format=%B"]);
        let recorded = log.trim_end();
        let res = validate(&command);
        if bash_major < 4 && res.issues.iter().any(|i| i.kind == "shell-dependent") {
            assert_ne!(
                Some(recorded),
                res.message.as_deref(),
                "Bash 3.2 joins {command:?}"
            );
        } else {
            assert_eq!(
                res.message.as_deref(),
                Some(recorded),
                "message of {command:?}"
            );
        }
    }
}

#[test]
fn drops_line_continuation_from_double_quoted_message() {
    //! a double-quoted message loses line continuations and escape backslashes as in Bash
    let res = validate("git commit -m \"\\\nfix: handle empty input\"");
    assert_eq!(res.message.as_deref(), Some("fix: handle empty input"));
    assert!(res.issues.is_empty());
    assert_eq!(
        message("git commit -m \"fix: path C:\\\\\nbody\""),
        "fix: path C:\\\nbody"
    );
    let cr = validate("git commit -m \"fix: keep path\\\r\nbody.\"");
    assert_eq!(cr.message.as_deref(), Some("fix: keep path\\\r\nbody."));
    assert!(cr.issues.is_empty());
    assert_eq!(
        message("git commit -m \"fix: cost \\$5 in \\d+ steps\""),
        "fix: cost $5 in \\d+ steps"
    );
}

#[test]
fn reads_heredoc_body_with_trailing_backslash() {
    //! a here-document body line ending in a backslash is read
    let res = validate("git commit -m \"$(cat <<'EOF'\nUpdate stuff.\n\nC:\\build\\\nEOF\n)\"");
    assert_eq!(res.message.as_deref(), Some("Update stuff.\n\nC:\\build\\"));
    assert_eq!(kinds(&res), ["format", "punctuation"]);
}

#[test]
fn heredoc_ends_only_at_exact_delimiter_line() {
    //! a here-document ends only at a line holding just the delimiter
    assert_eq!(
        message(
            "git commit -m \"$(cat <<'EOF'\nfix: keep reading\n\n  EOF\nEOF \nmore body\nEOF\n)\""
        ),
        "fix: keep reading\n\n  EOF\nEOF \nmore body"
    );
}

#[test]
fn reads_tab_stripped_heredoc() {
    //! a <<- here-document is read without its leading tabs
    let res = validate("git commit -m \"$(cat <<-\"END\"\n\tfix: tabbed subject\n\tEND\n)\"");
    assert_eq!(res.message.as_deref(), Some("fix: tabbed subject"));
    assert!(res.issues.is_empty());
}

#[test]
fn needs_description_on_subject_line() {
    //! a subject with nothing after the colon is not conventional
    let res = validate("git commit -m \"feat:\nadd a check\"");
    assert!(res.issues.iter().any(|i| i.kind == "format"));
}

#[test]
fn passes_valid_heredoc_message_end_to_end() {
    //! a valid here-document commit message passes end to end
    let dir = repo();
    write_and_stage(dir.path(), "index.js", "const clean = true;\n");
    let raw = input("git commit -m \"$(cat <<'EOF'\nfix(hooks): read the message body\n\nA longer explanation that runs well past seventy-two characters in total.\nEOF\n)\"");
    let result = evaluate(dir.path(), &raw);
    assert_eq!(result.exit_code, 0);
    assert!(
        !result.stderr.contains("Commit Message Issues"),
        "{}",
        result.stderr
    );
    assert!(
        result.stderr.contains("All checks passed"),
        "{}",
        result.stderr
    );
}

#[test]
fn handles_hash_comments_and_string_false_positives() {
    //! hash comments are skipped and a TODO inside a string is still reported
    let dir = repo();
    write_and_stage(
        dir.path(),
        "script.py",
        &[
            "# console.log(\"commented out\");",
            "# debugger",
            "# TODO: python unreferenced",
            "# TODO: python issue #456",
            "const str = \"# TODO: string false positive\";",
            "",
        ]
        .join("\n"),
    );
    let raw = input("git commit -m \"fix(hooks): python hash comments\"");
    let result = evaluate(dir.path(), &raw);
    let stderr = &result.stderr;
    assert_eq!(result.exit_code, 0);
    assert!(stderr.contains("INFO Line 3:"), "{stderr}");
    assert!(!stderr.contains("INFO Line 4"), "{stderr}");
    assert!(!stderr.contains("ERROR Line 2"), "{stderr}");
    assert!(stderr.contains("INFO Line 5:"), "{stderr}");
}
