#[path = "support/native.rs"]
mod support;

use std::path::Path;
use std::process::Command;

use support::{run_hook, Run, TempDir};

const HOOK: &str = "stop:check-console-log";

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn seed_repo(repo: &Path, files: &[(&str, &str)]) {
    std::fs::create_dir_all(repo).unwrap();
    git(repo, &["init", "-q"]);
    for (name, body) in files {
        let path = repo.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    git(repo, &["add", "-A"]);
    git(
        repo,
        &[
            "-c",
            "user.email=t@t.local",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "seed",
        ],
    );
}

fn run_in(cwd: &Path, home: &Path, input: &str, extra: &[(&str, &str)]) -> Run {
    run_hook(HOOK, input.as_bytes(), cwd, home, extra)
}

#[test]
fn passes_through_without_git_repo() {
    //! Outside a git repo, empty, invalid and large stdin exit 0 without warnings or extra stdout.
    let home = TempDir::new("console-log-home");
    let big = serde_json::json!({ "tool_name": "x".repeat(500_000) }).to_string();
    for input in [
        "{\"tool_name\":\"Write\",\"tool_input\":{}}",
        "",
        "not valid json",
        big.as_str(),
    ] {
        let result = run_in(home.path(), home.path(), input, &[]);
        assert_eq!(result.status, 0);
        assert_eq!(result.stdout, "");
        assert!(
            !result.stderr.contains("console.log found"),
            "{}",
            result.stderr
        );
    }
}

#[test]
fn warns_with_repo_root_paths_from_a_subdirectory() {
    //! Modified files are reported with repo-root paths from a subdirectory session, also under diff.relative=true.
    let home = TempDir::new("console-log-home");
    let repo = TempDir::new("console-log-repo");
    seed_repo(
        repo.path(),
        &[("packages/app/src/a.ts", "export const a = 1;\n")],
    );
    std::fs::write(
        repo.path().join("packages/app/src/a.ts"),
        "export const a = 1;\nconsole.log(a);\n",
    )
    .unwrap();
    let app = repo.path().join("packages/app");

    let result = run_in(&app, home.path(), "{}", &[]);
    assert_eq!(result.status, 0);
    assert!(
        result
            .stderr
            .contains("console.log found in packages/app/src/a.ts"),
        "{}",
        result.stderr
    );
    assert!(
        result
            .stderr
            .contains("Remove console.log statements before committing"),
        "{}",
        result.stderr
    );

    git(repo.path(), &["config", "diff.relative", "true"]);
    let relative = run_in(&app, home.path(), "{}", &[]);
    assert!(
        relative
            .stderr
            .contains("console.log found in packages/app/src/a.ts"),
        "{}",
        relative.stderr
    );
}

#[test]
fn ignores_inherited_git_environment() {
    //! GIT_DIR, GIT_WORK_TREE and GIT_INDEX_FILE from the parent never redirect the hook to a foreign repo.
    let home = TempDir::new("console-log-home");
    let root = TempDir::new("console-log-env");
    let session = root.path().join("session");
    let foreign = root.path().join("foreign");
    seed_repo(&session, &[("src/local.ts", "export const value = 1;\n")]);
    seed_repo(&foreign, &[("src/foreign.ts", "export const value = 1;\n")]);
    std::fs::write(
        foreign.join("src/foreign.ts"),
        "console.log(\"foreign\");\n",
    )
    .unwrap();
    let git_dir = foreign.join(".git");
    let index = git_dir.join("index");
    let env = [
        ("GIT_DIR", git_dir.to_str().unwrap()),
        ("GIT_WORK_TREE", foreign.to_str().unwrap()),
        ("GIT_INDEX_FILE", index.to_str().unwrap()),
    ];

    let clean = run_in(&session, home.path(), "{}", &env);
    assert_eq!(clean.status, 0);
    assert!(
        !clean.stderr.contains("console.log found"),
        "{}",
        clean.stderr
    );

    std::fs::write(session.join("src/local.ts"), "console.log(\"local\");\n").unwrap();
    let local = run_in(&session, home.path(), "{}", &env);
    assert_eq!(local.status, 0);
    assert!(
        local.stderr.contains("console.log found in src/local.ts"),
        "{}",
        local.stderr
    );
    assert!(!local.stderr.contains("foreign.ts"), "{}", local.stderr);
}

#[test]
fn excluded_paths_are_not_reported() {
    //! Test, spec, config, scripts/, __tests__/ and __mocks__/ files are excluded; ordinary sources are reported.
    let home = TempDir::new("console-log-home");
    let repo = TempDir::new("console-log-repo");
    let excluded = [
        "src/utils.test.ts",
        "src/utils.test.js",
        "src/utils.test.tsx",
        "src/utils.test.jsx",
        "src/utils.spec.ts",
        "src/utils.spec.js",
        "src/utils.config.ts",
        "src/utils.config.js",
        "scripts/hooks/session-end.js",
        "__tests__/utils.ts",
        "__mocks__/api.ts",
    ];
    let included = ["src/utils.ts", "src/main.tsx", "src/app.js"];
    let seeded: Vec<(&str, &str)> = excluded
        .iter()
        .chain(&included)
        .map(|f| (*f, "export {};\n"))
        .collect();
    seed_repo(repo.path(), &seeded);
    for file in excluded.iter().chain(&included) {
        std::fs::write(repo.path().join(file), "console.log(1);\n").unwrap();
    }

    let result = run_in(repo.path(), home.path(), "{}", &[]);
    assert_eq!(result.status, 0);
    for file in included {
        assert!(
            result
                .stderr
                .contains(&format!("console.log found in {file}\n")),
            "{file}: {}",
            result.stderr
        );
    }
    for file in excluded {
        assert!(
            !result
                .stderr
                .contains(&format!("console.log found in {file}\n")),
            "{file}: {}",
            result.stderr
        );
    }
}
