use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ecc_hook::hooks::pre_compact::select_active_session_path;

const A: &str = "/ecc-pre-compact-test/work/projA";
const B: &str = "/ecc-pre-compact-test/work/projB";

fn select(names: &[&str], files: &[(&str, String)]) -> Option<PathBuf> {
    let sessions: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
    let map: HashMap<PathBuf, String> = files
        .iter()
        .map(|(p, c)| (PathBuf::from(p), c.clone()))
        .collect();
    select_active_session_path(&sessions, A, Some("projA"), |p: &Path| map.get(p).cloned())
}

#[test]
fn selects_current_worktree_not_newest() {
    //! The session matching the current worktree wins over a newer foreign one.
    let got = select(
        &[
            "/sessions/newest-session.tmp",
            "/sessions/older-session.tmp",
        ],
        &[
            (
                "/sessions/newest-session.tmp",
                format!("**Project:** projB\n**Worktree:** {B}\n"),
            ),
            (
                "/sessions/older-session.tmp",
                format!("**Project:** projA\n**Worktree:** {A}\n"),
            ),
        ],
    );
    assert_eq!(got, Some(PathBuf::from("/sessions/older-session.tmp")));
}

#[test]
fn no_matching_worktree_returns_none() {
    //! No session for the current worktree means no foreign write.
    let got = select(
        &["/sessions/b-session.tmp"],
        &[(
            "/sessions/b-session.tmp",
            format!("**Project:** projB\n**Worktree:** {B}\n"),
        )],
    );
    assert_eq!(got, None);
}

#[test]
fn legacy_session_matches_on_project() {
    //! A legacy session without a Worktree header falls back to the project name.
    let got = select(
        &["/sessions/legacy-session.tmp"],
        &[(
            "/sessions/legacy-session.tmp",
            "**Project:** projA\n".into(),
        )],
    );
    assert_eq!(got, Some(PathBuf::from("/sessions/legacy-session.tmp")));
}

#[test]
fn explicit_foreign_worktree_is_not_project_matched() {
    //! A session with an explicit non-matching Worktree is never project-matched.
    let got = select(
        &["/sessions/x-session.tmp"],
        &[(
            "/sessions/x-session.tmp",
            format!("**Project:** projA\n**Worktree:** {B}\n"),
        )],
    );
    assert_eq!(got, None);
}

#[test]
fn blank_worktree_header_is_not_project_matched() {
    //! A present but blank Worktree header is not a legacy session.
    let got = select(
        &["/sessions/blank-session.tmp"],
        &[(
            "/sessions/blank-session.tmp",
            "**Project:** projA\n**Worktree:**   \n".into(),
        )],
    );
    assert_eq!(got, None);
}

#[test]
fn bare_worktree_header_is_not_project_matched() {
    //! A bare Worktree header with no value and no space counts as present.
    let got = select(
        &["/sessions/blank-header.tmp"],
        &[(
            "/sessions/blank-header.tmp",
            "**Project:** projA\n**Worktree:**\n".into(),
        )],
    );
    assert_eq!(got, None);
}

#[test]
fn worktree_match_beats_newer_legacy_project_match() {
    //! An exact worktree match wins over a newer legacy project match.
    let got = select(
        &["/sessions/legacy-session.tmp", "/sessions/wt-session.tmp"],
        &[
            (
                "/sessions/legacy-session.tmp",
                "**Project:** projA\n".into(),
            ),
            ("/sessions/wt-session.tmp", format!("**Worktree:** {A}\n")),
        ],
    );
    assert_eq!(got, Some(PathBuf::from("/sessions/wt-session.tmp")));
}

#[test]
fn unreadable_sessions_are_skipped() {
    //! Unreadable session files are skipped.
    let got = select(
        &["/sessions/bad-session.tmp", "/sessions/good-session.tmp"],
        &[("/sessions/good-session.tmp", format!("**Worktree:** {A}\n"))],
    );
    assert_eq!(got, Some(PathBuf::from("/sessions/good-session.tmp")));
}

#[test]
fn empty_session_list_returns_none() {
    //! An empty session list selects nothing.
    assert_eq!(select(&[], &[]), None);
}

#[test]
fn unwritable_sessions_dir_logs_error_and_exits_zero() {
    //! A failure inside the hook is logged as a PreCompact error and never blocks.
    let home = std::env::temp_dir().join(format!("ecc-pre-compact-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let blocker = home.join("data");
    std::fs::write(&blocker, "not a directory\n").unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut child = Command::new(env!("CARGO_BIN_EXE_ecc-hook"))
        .arg("pre:compact")
        .current_dir(&home)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("CLAUDE_PLUGIN_ROOT", &root)
        .env("ECC_PLUGIN_ROOT", &root)
        .env("ECC_HOOK_PROFILE", "standard")
        .env("ECC_AGENT_DATA_HOME", &blocker)
        .env("ECC_SKIP_LLM_SUMMARY", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"{}").unwrap();
    let output = child.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&home);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("[PreCompact] Error:"));
}
