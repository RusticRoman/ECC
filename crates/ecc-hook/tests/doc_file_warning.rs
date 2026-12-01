#[path = "support/native.rs"]
mod support;

use serde_json::json;
use support::{additional_context, run_hook, Run, TempDir};

use ecc_hook::hooks::doc_file_warning::is_suspicious_doc_path;

fn run_raw(input: &str) -> Run {
    let home = TempDir::new("doc-file-warning");
    run_hook(
        "pre:write:doc-file-warning",
        input.as_bytes(),
        home.path(),
        home.path(),
        &[],
    )
}

fn run_path(file_path: &str) -> Run {
    run_raw(&json!({ "tool_input": { "file_path": file_path } }).to_string())
}

#[test]
fn allows_standard_structured_and_non_denylist_paths() {
    //! Standard docs, structured directories, .plan.md, non-doc and non-denylist names never warn.
    let allowed = [
        "README.md",
        "CLAUDE.md",
        "AGENTS.md",
        "CONTRIBUTING.md",
        "CHANGELOG.md",
        "LICENSE.md",
        "SKILL.md",
        "MEMORY.md",
        "WORKLOG.md",
        "docs/foo.md",
        "docs/guide/setup.md",
        "docs/TODO.md",
        "docs/specs/NOTES.md",
        "skills/bar.md",
        "skills/testing/tdd.md",
        ".history/session.md",
        "memory/patterns.md",
        ".claude/commands/deploy.md",
        ".claude/plans/roadmap.md",
        ".claude/projects/myproject.md",
        ".github/ISSUE_TEMPLATE/bug.md",
        "commands/triage.md",
        "benchmarks/test.md",
        "templates/DRAFT.md",
        "feature.plan.md",
        "src/refactor.plan.md",
        "foo.js",
        "app.py",
        "styles.css",
        "data.json",
        "image.png",
        "random-notes.md",
        "notes.txt",
        "scratch.md",
        "ideas.txt",
        "todo-list.md",
        "my-draft.md",
        "meeting-notes.txt",
        "TODO.MD",
        "NOTES.TXT",
        "docs\\specs\\NOTES.md",
    ];
    for path in allowed {
        assert!(!is_suspicious_doc_path(path), "{path} should be allowed");
    }
    let run = run_path("README.md");
    assert_eq!(run.status, 0);
    assert_eq!(run.stdout, "");
    assert!(!run.stderr.contains("WARNING"), "{}", run.stderr);
}

#[test]
fn warns_on_denylist_names_outside_structured_dirs() {
    //! Ad-hoc denylist names outside structured dirs warn through PreToolUse additionalContext with exit 0.
    for path in [
        "NOTES.md",
        "TODO.md",
        "SCRATCH.md",
        "TEMP.md",
        "DRAFT.txt",
        "BRAINSTORM.md",
        "SPIKE.md",
        "DEBUG.md",
        "WIP.txt",
        "src/NOTES.md",
        "lib/TODO.txt",
        "src\\SCRATCH.md",
    ] {
        assert!(is_suspicious_doc_path(path), "{path} should warn");
    }
    let run = run_path("lib/TODO.txt");
    assert_eq!(run.status, 0);
    assert!(!run.stderr.contains("WARNING"), "{}", run.stderr);
    let context = additional_context(&run.stdout);
    assert!(context.contains("WARNING"), "{context}");
    assert!(context.contains("lib/TODO.txt"), "{context}");
}

#[test]
fn empty_missing_and_invalid_input_stay_silent() {
    //! Empty objects, missing or empty file_path and non-JSON input exit 0 with no warning.
    for input in [
        "{}".to_string(),
        json!({ "tool_input": {} }).to_string(),
        json!({ "tool_input": { "file_path": "" } }).to_string(),
        "not-json".to_string(),
    ] {
        let run = run_raw(&input);
        assert_eq!(run.status, 0, "{input}");
        assert_eq!(run.stdout, "", "{input}");
        assert!(!run.stderr.contains("WARNING"), "{input}: {}", run.stderr);
    }
}
