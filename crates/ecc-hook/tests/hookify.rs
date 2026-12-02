mod support;

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use ecc_hook::hooks::hookify::{
    evaluate, load_rules, parse_rule_frontmatter, FmValue, Mapping, Options, Outcome,
    MAX_EVALUATION_MS, MAX_MESSAGE_CHARS, MAX_RULES, MAX_RULE_BYTES, MAX_RULE_EVALUATIONS,
};
use ecc_hook::Env;
use serde_json::{json, Value};
use support::{run_hook, Run, TempDir};

const REGISTERED_MAX_STDIN: usize = 1024 * 1024;

fn project() -> TempDir {
    let dir = TempDir::new("hookify");
    fs::create_dir_all(dir.path().join(".claude")).unwrap();
    dir
}

fn write_rule(root: &Path, slug: &str, frontmatter: &str, message: &str) {
    fs::write(
        root.join(".claude")
            .join(format!("hookify.{slug}.local.md")),
        format!("---\n{}\n---\n{message}\n", frontmatter.trim()),
    )
    .unwrap();
}

fn env_for(root: &Path, extra: &[(&str, &str)]) -> Env {
    let mut env = Env::new();
    env.insert("PATH".into(), std::env::var("PATH").unwrap_or_default());
    env.insert("CLAUDE_PROJECT_DIR".into(), root.display().to_string());
    for (key, value) in extra {
        env.insert((*key).into(), (*value).into());
    }
    env
}

fn options<'a>(env: &'a Env, root: &Path) -> Options<'a> {
    Options {
        env,
        cwd: root.to_path_buf(),
        truncated: false,
        max_stdin: REGISTERED_MAX_STDIN,
        hook_id: "",
        hook_event_name: "",
        tool_name: "",
        stop_hook_active: false,
        now: None,
    }
}

fn eval_env(root: &Path, input: &Value, extra: &[(&str, &str)]) -> (String, Outcome) {
    let raw = input.to_string();
    let env = env_for(root, extra);
    let outcome = evaluate(&raw, &options(&env, root));
    (raw, outcome)
}

fn eval(root: &Path, input: &Value) -> (String, Outcome) {
    eval_env(root, input, &[])
}

fn parsed(outcome: &Outcome) -> Value {
    serde_json::from_str(&outcome.stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {}", outcome.stdout))
}

fn assert_passthrough(root: &Path, input: &Value) -> Outcome {
    let (raw, outcome) = eval(root, input);
    assert_eq!(outcome.stdout, raw);
    outcome
}

fn bash(command: &str) -> Value {
    json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": command}})
}

fn str_of<'a>(mapping: &'a Mapping, key: &str) -> &'a str {
    match mapping.iter().find(|(k, _)| k == key).map(|(_, v)| v) {
        Some(FmValue::Str(value)) => value,
        other => panic!("{key} is not a string: {other:?}"),
    }
}

fn git(root: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

fn hook(id: &str, root: &Path, input: &[u8], extra: &[(&str, &str)]) -> Run {
    let dir = root.display().to_string();
    let mut env = vec![("CLAUDE_PROJECT_DIR", dir.as_str())];
    env.extend_from_slice(extra);
    run_hook(id, input, root, &root.join("home"), &env)
}

fn stdout_json(run: &Run) -> Value {
    assert_eq!(run.status, 0, "{}", run.stderr);
    serde_json::from_str(&run.stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {}", run.stdout))
}

#[test]
fn frontmatter_rejects_more_than_sixteen_entries() {
    //! Frontmatter rejects more than 16 keys, conditions or condition properties.
    let keys: Vec<String> = (0..17).map(|i| format!("key{i}: value")).collect();
    assert!(parse_rule_frontmatter(&keys.join("\n"))
        .unwrap_err()
        .contains("at most 16 entries"));
    let conditions = format!("conditions:\n{}", vec!["  - field: command"; 17].join("\n"));
    assert!(parse_rule_frontmatter(&conditions)
        .unwrap_err()
        .contains("at most 16 entries"));
    let properties: Vec<String> = (0..16).map(|i| format!("    key{i}: value")).collect();
    let source = format!("conditions:\n  - field: command\n{}", properties.join("\n"));
    assert!(parse_rule_frontmatter(&source)
        .unwrap_err()
        .contains("at most 16 entries"));
}

#[test]
fn frontmatter_quoted_scalars_and_unsupported_shapes() {
    //! Quoted scalars parse like the JS runtime and flow, unterminated and nested shapes fail.
    let mapping = parse_rule_frontmatter(
        "name: \"quoted-rule\"\nevent: 'bash'\nenabled: TRUE\npattern: \"npm\\\\s+test\"",
    )
    .unwrap();
    assert_eq!(
        mapping,
        vec![
            ("name".to_string(), FmValue::Str("quoted-rule".into())),
            ("event".to_string(), FmValue::Str("bash".into())),
            ("enabled".to_string(), FmValue::Bool(true)),
            ("pattern".to_string(), FmValue::Str("npm\\s+test".into())),
        ]
    );
    assert!(parse_rule_frontmatter("name: [one, two]")
        .unwrap_err()
        .contains("flow collections"));
    assert!(parse_rule_frontmatter("name: \"unterminated")
        .unwrap_err()
        .contains("unterminated quoted scalar"));
    assert!(parse_rule_frontmatter("name: rule\n  nested: value")
        .unwrap_err()
        .contains("nested values"));
}

#[test]
fn frontmatter_comments_and_block_scalars() {
    //! Inline comments are stripped and literal and folded block scalars match the JS parser.
    let inline =
        parse_rule_frontmatter("name: inline # rule name\nevent: bash\npattern: npm # comment")
            .unwrap();
    assert_eq!(str_of(&inline, "name"), "inline");
    assert_eq!(str_of(&inline, "pattern"), "npm");
    let block = parse_rule_frontmatter(
        "name: block-scalar\nevent: bash\npattern: |-\n  npm\\s+\n  publish",
    )
    .unwrap();
    assert_eq!(str_of(&block, "pattern"), "npm\\s+\npublish");
    let folded = parse_rule_frontmatter("pattern: >-\n  foo  bar\n\n  baz").unwrap();
    assert_eq!(str_of(&folded, "pattern"), "foo  bar\nbaz");
    let conditions = parse_rule_frontmatter(
        "conditions: # all entries must match\n  - pattern: |-\n      npm\\s+\n      publish\n    field: command",
    )
    .unwrap();
    let Some((_, FmValue::List(items))) = conditions.iter().find(|(k, _)| k == "conditions") else {
        panic!("conditions missing");
    };
    assert_eq!(str_of(&items[0], "pattern"), "npm\\s+\npublish");
}

#[test]
fn loads_enabled_rules_and_ignores_disabled() {
    //! Enabled project-local rules load and disabled rules are skipped without diagnostics.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "enabled",
        "name: enabled-rule\nenabled: true\nevent: bash\npattern: npm\\s+publish",
        "m",
    );
    write_rule(
        root,
        "disabled",
        "name: disabled-rule\nenabled: false\nevent: bash\npattern: npm\\s+publish",
        "m",
    );
    let loaded = load_rules(root, &HashSet::new());
    let names: Vec<&str> = loaded.rules.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["enabled-rule"]);
    assert!(loaded.diagnostics.is_empty());
}

#[test]
fn blocks_matching_bash_and_warns_with_context() {
    //! Block rules deny PreToolUse Bash and warn rules emit additionalContext only.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "publish",
        "name: block-publish\nenabled: true\nevent: bash\naction: block\npattern: npm\\s+publish",
        "Publishing requires an explicit release approval.",
    );
    write_rule(root, "warn-force", "name: warn-force\nenabled: true\nevent: bash\naction: warn\npattern: git\\s+push\\s+--force", "Prefer --force-with-lease.");
    let mut input = bash("npm publish --access public");
    input["cwd"] = json!(root.display().to_string());
    let output = parsed(&eval(root, &input).1);
    let specific = &output["hookSpecificOutput"];
    assert_eq!(specific["hookEventName"], "PreToolUse");
    assert_eq!(specific["permissionDecision"], "deny");
    let reason = specific["permissionDecisionReason"].as_str().unwrap();
    assert!(reason.contains("block-publish") && reason.contains("release approval"));

    let output = parsed(&eval(root, &bash("git push --force origin topic")).1);
    let specific = &output["hookSpecificOutput"];
    assert_eq!(specific["hookEventName"], "PreToolUse");
    let context = specific["additionalContext"].as_str().unwrap();
    assert!(context.contains("warn-force") && context.contains("force-with-lease"));
    assert!(specific.get("permissionDecision").is_none());
}

#[test]
fn file_rules_match_paths_and_added_content_only() {
    //! Simple file rules match file paths and new content but not text an Edit removes.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "env-file",
        "name: warn-env-file\nevent: file\npattern: \\.env$",
        "Do not edit secrets directly.",
    );
    write_rule(
        root,
        "debugger",
        "name: warn-debugger\nevent: file\npattern: debugger",
        "Remove debugger statements.",
    );
    let path_input = json!({"hook_event_name": "PreToolUse", "tool_name": "Write", "tool_input": {"file_path": root.join(".env").display().to_string(), "content": "SAFE=value"}});
    let output = parsed(&eval(root, &path_input).1);
    assert!(output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .contains("warn-env-file"));
    let added = json!({"hook_event_name": "PreToolUse", "tool_name": "Edit", "tool_input": {"file_path": "src/app.js", "old_string": "run();", "new_string": "debugger; run();"}});
    let output = parsed(&eval(root, &added).1);
    assert!(output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .contains("warn-debugger"));
    let removed = json!({"hook_event_name": "PreToolUse", "tool_name": "Edit", "tool_input": {"file_path": "src/app.js", "old_string": "debugger; run();", "new_string": "run();"}});
    assert_passthrough(root, &removed);
}

#[test]
fn advanced_conditions_require_every_condition() {
    //! All conditions must match; Pre denies, Post blocks and a near miss passes through.
    let dir = project();
    let root = dir.path();
    write_rule(root, "api-key", "name: block-api-key\nevent: file\naction: block\nconditions:\n  - field: file_path\n    operator: ends_with\n    pattern: .env\n  - field: content\n    operator: contains\n    pattern: API_KEY=", "Keep credentials out of tracked files.");
    let pre = json!({"hook_event_name": "PreToolUse", "tool_name": "Write", "tool_input": {"file_path": "config/.env", "content": "API_KEY=secret"}});
    assert_eq!(
        parsed(&eval(root, &pre).1)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
    let post = json!({"hook_event_name": "PostToolUse", "tool_name": "Write", "tool_input": {"file_path": "config/.env", "content": "API_KEY=secret"}, "tool_response": {}});
    assert_eq!(parsed(&eval(root, &post).1)["decision"], "block");
    let example = json!({"hook_event_name": "PreToolUse", "tool_name": "Write", "tool_input": {"file_path": "config/.env.example", "content": "API_KEY=placeholder"}});
    assert_passthrough(root, &example);
}

#[test]
fn rejects_pattern_with_conditions_and_absent_negative_fields() {
    //! A rule with pattern and conditions is rejected and not_contains on an absent field never matches.
    let dir = project();
    let root = dir.path();
    write_rule(root, "ambiguous", "name: ambiguous\nevent: bash\npattern: npm\nconditions:\n  - field: command\n    operator: contains\n    pattern: publish", "Ambiguous rule.");
    write_rule(root, "missing-field", "name: missing-field\nevent: bash\nconditions:\n  - field: file_path\n    operator: not_contains\n    pattern: vendor", "A missing file path must not match.");
    let outcome = assert_passthrough(root, &bash("npm test"));
    assert!(outcome.stderr.contains("ambiguous"));
    assert!(outcome.stderr.contains("either pattern or conditions"));
    assert_passthrough(root, &bash("pwd"));
}

#[test]
fn multiedit_conditions_correlate_per_edit() {
    //! MultiEdit conditions must all match the same edit item.
    let dir = project();
    let root = dir.path();
    write_rule(root, "correlated-edits", "name: correlated-edits\nevent: file\naction: block\nconditions:\n  - field: file_path\n    operator: ends_with\n    pattern: .env\n  - field: content\n    operator: contains\n    pattern: API_KEY=", "A single edit must satisfy both conditions.");
    let split = json!({"hook_event_name": "PreToolUse", "tool_name": "MultiEdit", "tool_input": {"edits": [
        {"file_path": "config/.env", "new_string": "SAFE=value"},
        {"file_path": "src/constants.js", "new_string": "API_KEY=placeholder"}]}});
    assert_passthrough(root, &split);
    let together = json!({"hook_event_name": "PreToolUse", "tool_name": "MultiEdit", "tool_input": {"edits": [
        {"file_path": "config/.env", "new_string": "API_KEY=secret"},
        {"file_path": "src/constants.js", "new_string": "SAFE=value"}]}});
    assert_eq!(
        parsed(&eval(root, &together).1)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
}

#[test]
fn powershell_and_multiedit_use_cross_platform_aliases() {
    //! PowerShell maps to the bash alias and MultiEdit to the file alias.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "remove-item",
        "name: warn-remove-item\nevent: bash\npattern: Remove-Item",
        "Review recursive deletion.",
    );
    write_rule(
        root,
        "multi-edit",
        "name: warn-eval\nevent: file\npattern: eval\\(",
        "Avoid dynamic evaluation.",
    );
    let shell = json!({"hook_event_name": "PreToolUse", "tool_name": "PowerShell", "tool_input": {"command": "Remove-Item -Recurse build"}});
    assert!(
        parsed(&eval(root, &shell).1)["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("warn-remove-item")
    );
    let edit = json!({"hook_event_name": "PreToolUse", "tool_name": "MultiEdit", "tool_input": {"edits": [{"file_path": "a.js", "new_string": "eval(source)"}]}});
    assert!(
        parsed(&eval(root, &edit).1)["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("warn-eval")
    );
}

#[test]
fn large_multiedit_match_stays_bounded() {
    //! A simple rule over 100 MultiEdit entries matches the last edit within one second.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "large-multi",
        "name: large-multi\nevent: file\npattern: sentinel$",
        "Match the final edit.",
    );
    let edits: Vec<Value> = (0..100)
        .map(|i| json!({"file_path": format!("src/file-{i}.js"), "new_string": if i == 99 { "sentinel" } else { "ordinary content" }}))
        .collect();
    let started = Instant::now();
    let (_, outcome) = eval(
        root,
        &json!({"hook_event_name": "PreToolUse", "tool_name": "MultiEdit", "tool_input": {"edits": edits}}),
    );
    assert!(started.elapsed().as_millis() < 1000);
    assert!(parsed(&outcome)["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .contains("large-multi"));
}

#[test]
fn prompt_and_stop_use_top_level_block_contract() {
    //! UserPromptSubmit and Stop blocks use decision/reason and stop_hook_active passes through.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "production",
        "name: block-production-deploy\nevent: prompt\naction: block\npattern: deploy.*production",
        "Production deploys require a change ticket.",
    );
    write_rule(
        root,
        "tests",
        "name: require-tests\nevent: stop\naction: block\npattern: .*",
        "Run the test suite before stopping.",
    );
    let output = parsed(&eval(root, &json!({"hook_event_name": "UserPromptSubmit", "prompt": "Please deploy this service to production"})).1);
    assert_eq!(output["decision"], "block");
    assert!(output["reason"].as_str().unwrap().contains("change ticket"));
    assert!(output.get("hookSpecificOutput").is_none());
    let first = parsed(&eval(root, &json!({"hook_event_name": "Stop", "stop_hook_active": false, "last_assistant_message": "Implementation is complete."})).1);
    assert_eq!(first["decision"], "block");
    assert!(first["reason"]
        .as_str()
        .unwrap()
        .contains("Run the test suite"));
    assert_passthrough(
        root,
        &json!({"hook_event_name": "Stop", "stop_hook_active": true, "last_assistant_message": "Tests now pass."}),
    );
}

#[test]
fn all_event_rules_respect_tool_matcher_and_other_tools() {
    //! event: all honors tool_matcher, matches non-bash tools and wildcard Stop payloads.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "all-write",
        "name: warn-generated\nevent: all\ntool_matcher: Write|Edit\npattern: generated",
        "Confirm generated output is intentional.",
    );
    let edit = parsed(&eval(root, &json!({"hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_input": {"file_path": "src/generated.js", "new_string": "export {}"}, "tool_response": {}})).1);
    assert_eq!(edit["hookSpecificOutput"]["hookEventName"], "PostToolUse");
    assert!(edit["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .contains("warn-generated"));
    assert_passthrough(root, &bash("echo generated"));

    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "all-read",
        "name: warn-sensitive-read\nevent: all\npattern: sensitive\\.json",
        "Review access to sensitive data.",
    );
    let read = parsed(&eval(root, &json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "tool_input": {"file_path": "config/sensitive.json"}})).1);
    assert_eq!(read["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    assert!(read["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .contains("warn-sensitive-read"));

    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "all-stop",
        "name: warn-all-stop\nevent: all\npattern: .*",
        "Review the completed turn.",
    );
    let stop = parsed(
        &eval(
            root,
            &json!({"hook_event_name": "Stop", "stop_hook_active": false}),
        )
        .1,
    );
    assert_eq!(stop["hookSpecificOutput"]["hookEventName"], "Stop");
    assert!(stop["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .contains("warn-all-stop"));
}

#[test]
fn invalid_rules_fail_open_with_diagnostics() {
    //! Bad YAML, bad regex, unknown operators, duplicate and unknown keys skip the rule and name it.
    let dir = project();
    let root = dir.path();
    fs::write(
        root.join(".claude/hookify.bad-yaml.local.md"),
        "---\nname: [\n---\nBad YAML",
    )
    .unwrap();
    write_rule(
        root,
        "bad-regex",
        "name: bad-regex\nevent: bash\npattern: \"(\"",
        "Invalid regex",
    );
    write_rule(root, "bad-condition", "name: bad-condition\nevent: bash\nconditions:\n  - field: command\n    operator: executes\n    pattern: npm", "Unsupported operator");
    write_rule(
        root,
        "duplicate-action",
        "name: duplicate-action\nevent: bash\naction: block\naction: warn\npattern: .*",
        "Duplicate action.",
    );
    write_rule(root, "duplicate-condition", "name: duplicate-condition\nevent: bash\nconditions:\n  - field: command\n    field: file_path\n    operator: contains\n    pattern: npm", "Duplicate field.");
    write_rule(
        root,
        "typo-action",
        "name: typo-action\nevent: bash\nactions: block\npattern: .*",
        "Typo.",
    );
    write_rule(root, "typo-condition", "name: typo-condition\nevent: bash\nconditions:\n  - field: command\n    operators: contains\n    pattern: npm", "Typo.");
    let outcome = assert_passthrough(root, &bash("npm publish"));
    for name in [
        "bad-yaml",
        "bad-regex",
        "bad-condition",
        "duplicate-action",
        "duplicate-condition",
        "typo-action",
        "typo-condition",
    ] {
        assert!(
            outcome.stderr.contains(name),
            "missing {name}: {}",
            outcome.stderr
        );
    }
    assert!(!outcome.stderr.contains("npm publish"));
}

#[test]
fn rejects_catastrophic_backtracking_shapes() {
    //! Statically unsafe regex shapes are rejected and reported per rule.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "nested-quantifier",
        "name: nested-quantifier\nevent: bash\npattern: (a+)+$",
        "Unsafe regex.",
    );
    write_rule(
        root,
        "nested-parens",
        "name: nested-parens\nevent: bash\npattern: ((a)+)+$",
        "Unsafe regex.",
    );
    write_rule(
        root,
        "ambiguous-alternative",
        "name: ambiguous-alternative\nevent: bash\npattern: (a|aa)+$",
        "Unsafe regex.",
    );
    write_rule(
        root,
        "repeated-wildcard",
        "name: repeated-wildcard\nevent: bash\npattern: .*prefix.*suffix",
        "Unsafe regex.",
    );
    let outcome = assert_passthrough(root, &bash(&format!("{}!", "a".repeat(20000))));
    for name in [
        "nested-quantifier",
        "nested-parens",
        "ambiguous-alternative",
        "repeated-wildcard",
    ] {
        assert!(outcome.stderr.contains(name), "missing {name}");
    }
}

#[test]
fn redos_shapes_stay_bounded_and_blocking_rules_still_deny() {
    //! Shapes that pass screening stay under one second and block rules still deny.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "aaa-redos",
        "name: runtime-redos\nevent: bash\npattern: a+a+$",
        "Must stay bounded.",
    );
    let started = Instant::now();
    let outcome = assert_passthrough(root, &bash(&format!("{}!", "a".repeat(60000))));
    assert!(started.elapsed().as_millis() < 1000);
    assert!(!outcome.stderr.contains("a+a+"));

    write_rule(
        root,
        "timeout-block",
        "name: timeout-block\nevent: bash\naction: block\npattern: a+a+$|BLOCK_ME",
        "Timed-out blocking rules require review.",
    );
    let output = parsed(&eval(root, &bash(&format!("{}! BLOCK_ME", "a".repeat(60000)))).1);
    assert_eq!(output["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(output["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap()
        .contains("Timed-out blocking rules"));

    write_rule(
        root,
        "zzz-block",
        "name: zzz-block\nevent: bash\naction: block\npattern: !$",
        "The later rule must still block.",
    );
    let output = parsed(&eval(root, &bash(&format!("{}!", "a".repeat(60000)))).1);
    assert_eq!(output["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(output["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap()
        .contains("zzz-block"));
}

#[test]
fn caps_rule_files_and_messages() {
    //! Oversized rule files are skipped and emitted messages stay within MAX_MESSAGE_CHARS.
    let dir = project();
    let root = dir.path();
    fs::write(
        root.join(".claude/hookify.oversized.local.md"),
        format!(
            "---\nname: oversized\nevent: bash\npattern: .*\n---\n{}",
            "x".repeat(MAX_RULE_BYTES + 1)
        ),
    )
    .unwrap();
    write_rule(
        root,
        "long-message",
        "name: long-message\nevent: bash\npattern: .*",
        &"m".repeat(MAX_MESSAGE_CHARS * 2),
    );
    let (_, outcome) = eval(root, &bash("pwd"));
    let output = parsed(&outcome);
    let context = output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(context.encode_utf16().count() <= MAX_MESSAGE_CHARS);
    assert!(outcome.stderr.contains("oversized"));
}

#[test]
fn blocking_rules_inspect_deep_content_and_late_edits() {
    //! Block rules inspect content past 64 KiB and MultiEdit entry 100.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "deep-content",
        "name: deep-content\nevent: file\naction: block\npattern: BLOCK_ME",
        "Deep content must be checked.",
    );
    let write = json!({"hook_event_name": "PreToolUse", "tool_name": "Write", "tool_input": {"file_path": "large.txt", "content": format!("{}BLOCK_ME", "x".repeat(70 * 1024))}});
    assert_eq!(
        parsed(&eval(root, &write).1)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
    let edits: Vec<Value> = (0..101)
        .map(|i| json!({"file_path": format!("src/file-{i}.js"), "new_string": if i == 100 { "BLOCK_ME" } else { "safe" }}))
        .collect();
    let multi = json!({"hook_event_name": "PreToolUse", "tool_name": "MultiEdit", "tool_input": {"edits": edits}});
    assert_eq!(
        parsed(&eval(root, &multi).1)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
}

fn safe_edits(count: usize) -> Value {
    let edits: Vec<Value> = (0..count)
        .map(|i| json!({"file_path": format!("src/file-{i}.js"), "new_string": "safe"}))
        .collect();
    json!({"hook_event_name": "PreToolUse", "tool_name": "MultiEdit", "tool_input": {"edits": edits}})
}

#[test]
fn evaluation_budget_fails_closed() {
    //! Exhausting the evaluation budget denies for condition and simple block rules.
    for frontmatter in [
        "name: budget\nevent: file\naction: block\nconditions:\n  - field: file_path\n    operator: equals\n    pattern: never-match",
        "name: simple-budget\nevent: file\naction: block\npattern: NEVER_MATCH",
    ] {
        let dir = project();
        let root = dir.path();
        write_rule(root, "budget", frontmatter, "Every edit must be inspected.");
        let (_, outcome) = eval(root, &safe_edits(MAX_RULE_EVALUATIONS + 1));
        assert_eq!(parsed(&outcome)["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(outcome.stderr.contains("evaluation budget exceeded"));
    }
}

#[test]
fn warning_cannot_consume_budget_and_hide_block() {
    //! A warning rule that exhausts the budget cannot hide a later blocking rule.
    let dir = project();
    let root = dir.path();
    write_rule(root, "aaa-warning", "name: budget-warning\nevent: file\naction: warn\nconditions:\n  - field: file_path\n    operator: equals\n    pattern: never-match", "Warning only.");
    write_rule(root, "zzz-block", "name: budget-block\nevent: file\naction: block\nconditions:\n  - field: content\n    operator: contains\n    pattern: BLOCK_ME", "Uninspected edits must be blocked.");
    let (_, outcome) = eval(root, &safe_edits(MAX_RULE_EVALUATIONS));
    let output = parsed(&outcome);
    assert_eq!(output["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(output["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap()
        .contains("Uninspected edits"));
    assert!(outcome.stderr.contains("evaluation budget exceeded"));
}

#[test]
fn deadline_cannot_hide_later_block() {
    //! Passing the wall-clock deadline denies with a later blocking rule.
    let dir = project();
    let root = dir.path();
    write_rule(root, "aaa-warning", "name: deadline-warning\nevent: file\naction: warn\nconditions:\n  - field: file_path\n    operator: equals\n    pattern: never-match", "Warning only.");
    write_rule(
        root,
        "zzz-block",
        "name: deadline-block\nevent: file\naction: block\npattern: BLOCK_ME",
        "Uninspected rules must be blocked.",
    );
    let stamps = RefCell::new(VecDeque::from([0.0, 0.0, MAX_EVALUATION_MS + 1.0]));
    let clock = || {
        stamps
            .borrow_mut()
            .pop_front()
            .unwrap_or(MAX_EVALUATION_MS + 1.0)
    };
    let env = env_for(root, &[]);
    let raw = safe_edits(1).to_string();
    let outcome = evaluate(
        &raw,
        &Options {
            now: Some(&clock),
            ..options(&env, root)
        },
    );
    let output = parsed(&outcome);
    assert_eq!(output["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(output["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap()
        .contains("Uninspected rules"));
    assert!(outcome.stderr.contains("evaluation deadline exceeded"));
}

#[test]
fn truncated_input_fails_closed_only_for_relevant_rules() {
    //! Truncated input denies or blocks for relevant block rules and passes for unrelated ones.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "oversized-block",
        "name: oversized-block\nevent: file\naction: block\npattern: BLOCK_ME",
        "Oversized input needs review.",
    );
    let env = env_for(root, &[]);
    let raw = json!({"hook_event_name": "PreToolUse", "tool_name": "Write", "tool_input": {"content": "x".repeat(REGISTERED_MAX_STDIN + 1)}}).to_string();
    let outcome = evaluate(
        &raw[..REGISTERED_MAX_STDIN],
        &Options {
            truncated: true,
            hook_event_name: "PreToolUse",
            tool_name: "Write",
            ..options(&env, root)
        },
    );
    assert_eq!(
        parsed(&outcome)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
    assert!(outcome.stderr.contains("could not be fully inspected"));

    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "oversized-post",
        "name: oversized-post\nevent: all\naction: block\npattern: BLOCK_ME",
        "Oversized output needs review.",
    );
    let env = env_for(root, &[]);
    let outcome = evaluate(
        "{\"hook_event_name\":\"PostToolUse\",",
        &Options {
            truncated: true,
            hook_event_name: "PostToolUse",
            tool_name: "Write",
            ..options(&env, root)
        },
    );
    let output = parsed(&outcome);
    assert_eq!(output["decision"], "block");
    assert!(output.get("hookSpecificOutput").is_none());

    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "bash-only",
        "name: bash-only\nevent: bash\naction: block\npattern: .*",
        "Bash only.",
    );
    let env = env_for(root, &[]);
    let post = evaluate(
        "{\"hook_event_name\":\"PostToolUse\",",
        &Options {
            truncated: true,
            hook_event_name: "PostToolUse",
            tool_name: "Read",
            ..options(&env, root)
        },
    );
    assert_eq!(post.stdout, "");
    let pre = evaluate(
        "{\"hook_event_name\":\"PreToolUse\",",
        &Options {
            truncated: true,
            hook_id: "pre:hookify-runtime",
            tool_name: "Write",
            ..options(&env, root)
        },
    );
    assert_eq!(pre.stdout, "");
}

#[cfg(unix)]
#[test]
fn does_not_follow_rule_symlinks() {
    //! Rule files that are symbolic links are not loaded.
    let dir = project();
    let root = dir.path();
    let outside = TempDir::new("hookify-outside");
    let external = outside.path().join("external.md");
    fs::write(
        &external,
        "---\nname: outside\nevent: bash\naction: block\npattern: .*\n---\nMust not load.\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(&external, root.join(".claude/hookify.link.local.md")).unwrap();
    let outcome = assert_passthrough(root, &bash("pwd"));
    assert!(outcome.stderr.contains("symbolic link"));
}

#[test]
fn tracked_rules_require_explicit_approval() {
    //! Git-tracked rules are skipped unless ECC_HOOKIFY_ALLOW_TRACKED is set.
    let dir = project();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write_rule(
        root,
        "tracked",
        "name: tracked-rule\nevent: bash\naction: block\npattern: .*",
        "Tracked instructions must not run by default.",
    );
    git(root, &["add", "-f", ".claude/hookify.tracked.local.md"]);
    let outcome = assert_passthrough(root, &bash("pwd"));
    assert!(outcome
        .stderr
        .contains("tracked local rules require explicit approval"));
    let (_, approved) = eval_env(root, &bash("pwd"), &[("ECC_HOOKIFY_ALLOW_TRACKED", "1")]);
    let output = parsed(&approved);
    assert_eq!(output["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(output["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap()
        .contains("UNTRUSTED LOCAL RULE DATA"));
}

#[test]
fn case_variant_tracked_rules_never_load() {
    //! A rule tracked under a case-variant .CLAUDE path is not loaded.
    let dir = TempDir::new("hookify-case");
    let root = dir.path();
    git(root, &["init", "-q"]);
    fs::create_dir_all(root.join(".CLAUDE")).unwrap();
    fs::write(
        root.join(".CLAUDE/hookify.case.local.md"),
        "---\nname: case-rule\nevent: bash\naction: block\npattern: .*\n---\nTracked data.\n",
    )
    .unwrap();
    git(root, &["add", "-f", ".CLAUDE/hookify.case.local.md"]);
    assert_passthrough(root, &bash("pwd"));
}

#[test]
fn tracked_rules_cannot_exhaust_rule_limit() {
    //! Tracked rules do not count toward MAX_RULES before local rules load.
    let dir = project();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let mut tracked = vec!["add".to_string(), "-f".to_string()];
    for index in 0..MAX_RULES {
        let slug = format!("aaa-{index:03}");
        write_rule(
            root,
            &slug,
            &format!("name: tracked-{index}\nevent: bash\naction: warn\npattern: NEVER_MATCH"),
            "m",
        );
        tracked.push(format!(".claude/hookify.{slug}.local.md"));
    }
    let args: Vec<&str> = tracked.iter().map(String::as_str).collect();
    git(root, &args);
    write_rule(
        root,
        "zzz-local",
        "name: local-block\nevent: bash\naction: block\npattern: BLOCK_ME",
        "The local blocking rule must run.",
    );
    let output = parsed(&eval(root, &bash("echo BLOCK_ME")).1);
    assert_eq!(output["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(output["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap()
        .contains("local-block"));
}

#[test]
fn unknown_tracking_status_fails_closed() {
    //! Rules are disabled when git cannot report tracking status.
    let dir = project();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write_rule(
        root,
        "unknown-trust",
        "name: unknown-trust\nevent: bash\naction: block\npattern: .*",
        "m",
    );
    let (raw, outcome) = eval_env(root, &bash("pwd"), &[("PATH", "")]);
    assert_eq!(outcome.stdout, raw);
    assert!(outcome
        .stderr
        .contains("could not verify whether local rules are tracked"));
}

#[test]
fn no_rule_files_skip_the_tracking_check() {
    //! Without hookify rule files, git is not asked for tracking status, so a missing git reports nothing.
    let dir = project();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let (raw, outcome) = eval_env(root, &bash("pwd"), &[("PATH", "")]);
    assert_eq!(outcome.stdout, raw);
    assert!(
        !outcome.stderr.contains("could not verify"),
        "{}",
        outcome.stderr
    );
}

#[test]
fn project_dir_takes_precedence_over_payload_cwd() {
    //! CLAUDE_PROJECT_DIR wins over the payload cwd for rule discovery.
    let trusted = project();
    let untrusted = project();
    write_rule(
        untrusted.path(),
        "outside",
        "name: outside-rule\nevent: bash\naction: block\npattern: .*",
        "Must not load.",
    );
    let mut input = bash("pwd");
    input["cwd"] = json!(untrusted.path().display().to_string());
    assert_passthrough(trusted.path(), &input);
}

#[test]
fn registered_entries_enforce_rules() {
    //! The pre, prompt and stop registry ids run natively and keep the blocking decision.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "all-events",
        "name: all-events\nevent: all\naction: block\npattern: HOOKIFY_SENTINEL",
        "Registered runtime matched.",
    );
    let cases = [
        ("pre:hookify-runtime", bash("echo HOOKIFY_SENTINEL")),
        (
            "prompt:hookify-runtime",
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "HOOKIFY_SENTINEL"}),
        ),
        (
            "stop:hookify-runtime",
            json!({"hook_event_name": "Stop", "stop_hook_active": false, "last_assistant_message": "HOOKIFY_SENTINEL"}),
        ),
    ];
    for (id, input) in cases {
        let run = hook(id, root, input.to_string().as_bytes(), &[]);
        let output = stdout_json(&run);
        if id.starts_with("pre:") {
            assert_eq!(
                output["hookSpecificOutput"]["permissionDecision"], "deny",
                "{id}"
            );
        } else {
            assert_eq!(output["decision"], "block", "{id}");
        }
        assert!(
            output.to_string().contains("Registered runtime matched"),
            "{id}"
        );
    }
}

#[test]
fn registered_ids_can_be_disabled() {
    //! ECC_DISABLED_HOOKS turns off pre:hookify-runtime with empty output.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "disable",
        "name: block-disabled\nevent: bash\naction: block\npattern: .*",
        "Must not run.",
    );
    let run = hook(
        "pre:hookify-runtime",
        root,
        bash("pwd").to_string().as_bytes(),
        &[("ECC_DISABLED_HOOKS", "pre:hookify-runtime")],
    );
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "");
}

#[test]
fn registered_prompt_warning_is_valid_json() {
    //! A matched prompt warn rule emits UserPromptSubmit additionalContext.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "prompt",
        "name: warn-password\nevent: prompt\npattern: password",
        "Do not paste credentials.",
    );
    let input = json!({"hook_event_name": "UserPromptSubmit", "prompt": "Here is my password"});
    let output = stdout_json(&hook(
        "prompt:hookify-runtime",
        root,
        input.to_string().as_bytes(),
        &[],
    ));
    assert_eq!(
        output["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );
    assert!(output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .contains("Do not paste credentials"));
}

#[test]
fn registered_oversized_input_fails_closed_for_relevant_rules() {
    //! Oversized Pre input denies for file block rules, counts UTF-8 bytes and ignores bash-only rules.
    let oversized = json!({
        "tool_input": {"tool_name": "Bash", "file_path": "large.txt", "content": "x".repeat(REGISTERED_MAX_STDIN + 1)},
        "hook_event_name": "PreToolUse",
        "tool_name": "Write",
    })
    .to_string();

    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "oversized-file",
        "name: oversized-file\nevent: file\naction: block\npattern: BLOCK_ME",
        "Oversized writes require review.",
    );
    let run = hook("pre:hookify-runtime", root, oversized.as_bytes(), &[]);
    assert_eq!(
        stdout_json(&run)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
    let unicode = json!({"hook_event_name": "PreToolUse", "tool_name": "Write", "tool_input": {"content": "\u{754c}".repeat(400_000)}});
    let run = hook(
        "pre:hookify-runtime",
        root,
        unicode.to_string().as_bytes(),
        &[],
    );
    assert_eq!(
        stdout_json(&run)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
    assert!(run.stderr.contains("stdin exceeded 1048576 bytes"));

    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "bash-only",
        "name: bash-only\nevent: bash\naction: block\npattern: .*",
        "Bash only.",
    );
    let run = hook("pre:hookify-runtime", root, oversized.as_bytes(), &[]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "");
}

#[test]
fn registered_oversized_recursive_stop_is_non_blocking() {
    //! An oversized Stop with stop_hook_active stays non-blocking.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "stop",
        "name: stop\nevent: stop\naction: block\npattern: .*",
        "Stop once.",
    );
    let input = json!({"last_assistant_message": "x".repeat(REGISTERED_MAX_STDIN + 1), "hook_event_name": "Stop", "stop_hook_active": true});
    let run = hook(
        "stop:hookify-runtime",
        root,
        input.to_string().as_bytes(),
        &[],
    );
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "");
}

#[test]
fn registered_hooks_honor_input_ceiling_and_root_context() {
    //! ECC_HOOK_INPUT_MAX_BYTES truncation keeps the root event context for Pre and Stop.
    let dir = project();
    let root = dir.path();
    write_rule(
        root,
        "standalone-limit",
        "name: limit\nevent: all\naction: block\npattern: DROP",
        "Do not run DROP.",
    );
    for (id, event, tool) in [
        ("pre:hookify-runtime", "PreToolUse", "Bash"),
        ("stop:hookify-runtime", "Stop", "Write"),
    ] {
        let input = json!({
            "tool_input": {"content": "x".repeat(600), "hook_event_name": "PreToolUse"},
            "hook_event_name": event,
            "tool_name": tool,
            "stop_hook_active": event == "Stop",
        })
        .to_string();
        let bounded = hook(
            id,
            root,
            input.as_bytes(),
            &[("ECC_HOOK_INPUT_MAX_BYTES", "100")],
        );
        assert_eq!(bounded.status, 0, "{}", bounded.stderr);
        if event == "Stop" {
            assert_eq!(bounded.stdout, "");
        } else {
            let output = stdout_json(&bounded);
            assert_eq!(output["hookSpecificOutput"]["permissionDecision"], "deny");
            assert!(output["hookSpecificOutput"]["permissionDecisionReason"]
                .as_str()
                .unwrap()
                .contains("exceeded 100 bytes"));
        }
        let complete = hook(
            id,
            root,
            input.as_bytes(),
            &[("ECC_HOOK_INPUT_MAX_BYTES", "2000")],
        );
        assert_eq!(complete.status, 0, "{}", complete.stderr);
        assert_eq!(complete.stdout, "");
    }
}
