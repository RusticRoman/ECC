#[path = "support/native.rs"]
mod support;

use std::path::Path;

use serde_json::{json, Value};
use support::{run_hook, Run, TempDir};

use ecc_hook::hooks::config_protection::is_protected_name;

const HINT: &str = "disable the config-protection hook temporarily";

fn run_with(input: &[u8], extra: &[(&str, &str)]) -> Run {
    let home = TempDir::new("config-protection-home");
    run_hook(
        "pre:config-protection",
        input,
        home.path(),
        home.path(),
        extra,
    )
}

fn run(input: &Value) -> Run {
    run_with(input.to_string().as_bytes(), &[])
}

fn write_input(path: &Path) -> Value {
    json!({ "tool_name": "Write", "tool_input": { "file_path": path, "content": "{}" } })
}

fn edit_input(path: &Path) -> Value {
    json!({ "tool_name": "Edit", "tool_input": { "file_path": path } })
}

fn truncated_input() -> Vec<u8> {
    json!({
        "tool_name": "Write",
        "tool_input": { "file_path": ".eslintrc.js", "content": "x".repeat(1024 * 1024 + 2048) }
    })
    .to_string()
    .into_bytes()
}

#[test]
fn blocks_existing_protected_config_and_allows_safe_edits() {
    //! Existing protected configs exit 2 with the BLOCKED message and no stdout; safe edits pass silently.
    let dir = TempDir::new("config-protection");
    let path = dir.path().join(".eslintrc.js");
    std::fs::write(&path, "module.exports = {};").unwrap();
    for input in [write_input(&path), edit_input(&path)] {
        let result = run(&input);
        assert_eq!(result.status, 2, "{}", result.stderr);
        assert_eq!(result.stdout, "");
        assert!(
            result
                .stderr
                .contains("BLOCKED: Modifying .eslintrc.js is not allowed."),
            "{}",
            result.stderr
        );
    }

    let safe = run(
        &json!({ "tool_name": "Write", "tool_input": { "file_path": "src/index.js", "content": "console.log(\"ok\");" } }),
    );
    assert_eq!(safe.status, 0);
    assert_eq!(safe.stdout, "");
    assert!(!safe.stderr.contains("BLOCKED"), "{}", safe.stderr);
}

#[test]
fn truncated_payload_blocks_with_size_warning() {
    //! A truncated protected payload exits 2 with the size and truncated-payload warnings and no stdout.
    let result = run_with(&truncated_input(), &[]);
    assert_eq!(result.status, 2);
    assert_eq!(result.stdout, "");
    assert!(
        result.stderr.contains("Hook input exceeded 1048576 bytes"),
        "{}",
        result.stderr
    );
    assert!(
        result.stderr.contains("truncated payload"),
        "{}",
        result.stderr
    );
}

#[test]
fn recovery_hint_follows_show_recovery_hints() {
    //! The disable-hook hint is hidden by default and shown for normalized truthy ECC_SHOW_RECOVERY_HINTS.
    let dir = TempDir::new("config-protection");
    let path = dir.path().join(".eslintrc.js");
    std::fs::write(&path, "module.exports = {};").unwrap();
    let input = write_input(&path).to_string();

    let hidden = run_with(input.as_bytes(), &[("ECC_SHOW_RECOVERY_HINTS", "")]);
    assert_eq!(hidden.status, 2);
    assert!(!hidden.stderr.contains(HINT), "{}", hidden.stderr);
    for value in [" true ", "enable"] {
        let shown = run_with(input.as_bytes(), &[("ECC_SHOW_RECOVERY_HINTS", value)]);
        assert_eq!(shown.status, 2);
        assert!(shown.stderr.contains(HINT), "{value}: {}", shown.stderr);
    }

    let truncated_hidden = run_with(&truncated_input(), &[("ECC_SHOW_RECOVERY_HINTS", "")]);
    assert_eq!(truncated_hidden.status, 2);
    assert!(
        !truncated_hidden.stderr.contains(HINT),
        "{}",
        truncated_hidden.stderr
    );
    let truncated_shown = run_with(&truncated_input(), &[("ECC_SHOW_RECOVERY_HINTS", " true ")]);
    assert_eq!(truncated_shown.status, 2);
    assert!(
        truncated_shown.stderr.contains(HINT),
        "{}",
        truncated_shown.stderr
    );
}

#[test]
fn first_time_creation_is_allowed() {
    //! Creating a protected config that does not exist yet, even under a missing parent, exits 0 silently.
    let dir = TempDir::new("config-protection");
    for path in [
        dir.path().join("eslint.config.mjs"),
        dir.path().join("no-such-parent").join(".prettierrc"),
        dir.path().join(".prettierignore"),
        dir.path().join("eslint.config.new.mjs"),
    ] {
        let result = run(&write_input(&path));
        assert_eq!(result.status, 0, "{}: {}", path.display(), result.stderr);
        assert_eq!(result.stdout, "");
        assert!(!result.stderr.contains("BLOCKED"), "{}", result.stderr);
    }
}

#[cfg(unix)]
#[test]
fn dangling_symlink_counts_as_existing() {
    //! A protected path that is a dangling symlink is blocked.
    let dir = TempDir::new("config-protection");
    let link = dir.path().join(".eslintrc.js");
    std::os::unix::fs::symlink(dir.path().join("nowhere.js"), &link).unwrap();
    let result = run(&write_input(&link));
    assert_eq!(result.status, 2, "{}", result.stderr);
    assert_eq!(result.stdout, "");
    assert!(
        result
            .stderr
            .contains("BLOCKED: Modifying .eslintrc.js is not allowed."),
        "{}",
        result.stderr
    );
}

#[test]
fn case_variant_of_existing_config_is_blocked_on_case_insensitive_fs() {
    //! On a case-insensitive filesystem a case-variant write to an existing protected config is blocked.
    let dir = TempDir::new("config-protection");
    let real = dir.path().join(".eslintrc.js");
    let variant = dir.path().join(".ESLINTRC.JS");
    std::fs::write(&real, "module.exports = {};").unwrap();
    if std::fs::symlink_metadata(&variant).is_err() {
        return;
    }
    let result = run(&write_input(&variant));
    assert_eq!(result.status, 2, "{}", result.stderr);
    assert_eq!(result.stdout, "");
}

#[test]
fn protected_name_classification() {
    //! Linter, formatter and ignore configs, including shared/base variants, are protected; build and lookalike names are not.
    for name in [
        ".eslintignore",
        ".prettierignore",
        ".stylelintignore",
        ".markdownlintignore",
        "stylelint.config.js",
        "stylelint.config.cjs",
        "stylelint.config.mjs",
        "stylelint.config.ts",
        "stylelint.config.mts",
        "stylelint.config.cts",
        ".stylelintrc.yaml",
        ".stylelintrc.js",
        ".stylelintrc.cjs",
        ".stylelintrc.mjs",
        ".markdownlint.jsonc",
        ".markdownlint.yml",
        ".markdownlint.cjs",
        ".markdownlint.mjs",
        ".markdownlint-cli2.jsonc",
        ".markdownlint-cli2.yaml",
        ".markdownlint-cli2.cjs",
        ".markdownlint-cli2.mjs",
        ".ESLINTIGNORE",
        "eslint.config.base.mjs",
        "prettier.config.shared.cjs",
        ".eslintrc.base.json",
        "ESLint.Config.Base.MJS",
        "stylelint.config.local.ts",
        "commitlint.config.shared.cts",
        "oxlint.config.base.mts",
        ".prettierrc.shared.yml",
        ".stylelintrc.team.toml",
        ".markdownlintrc.team.jsonc",
        ".prettierrc.ts",
        ".prettierrc.mts",
        ".prettierrc.cts",
        ".prettierrc.json5",
        ".prettierrc.shared.ts",
        "biome.json",
        "biome.jsonc",
        ".biome.json",
        ".biome.jsonc",
        "BIOME.JSON",
        ".BIOME.JSONC",
        "ruff.toml",
        ".eslintrc.json",
    ] {
        assert!(is_protected_name(name), "{name} should be protected");
    }
    for name in [
        ".eslintignore.bak",
        "vite.config.ts",
        "vitest.config.ts",
        "jest.config.js",
        "playwright.config.ts",
        "tsconfig.json",
        "pyproject.toml",
        "package.json",
        "not-eslint.config.base.mjs",
        "eslint.config..mjs",
        "eslint.config.base.mjs.bak",
        "biome.results.json",
        "biome.report.jsonc",
        "biome.shared.jsonc",
        "BIOME.Team.Base.JSON",
        "biome.config.shared.js",
        "biome.json.bak",
    ] {
        assert!(!is_protected_name(name), "{name} should be allowed");
    }
}

#[test]
fn existing_files_follow_classification_without_modification() {
    //! Existing shared configs and ignore files block with their name; existing build configs and lookalikes pass; fixtures stay untouched.
    let dir = TempDir::new("config-protection");
    for (name, expected) in [
        (".eslintignore", 2),
        ("ESLint.Config.Base.MJS", 2),
        (".prettierrc.json5", 2),
        ("biome.json", 2),
        ("biome.results.json", 0),
        (".eslintignore.bak", 0),
        ("tsconfig.json", 0),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, "{}").unwrap();
        let result = run(&edit_input(&path));
        assert_eq!(result.status, expected, "{name}: {}", result.stderr);
        assert_eq!(result.stdout, "", "{name}");
        if expected == 2 {
            let message = format!("BLOCKED: Modifying {name} is not allowed.");
            assert!(
                result.stderr.contains(&message),
                "{name}: {}",
                result.stderr
            );
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
    }
}

#[test]
fn multi_edit_targets_are_checked() {
    //! MultiEdit blocks when any existing protected config appears only in edits[].file_path, and passes when none exists.
    let dir = TempDir::new("config-protection");
    let ruff = dir.path().join("ruff.toml");
    let eslintrc = dir.path().join(".eslintrc.json");
    std::fs::write(&ruff, "{}").unwrap();
    std::fs::write(&eslintrc, "{}").unwrap();

    let per_entry = run(&json!({
        "tool_name": "MultiEdit",
        "tool_input": { "edits": [{ "file_path": ruff, "old_string": "{}", "new_string": "{ }" }] }
    }));
    assert_eq!(per_entry.status, 2, "{}", per_entry.stderr);
    assert!(
        per_entry
            .stderr
            .contains("BLOCKED: Modifying ruff.toml is not allowed."),
        "{}",
        per_entry.stderr
    );

    let mixed = run(&json!({
        "tool_name": "MultiEdit",
        "tool_input": {
            "file_path": dir.path().join("app.py"),
            "edits": [
                { "old_string": "a", "new_string": "b" },
                { "file_path": eslintrc, "old_string": "{}", "new_string": "{ }" }
            ]
        }
    }));
    assert_eq!(mixed.status, 2, "{}", mixed.stderr);
    assert!(
        mixed
            .stderr
            .contains("BLOCKED: Modifying .eslintrc.json is not allowed."),
        "{}",
        mixed.stderr
    );

    let missing_then_existing = run(&json!({
        "tool_name": "MultiEdit",
        "tool_input": {
            "file_path": dir.path().join("missing").join("ruff.toml"),
            "edits": [
                { "old_string": "", "new_string": "[lint]" },
                { "file_path": eslintrc, "old_string": "{}", "new_string": "{ }" }
            ]
        }
    }));
    assert_eq!(
        missing_then_existing.status, 2,
        "{}",
        missing_then_existing.stderr
    );
    assert!(
        missing_then_existing
            .stderr
            .contains("BLOCKED: Modifying .eslintrc.json is not allowed."),
        "{}",
        missing_then_existing.stderr
    );

    let other = TempDir::new("config-protection");
    let allowed = run(&json!({
        "tool_name": "MultiEdit",
        "tool_input": {
            "file_path": other.path().join("app.py"),
            "edits": [
                { "old_string": "a", "new_string": "b" },
                { "file_path": other.path().join("lib.py"), "old_string": "a", "new_string": "b" },
                { "file_path": other.path().join("ruff.toml"), "old_string": "", "new_string": "[lint]" }
            ]
        }
    }));
    assert_eq!(allowed.status, 0, "{}", allowed.stderr);
}
