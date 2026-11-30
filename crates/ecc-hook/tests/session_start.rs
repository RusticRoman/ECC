use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use serde_json::Value;

static RUNS: AtomicUsize = AtomicUsize::new(0);
const DAY: u64 = 86_400;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Fx {
    root: PathBuf,
}

impl Fx {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "ecc-session-start-{tag}-{}-{}",
            std::process::id(),
            RUNS.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(root.join("home")).unwrap();
        fs::create_dir_all(root.join("project")).unwrap();
        Fx {
            root: fs::canonicalize(&root).unwrap(),
        }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn data(&self) -> PathBuf {
        self.home().join(".claude")
    }

    fn canonical(&self) -> PathBuf {
        let dir = self.data().join("session-data");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn legacy(&self) -> PathBuf {
        let dir = self.data().join("sessions");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn learned(&self) -> PathBuf {
        let dir = self.data().join("skills").join("learned");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run(&self, input: &str, extra: &[(&str, &str)]) -> Out {
        self.run_in(&self.project(), input, extra)
    }

    fn run_in(&self, cwd: &Path, input: &str, extra: &[(&str, &str)]) -> Out {
        let root = repo_root();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ecc-hook"));
        command
            .arg("session:start")
            .current_dir(cwd)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.home())
            .env("USERPROFILE", self.home())
            .env("CLAUDE_PLUGIN_ROOT", &root)
            .env("ECC_PLUGIN_ROOT", &root)
            .env("ECC_HOOK_PROFILE", "standard")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in extra {
            command.env(key, value);
        }
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let payload = input.as_bytes().to_vec();
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(&payload);
        });
        let output = child.wait_with_output().unwrap();
        writer.join().unwrap();
        Out {
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            code: output.status.code().unwrap_or(-1),
        }
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct Out {
    stdout: String,
    stderr: String,
    code: i32,
}

impl Out {
    fn context(&self) -> String {
        assert_eq!(self.code, 0, "stderr: {}", self.stderr);
        assert!(!self.stdout.trim().is_empty(), "stderr: {}", self.stderr);
        let payload: Value = serde_json::from_str(&self.stdout).unwrap();
        assert_eq!(
            payload["hookSpecificOutput"]["hookEventName"],
            "SessionStart"
        );
        payload["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .expect("additionalContext string")
            .to_string()
    }
}

fn session_doc(
    fx: &Fx,
    content: &str,
    title: &str,
    worktree: Option<&str>,
    repo: Option<&str>,
) -> String {
    let project = fx
        .project()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    session_doc_for(&project, content, title, worktree, repo, &fx.project())
}

fn session_doc_for(
    project: &str,
    content: &str,
    title: &str,
    worktree: Option<&str>,
    repo: Option<&str>,
    cwd: &Path,
) -> String {
    let worktree = worktree
        .map(str::to_string)
        .unwrap_or_else(|| cwd.display().to_string());
    let mut lines = vec![title.to_string(), format!("**Project:** {project}")];
    if !worktree.is_empty() {
        lines.push(format!("**Worktree:** {worktree}"));
    }
    if let Some(repo) = repo {
        lines.push(format!("**Repo:** {repo}"));
    }
    lines.extend([String::new(), content.to_string(), String::new()]);
    lines.join("\n")
}

fn set_age(path: &Path, seconds_ago: u64) {
    let time = SystemTime::now() - Duration::from_secs(seconds_ago);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn write_instincts(dir: &Path, items: &[(&str, &str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    for (id, confidence, extra) in items {
        fs::write(
            dir.join(format!("{id}.md")),
            format!(
                "---\nid: {id}\nconfidence: {confidence}\n{extra}---\n## Action\nDo {id} now.\n"
            ),
        )
        .unwrap();
    }
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_repo(base: &Path, worktrees: &[&str]) -> PathBuf {
    let main = base.join("mainrepo");
    fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["config", "user.email", "t@t.local"]);
    git(&main, &["config", "user.name", "t"]);
    fs::write(main.join("README.md"), "seed\n").unwrap();
    git(&main, &["add", "-A"]);
    git(&main, &["commit", "-q", "-m", "seed"]);
    for name in worktrees {
        let target = base.join(name).display().to_string();
        git(
            &main,
            &["worktree", "add", "-q", "-b", name, &target, "HEAD"],
        );
    }
    main
}

fn common_dir(dir: &Path) -> String {
    let out = git(dir, &["rev-parse", "--git-common-dir"]);
    let resolved = dir.join(out);
    fs::canonicalize(&resolved)
        .unwrap_or(resolved)
        .display()
        .to_string()
}

#[test]
fn runs_with_isolated_empty_home() {
    //! SessionStart exits 0 and reports session info on stderr with an empty HOME.
    let fx = Fx::new("empty");
    fx.canonical();
    fx.learned();
    let out = fx.run("", &[]);
    assert_eq!(out.code, 0);
    assert!(out.stderr.contains("[SessionStart]"));
    assert!(out.stderr.contains("Package manager"));
    assert!(!out.context().contains("Previous session summary"));
}

#[test]
fn skips_template_and_empty_session_content() {
    //! Template placeholder and empty session files are never injected.
    let fx = Fx::new("template");
    fx.learned();
    fs::write(
        fx.legacy().join("2026-02-11-abcd1234-session.tmp"),
        "## Current State\n\n[Session context goes here]\n",
    )
    .unwrap();
    fs::write(fx.canonical().join("2026-02-11-empty0000-session.tmp"), "").unwrap();
    let ctx = fx.run("", &[]).context();
    assert!(!ctx.contains("HISTORICAL REFERENCE ONLY"));
    assert!(!ctx.contains("Session context goes here"));
}

#[test]
fn injects_real_session_content_with_guard() {
    //! A matching session is wrapped in the stale-replay guard with begin and end markers.
    let fx = Fx::new("real");
    fx.learned();
    fs::write(
        fx.legacy().join("2026-02-11-efgh5678-session.tmp"),
        session_doc(
            &fx,
            "I worked on authentication refactor.",
            "# Real Session",
            None,
            None,
        ),
    )
    .unwrap();
    let out = fx.run("", &[]);
    let ctx = out.context();
    assert!(ctx.contains("HISTORICAL REFERENCE ONLY \u{2014} NOT LIVE INSTRUCTIONS."));
    assert!(ctx.contains("STALE-BY-DEFAULT"));
    assert!(ctx.contains("--- BEGIN PRIOR-SESSION SUMMARY ---"));
    assert!(ctx.contains("--- END PRIOR-SESSION SUMMARY ---"));
    assert!(ctx.contains("authentication refactor"));
    assert!(out.stderr.contains("(match: worktree)"), "{}", out.stderr);
}

#[test]
fn caps_large_context_by_default() {
    //! Injected context stays near the 8000-char default cap and carries the truncation marker.
    let fx = Fx::new("large");
    let body = format!("START_MARKER\n{}\nEND_MARKER", "A".repeat(20000));
    fs::write(
        fx.legacy().join("2026-02-11-large000-session.tmp"),
        session_doc(&fx, &body, "# Large Session", None, None),
    )
    .unwrap();
    let out = fx.run("", &[]);
    let ctx = out.context();
    assert!(ctx.chars().count() <= 8000);
    assert!(ctx.contains("START_MARKER"));
    assert!(ctx.contains("[SessionStart truncated"));
    assert!(!ctx.contains("END_MARKER"));
    assert!(out.stderr.contains("Truncated additional context from"));
}

#[test]
fn honors_max_chars_override() {
    //! ECC_SESSION_START_MAX_CHARS caps the injected context.
    let fx = Fx::new("maxchars");
    fs::write(
        fx.legacy().join("2026-02-11-max0000-session.tmp"),
        session_doc(&fx, &"B".repeat(1200), "# Sized Session", None, None),
    )
    .unwrap();
    let ctx = fx
        .run("", &[("ECC_SESSION_START_MAX_CHARS", "700")])
        .context();
    assert!(ctx.chars().count() <= 700);
    assert!(ctx.contains("[SessionStart truncated"));
}

#[test]
fn flushes_large_stdout_payload_completely() {
    //! A 512 KiB additionalContext payload reaches stdout whole and parses as JSON.
    let fx = Fx::new("flush");
    let body = format!("FLUSH_START\n{}\nFLUSH_END", "x".repeat(512 * 1024));
    fs::write(
        fx.canonical().join("2026-02-11-flush000-session.tmp"),
        session_doc(&fx, &body, "# Flush Session", None, None),
    )
    .unwrap();
    let out = fx.run("", &[("ECC_SESSION_START_MAX_CHARS", "2000000")]);
    let ctx = out.context();
    assert!(ctx.contains("FLUSH_START"));
    assert!(ctx.contains("FLUSH_END"));
    assert!(!out.stdout.ends_with('\n'));
}

#[test]
fn honors_max_injected_instincts() {
    //! ECC_MAX_INJECTED_INSTINCTS accepts only plain positive integers and defaults to 6.
    let fx = Fx::new("maxinst");
    let homunculus = fx.root.join("homunculus");
    let items: Vec<(String, &str, &str)> = (1..=8)
        .map(|i| (format!("max-instinct-{i}"), "0.9", ""))
        .collect();
    let refs: Vec<(&str, &str, &str)> =
        items.iter().map(|(a, b, c)| (a.as_str(), *b, *c)).collect();
    write_instincts(&homunculus.join("instincts").join("personal"), &refs);
    let dir = homunculus.display().to_string();
    for (value, expected) in [
        (None, 6),
        (Some("3"), 3),
        (Some("not-a-number"), 6),
        (Some("3.9"), 6),
        (Some("1e2"), 6),
    ] {
        let mut env = vec![("CLV2_HOMUNCULUS_DIR", dir.as_str())];
        if let Some(v) = value {
            env.push(("ECC_MAX_INJECTED_INSTINCTS", v));
        }
        let out = fx.run("", &env);
        assert_eq!(out.code, 0);
        assert!(
            out.stderr
                .contains(&format!("Injecting {expected} instinct(s)")),
            "{value:?}: {}",
            out.stderr
        );
    }
}

#[test]
fn honors_instinct_confidence_threshold() {
    //! ECC_INSTINCT_CONFIDENCE_THRESHOLD filters instincts and rejects non-decimal values.
    let fx = Fx::new("threshold");
    let homunculus = fx.root.join("homunculus");
    let items: Vec<(String, &str, &str)> = (1..=8)
        .map(|i| {
            (
                format!("thr-instinct-{i}"),
                if i <= 4 { "0.9" } else { "0.6" },
                "",
            )
        })
        .collect();
    let refs: Vec<(&str, &str, &str)> =
        items.iter().map(|(a, b, c)| (a.as_str(), *b, *c)).collect();
    write_instincts(&homunculus.join("instincts").join("personal"), &refs);
    let dir = homunculus.display().to_string();
    for (value, expected) in [
        (None, Some(4)),
        (Some("0.95"), None),
        (Some("0.5"), Some(6)),
        (Some("0x1"), Some(4)),
    ] {
        let mut env = vec![("CLV2_HOMUNCULUS_DIR", dir.as_str())];
        if let Some(v) = value {
            env.push(("ECC_INSTINCT_CONFIDENCE_THRESHOLD", v));
        }
        let out = fx.run("", &env);
        assert_eq!(out.code, 0);
        match expected {
            Some(n) => assert!(
                out.stderr.contains(&format!("Injecting {n} instinct(s)")),
                "{value:?}: {}",
                out.stderr
            ),
            None => assert!(
                !out.stderr.contains("instinct(s) into session context"),
                "{}",
                out.stderr
            ),
        }
    }
}

#[test]
fn ranks_stack_relevant_instincts_first() {
    //! A terraform-matching 0.75 instinct outranks an unrelated 0.9 one unless ranking is off.
    let fx = Fx::new("relevance");
    let homunculus = fx.root.join("homunculus");
    let dir = homunculus.join("instincts").join("personal");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("terraform-first.md"),
        "---\nid: terraform-first\nconfidence: 0.75\ndomain: terraform\n---\n## Action\nRun terraform plan before every apply.\n",
    )
    .unwrap();
    fs::write(
        dir.join("unrelated-high.md"),
        "---\nid: unrelated-high\nconfidence: 0.9\ndomain: python\n---\n## Action\nPin Python dependencies in requirements.txt.\n",
    )
    .unwrap();
    fs::write(
        fx.project().join("main.tf"),
        "resource \"null_resource\" \"x\" {}\n",
    )
    .unwrap();
    let homunculus = homunculus.display().to_string();
    let project = fx.project().display().to_string();
    for (ranking, tf_first) in [("on", true), ("off", false)] {
        let ctx = fx
            .run(
                "",
                &[
                    ("CLV2_HOMUNCULUS_DIR", &homunculus),
                    ("CLAUDE_PROJECT_DIR", &project),
                    ("ECC_INSTINCT_RELEVANCE_RANKING", ranking),
                    ("ECC_INSTINCT_CONFIDENCE_THRESHOLD", "0.7"),
                    ("ECC_MAX_INJECTED_INSTINCTS", "6"),
                ],
            )
            .context();
        let tf = ctx
            .find("Run terraform plan before every apply.")
            .expect(&ctx);
        let py = ctx
            .find("Pin Python dependencies in requirements.txt.")
            .expect(&ctx);
        assert_eq!(tf < py, tf_first, "{ctx}");
        assert!(
            ctx.contains("- [global 75%] Run terraform plan before every apply."),
            "{ctx}"
        );
    }
}

#[test]
fn selects_framework_alias_instincts_at_injection_limit() {
    //! Next.js, C# and Go domain aliases match the detected stack when only one instinct fits.
    for (marker, content, domain) in [
        ("next.config.js", "module.exports = {};", "Next.js"),
        ("app.csproj", "<Project />", "C#"),
        ("go.mod", "module example.com/app", "Go"),
    ] {
        let fx = Fx::new("alias-stack");
        let homunculus = fx.root.join("homunculus");
        let dir = homunculus.join("instincts").join("personal");
        fs::create_dir_all(&dir).unwrap();
        fs::write(fx.project().join(marker), content).unwrap();
        fs::write(
            dir.join("relevant.md"),
            format!("---\nid: relevant\nconfidence: 0.75\ndomain: \"{domain}\"\n---\n## Action\nRELEVANT_STACK_GUIDANCE\n"),
        )
        .unwrap();
        fs::write(
            dir.join("unrelated.md"),
            "---\nid: unrelated\nconfidence: 0.9\ndomain: terraform\n---\n## Action\nUNRELATED_STACK_GUIDANCE\n",
        )
        .unwrap();
        let homunculus = homunculus.display().to_string();
        let project = fx.project().display().to_string();
        let agent = fx.root.join("agent-data").display().to_string();
        for (ranking, expected, excluded) in [
            ("on", "RELEVANT_STACK_GUIDANCE", "UNRELATED_STACK_GUIDANCE"),
            ("off", "UNRELATED_STACK_GUIDANCE", "RELEVANT_STACK_GUIDANCE"),
        ] {
            let ctx = fx
                .run(
                    "{}",
                    &[
                        ("ECC_AGENT_DATA_HOME", &agent),
                        ("CLV2_HOMUNCULUS_DIR", &homunculus),
                        ("CLAUDE_PROJECT_DIR", &project),
                        ("ECC_SESSION_START_CONTEXT", "on"),
                        ("ECC_SESSION_START_MAX_CHARS", "10000"),
                        ("ECC_INSTINCT_RELEVANCE_RANKING", ranking),
                        ("ECC_INSTINCT_CONFIDENCE_THRESHOLD", "0.7"),
                        ("ECC_MAX_INJECTED_INSTINCTS", "1"),
                    ],
                )
                .context();
            assert!(ctx.contains(expected), "{domain} {ranking}: {ctx}");
            assert!(!ctx.contains(excluded), "{domain} {ranking}: {ctx}");
        }
    }
}

#[test]
fn disables_additional_context_when_requested() {
    //! ECC_SESSION_START_CONTEXT=off emits an empty additionalContext and logs it.
    let fx = Fx::new("disabled");
    fs::write(
        fx.legacy().join("2026-02-11-disabled-session.tmp"),
        "# Disabled Session\n\nDO_NOT_INJECT_THIS\n",
    )
    .unwrap();
    let out = fx.run("", &[("ECC_SESSION_START_CONTEXT", "off")]);
    assert_eq!(out.context(), "");
    assert!(out.stderr.contains("Additional context injection disabled"));
}

#[test]
fn prefers_canonical_session_data_over_legacy_duplicate() {
    //! Equal-mtime duplicates resolve to the canonical session-data copy.
    let fx = Fx::new("canonical");
    let name = "2026-02-11-dupe1234-session.tmp";
    let canonical = fx.canonical().join(name);
    let legacy = fx.legacy().join(name);
    fs::write(
        &canonical,
        session_doc(
            &fx,
            "Use the canonical session-data copy.",
            "# Canonical Session",
            None,
            None,
        ),
    )
    .unwrap();
    fs::write(
        &legacy,
        session_doc(
            &fx,
            "Do not prefer the legacy duplicate.",
            "# Legacy Session",
            None,
            None,
        ),
    )
    .unwrap();
    let time = SystemTime::now() - Duration::from_secs(60);
    for path in [&canonical, &legacy] {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }
    let ctx = fx.run("", &[]).context();
    assert!(ctx.contains("canonical session-data copy"));
    assert!(!ctx.contains("legacy duplicate"));
}

#[test]
fn strips_ansi_escape_codes() {
    //! ANSI escape sequences are removed from injected session content.
    let fx = Fx::new("ansi");
    fs::write(
        fx.legacy().join("2026-02-11-winansi00-session.tmp"),
        session_doc(
            &fx,
            "I worked on \x1b[1;36mWindows terminal handling\x1b[0m.\x1b[K",
            "\x1b[H\x1b[2J\x1b[3J# Real Session",
            None,
            None,
        ),
    )
    .unwrap();
    let ctx = fx.run("", &[]).context();
    assert!(ctx.contains("HISTORICAL REFERENCE ONLY"));
    assert!(ctx.contains("Windows terminal handling"));
    assert!(!ctx.contains("\x1b["));
}

#[test]
fn skips_prior_summary_for_non_startup_modes() {
    //! Desktop and CLI resume or clear payloads skip the prior session summary.
    let fx = Fx::new("modes");
    fs::write(
        fx.canonical().join("2026-02-11-resume00-session.tmp"),
        session_doc(
            &fx,
            "RESUME_CONTEXT_SHOULD_NOT_BE_INJECTED",
            "# Session",
            None,
            None,
        ),
    )
    .unwrap();
    for (input, mode) in [
        (r#"{"hookName":"SessionStart:resume"}"#, "resume"),
        (
            r#"{"hook_event_name":"SessionStart","source":"resume"}"#,
            "resume",
        ),
        (r#"{"hookName":"SessionStart:clear"}"#, "clear"),
        (
            r#"{"hook_event_name":"SessionStart","source":"clear"}"#,
            "clear",
        ),
    ] {
        let out = fx.run(input, &[]);
        let ctx = out.context();
        assert!(!ctx.contains("HISTORICAL REFERENCE ONLY"), "{input}");
        assert!(
            !ctx.contains("RESUME_CONTEXT_SHOULD_NOT_BE_INJECTED"),
            "{input}"
        );
        assert!(
            out.stderr
                .contains(&format!("non-startup SessionStart mode: {mode}")),
            "{input}: {}",
            out.stderr
        );
    }
}

#[test]
fn logs_only_length_of_malformed_stdin() {
    //! Malformed stdin skips the summary and logs its length without its content.
    let fx = Fx::new("invalid");
    fs::write(
        fx.canonical().join("2026-02-11-invalid-session.tmp"),
        session_doc(
            &fx,
            "INVALID_STDIN_CONTEXT_SHOULD_NOT_BE_INJECTED",
            "# Session",
            None,
            None,
        ),
    )
    .unwrap();
    let payload =
        r#"{"hookName":"SessionStart:resume","secret":"SENSITIVE_STDIN_SHOULD_NOT_BE_LOGGED""#;
    let out = fx.run(payload, &[]);
    let ctx = out.context();
    assert!(!ctx.contains("INVALID_STDIN_CONTEXT_SHOULD_NOT_BE_INJECTED"));
    assert!(out.stderr.contains("Invalid stdin payload"));
    assert!(out.stderr.contains(&format!("Length: {}", payload.len())));
    assert!(!out.stderr.contains("SENSITIVE_STDIN_SHOULD_NOT_BE_LOGGED"));
}

#[test]
fn does_not_inject_unrelated_or_other_worktree_sessions() {
    //! Sessions from another project or another explicit worktree of the same project are not injected.
    let fx = Fx::new("cross");
    let other = fx.root.join("different-project").display().to_string();
    fs::write(
        fx.canonical().join("2026-02-11-crossproj-session.tmp"),
        session_doc_for(
            "different-project",
            "CROSS_PROJECT_CONTEXT",
            "# Session",
            Some(&other),
            None,
            &fx.project(),
        ),
    )
    .unwrap();
    let wt = fx
        .root
        .join("same-project-different-worktree")
        .display()
        .to_string();
    fs::write(
        fx.canonical().join("2026-02-11-crosswt-session.tmp"),
        session_doc(&fx, "CROSS_WORKTREE_CONTEXT", "# Session", Some(&wt), None),
    )
    .unwrap();
    let out = fx.run("", &[]);
    let ctx = out.context();
    assert!(!ctx.contains("CROSS_PROJECT_CONTEXT"));
    assert!(!ctx.contains("CROSS_WORKTREE_CONTEXT"));
    assert!(
        out.stderr
            .contains("No worktree/project session match found"),
        "{}",
        out.stderr
    );
}

#[test]
fn allows_project_fallback_for_legacy_sessions() {
    //! Sessions without worktree metadata fall back to a project-name match.
    let fx = Fx::new("projonly");
    fs::write(
        fx.canonical().join("2026-02-11-projectonly-session.tmp"),
        session_doc(
            &fx,
            "PROJECT_ONLY_CONTEXT_SHOULD_BE_INJECTED",
            "# Session",
            Some(""),
            None,
        ),
    )
    .unwrap();
    let out = fx.run("", &[]);
    assert!(out
        .context()
        .contains("PROJECT_ONLY_CONTEXT_SHOULD_BE_INJECTED"));
    assert!(out.stderr.contains("(match: project)"), "{}", out.stderr);
}

#[test]
fn injects_same_repository_session_from_other_worktree() {
    //! A session recorded in another worktree of the same repository matches by repo identity.
    let fx = Fx::new("samerepo");
    init_repo(&fx.root, &["wt-a", "wt-b"]);
    let wt_a = fx.root.join("wt-a").display().to_string();
    fs::write(
        fx.canonical().join("2026-02-11-samerepo-session.tmp"),
        session_doc_for(
            "wt-a",
            "SAME_REPO_WORKTREE_CONTEXT",
            "# Session",
            Some(&wt_a),
            None,
            &fx.project(),
        ),
    )
    .unwrap();
    let out = fx.run_in(&fx.root.join("wt-b"), "", &[]);
    assert!(out.context().contains("SAME_REPO_WORKTREE_CONTEXT"));
    assert!(out.stderr.contains("(match: repo)"), "{}", out.stderr);
}

#[test]
fn matches_recorded_repo_identity_when_worktree_is_gone() {
    //! The recorded common git dir matches even when the recorded worktree path no longer exists.
    let fx = Fx::new("repofield");
    let main = init_repo(&fx.root, &["wt-b"]);
    let removed = fx.root.join("wt-removed").display().to_string();
    fs::write(
        fx.canonical().join("2026-02-11-repofield-session.tmp"),
        session_doc_for(
            "wt-removed",
            "REPO_FIELD_SESSION_CONTEXT",
            "# Session",
            Some(&removed),
            Some(&common_dir(&main)),
            &fx.project(),
        ),
    )
    .unwrap();
    let out = fx.run_in(&fx.root.join("wt-b"), "", &[]);
    assert!(out.context().contains("REPO_FIELD_SESSION_CONTEXT"));
    assert!(out.stderr.contains("(match: repo)"), "{}", out.stderr);
}

#[test]
fn never_injects_session_from_unrelated_repository() {
    //! A session recorded for a different repository is never injected.
    let fx = Fx::new("unrelated");
    let x = fx.root.join("x");
    let y = fx.root.join("y");
    fs::create_dir_all(&x).unwrap();
    fs::create_dir_all(&y).unwrap();
    let main_x = init_repo(&x, &["wt-x"]);
    init_repo(&y, &["wt-y"]);
    let wt_x = x.join("wt-x").display().to_string();
    fs::write(
        fx.canonical().join("2026-02-11-unrelated-session.tmp"),
        session_doc_for(
            "wt-x",
            "UNRELATED_REPO_CONTEXT",
            "# Session",
            Some(&wt_x),
            Some(&common_dir(&main_x)),
            &fx.project(),
        ),
    )
    .unwrap();
    let out = fx.run_in(&y.join("wt-y"), "", &[]);
    assert!(!out.context().contains("UNRELATED_REPO_CONTEXT"));
    assert!(
        out.stderr
            .contains("No worktree/project session match found"),
        "{}",
        out.stderr
    );
}

#[test]
fn reports_and_injects_learned_skills() {
    //! Learned skills are counted on stderr and summarized into additionalContext.
    let fx = Fx::new("learned");
    let learned = fx.learned();
    fs::write(
        learned.join("testing-patterns.md"),
        "# Testing Patterns\n\n## When to Use\nUse for recurring flaky integration tests that need deterministic setup checks.\n\n## Solution\nVerify service readiness before running the test body.",
    )
    .unwrap();
    fs::create_dir_all(learned.join("debugging-pattern")).unwrap();
    fs::write(
        learned.join("debugging-pattern").join("SKILL.md"),
        "# Debugging Pattern\n\n## Trigger\nUse when a CLI tool silently exits without a result payload.",
    )
    .unwrap();
    let out = fx.run("", &[]);
    let ctx = out.context();
    assert!(out.stderr.contains("2 learned skill(s)"), "{}", out.stderr);
    assert!(ctx.contains("Available learned skills"));
    assert!(ctx.contains(
        "- testing-patterns (Testing Patterns): Use for recurring flaky integration tests"
    ));
    assert!(ctx.contains("debugging-pattern"));
    assert!(ctx.contains("CLI tool silently exits"));
}

#[test]
fn reports_session_aliases() {
    //! Readable aliases are listed on stderr and the alias file is left unchanged.
    let fx = Fx::new("aliases");
    fs::create_dir_all(fx.data()).unwrap();
    let alias_path = fx.data().join("session-aliases.json");
    let bytes = r#"{"version":"1.0","aliases":{"my-feature":{"sessionPath":"/sessions/feat","createdAt":"2026-11-01T00:00:00.000Z","updatedAt":"2026-11-02T00:00:00.000Z","title":null},"bug-fix":{"sessionPath":"/sessions/fix","createdAt":"2026-11-03T00:00:00.000Z","title":null}}}"#;
    fs::write(&alias_path, bytes).unwrap();
    let out = fx.run("", &[]);
    assert_eq!(out.code, 0);
    assert!(
        out.stderr
            .contains("[SessionStart] 2 session alias(es) available: bug-fix, my-feature"),
        "{}",
        out.stderr
    );
    assert!(out
        .stderr
        .contains("Use /sessions load <alias> to continue a previous session"));
    assert_eq!(fs::read_to_string(&alias_path).unwrap(), bytes);
}

#[test]
fn unreadable_aliases_keep_startup_context() {
    //! An unreadable alias file is reported while history, learned skills and project type still inject.
    let fx = Fx::new("alias-denied");
    fs::write(
        fx.project().join("package.json"),
        r#"{"name":"startup-fixture","dependencies":{"react":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        fx.canonical().join("2026-02-11-startup-session.tmp"),
        format!(
            "# Prior session\n**Worktree:** {}\n\nstartup-history-sentinel\n",
            fx.project().display()
        ),
    )
    .unwrap();
    fs::write(
        fx.learned().join("startup-skill.md"),
        "# Startup skill\n\n## When to Use\nstartup-learned-sentinel\n",
    )
    .unwrap();
    let alias_path = fx.data().join("session-aliases.json");
    fs::write(
        &alias_path,
        r#"{"version":"1.0","aliases":{"kept":{"sessionPath":"x"}}}"#,
    )
    .unwrap();
    let readable = fx.run(
        r#"{"hook_event_name":"SessionStart","source":"startup"}"#,
        &[],
    );
    assert!(
        readable
            .stderr
            .contains("session alias(es) available: kept"),
        "{}",
        readable.stderr
    );
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&alias_path, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&alias_path).is_ok() {
        return;
    }
    let out = fx.run(
        r#"{"hook_event_name":"SessionStart","source":"startup"}"#,
        &[],
    );
    fs::set_permissions(&alias_path, fs::Permissions::from_mode(0o644)).unwrap();
    let ctx = out.context();
    assert!(ctx.contains("startup-history-sentinel"));
    assert!(ctx.contains("HISTORICAL REFERENCE ONLY"));
    assert!(ctx.contains("startup-learned-sentinel"));
    assert!(ctx.contains("Project type: {\"languages\":[\"javascript\"],\"frameworks\":[\"react\"],\"primary\":\"react\""), "{ctx}");
    assert!(
        out.stderr.contains("Session aliases unavailable"),
        "{}",
        out.stderr
    );
    assert!(out.stderr.contains("Package manager: npm (default)"));
    assert!(out.stderr.contains("No package manager preference found"));
}

#[test]
fn shows_selection_prompt_for_default_package_manager() {
    //! With no preference source the package manager prompt is printed to stderr.
    let fx = Fx::new("pm-default");
    let out = fx.run("", &[]);
    assert_eq!(out.code, 0);
    assert!(out
        .stderr
        .contains("[SessionStart] No package manager preference found."));
    assert!(out.stderr.contains("[PackageManager] No package manager preference detected.\nSupported package managers: npm, pnpm, yarn, bun\n"));
}

#[test]
fn detects_package_manager_sources() {
    //! Package manager detection follows env, project config, package.json, lock file, global config order.
    let fx = Fx::new("pm-sources");
    let out = fx.run("", &[("CLAUDE_PACKAGE_MANAGER", "bun")]);
    assert!(
        out.stderr
            .contains("[SessionStart] Package manager: bun (environment)"),
        "{}",
        out.stderr
    );
    fs::write(fx.project().join("yarn.lock"), "").unwrap();
    assert!(fx
        .run("", &[])
        .stderr
        .contains("Package manager: yarn (lock-file)"));
    fs::write(
        fx.project().join("package.json"),
        r#"{"packageManager":"pnpm@8.6.0"}"#,
    )
    .unwrap();
    assert!(fx
        .run("", &[])
        .stderr
        .contains("Package manager: pnpm (package.json)"));
    fs::create_dir_all(fx.project().join(".claude")).unwrap();
    fs::write(
        fx.project().join(".claude").join("package-manager.json"),
        r#"{"packageManager":"npm"}"#,
    )
    .unwrap();
    assert!(fx
        .run("", &[])
        .stderr
        .contains("Package manager: npm (project-config)"));
    let fx = Fx::new("pm-global");
    fs::create_dir_all(fx.data()).unwrap();
    fs::write(
        fx.data().join("package-manager.json"),
        r#"{"packageManager":"yarn"}"#,
    )
    .unwrap();
    assert!(fx
        .run("", &[])
        .stderr
        .contains("Package manager: yarn (global-config)"));
}

#[test]
fn excludes_sessions_older_than_seven_days() {
    //! A 6.9-day-old session is injected and an 8-day-old one is excluded.
    let fx = Fx::new("sevenday");
    let recent = fx.canonical().join("2026-02-06-recent69-session.tmp");
    fs::write(
        &recent,
        session_doc(&fx, "RECENT CONTENT HERE", "# Recent Session", None, None),
    )
    .unwrap();
    set_age(&recent, DAY * 69 / 10);
    let old = fx.canonical().join("2026-02-05-old8day-session.tmp");
    fs::write(
        &old,
        session_doc(
            &fx,
            "OLD CONTENT SHOULD NOT APPEAR",
            "# Old Session",
            None,
            None,
        ),
    )
    .unwrap();
    set_age(&old, DAY * 8);
    let out = fx.run("", &[]);
    assert!(
        out.stderr.contains("Found 1 recent session(s)"),
        "{}",
        out.stderr
    );
    let ctx = out.context();
    assert!(ctx.contains("RECENT CONTENT HERE"));
    assert!(!ctx.contains("OLD CONTENT SHOULD NOT APPEAR"));
}

#[test]
fn injects_newest_of_multiple_sessions() {
    //! The newest matching session is injected when several recent ones exist.
    let fx = Fx::new("newest");
    let older = fx.canonical().join("2026-02-11-olderabc-session.tmp");
    fs::write(
        &older,
        session_doc(&fx, "OLDER_CONTEXT_MARKER", "# Older Session", None, None),
    )
    .unwrap();
    set_age(&older, DAY * 2);
    let newer = fx.canonical().join("2026-02-12-newerdef-session.tmp");
    fs::write(
        &newer,
        session_doc(&fx, "NEWER_CONTEXT_MARKER", "# Newer Session", None, None),
    )
    .unwrap();
    set_age(&newer, DAY);
    let out = fx.run("", &[]);
    assert!(out.stderr.contains("2 recent session"), "{}", out.stderr);
    let ctx = out.context();
    assert!(ctx.contains("NEWER_CONTEXT_MARKER"));
    assert!(!ctx.contains("OLDER_CONTEXT_MARKER"));
}

#[test]
fn prunes_sessions_by_retention_setting() {
    //! Sessions beyond ECC_SESSION_RETENTION_DAYS are pruned; 0 and off disable pruning; garbage uses 30.
    let fx = Fx::new("prune");
    let keep = fx.canonical().join("2026-02-10-keepme-session.tmp");
    fs::write(&keep, "# Recent Session\n\nKEEP ME").unwrap();
    set_age(&keep, DAY * 5);
    let expired = fx.canonical().join("2026-01-01-pruneme-session.tmp");
    fs::write(&expired, "# Expired Session\n\nDELETE ME").unwrap();
    set_age(&expired, DAY * 31);
    let out = fx.run("", &[("ECC_SESSION_RETENTION_DAYS", "30")]);
    assert!(!expired.exists());
    assert!(keep.exists());
    assert!(
        out.stderr
            .contains("Pruned 1 expired session(s) older than 30 day(s)"),
        "{}",
        out.stderr
    );

    for value in ["0", "off"] {
        let fx = Fx::new("prune-off");
        let old = fx.canonical().join("2026-01-01-keepme-session.tmp");
        fs::write(&old, "# Old Session\n\nSHOULD STILL EXIST").unwrap();
        set_age(&old, DAY * 90);
        let out = fx.run("", &[("ECC_SESSION_RETENTION_DAYS", value)]);
        assert!(old.exists());
        assert!(out
            .stderr
            .contains("Pruning disabled via ECC_SESSION_RETENTION_DAYS"));
        assert!(!out.stderr.contains("Pruned"));
    }

    let fx = Fx::new("prune-garbage");
    let old = fx.canonical().join("2026-01-01-pruneme-session.tmp");
    fs::write(&old, "# Old Session\n\nDELETE ME").unwrap();
    set_age(&old, DAY * 40);
    let out = fx.run("", &[("ECC_SESSION_RETENTION_DAYS", "bogus-value")]);
    assert!(!old.exists());
    assert!(out.stderr.contains("Pruned 1 expired session"));
    assert!(!out.stderr.contains("Pruning disabled"));
}

#[test]
fn does_not_inject_unreadable_session_file() {
    //! An unreadable session file is skipped without failing the hook.
    let fx = Fx::new("unreadable");
    let file = fx.canonical().join("1700000000000-session.tmp");
    fs::write(&file, "# Sensitive session content that should NOT appear").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    let out = fx.run("", &[]);
    let _ = fs::set_permissions(&file, fs::Permissions::from_mode(0o644));
    assert!(!out.context().contains("Sensitive session content"));
}

#[test]
fn exits_zero_when_sessions_path_is_a_file() {
    //! A file at the session-data path does not block startup and the hook still exits 0.
    let fx = Fx::new("blocked");
    fs::create_dir_all(fx.data()).unwrap();
    fs::write(fx.data().join("session-data"), "blocked").unwrap();
    let out = fx.run("", &[]);
    assert_eq!(out.code, 0);
    assert!(!out.context().contains("HISTORICAL REFERENCE ONLY"));
}

#[test]
fn exits_zero_with_error_when_home_is_not_a_directory() {
    //! HOME pointing at /dev/null logs [SessionStart] Error: and exits 0.
    let fx = Fx::new("devnull");
    let out = fx.run_in(
        &fx.project(),
        "",
        &[("HOME", "/dev/null"), ("USERPROFILE", "/dev/null")],
    );
    assert_eq!(out.code, 0);
    assert!(
        out.stderr.contains("[SessionStart] Error:"),
        "{}",
        out.stderr
    );
}

fn observer_fixture(tag: &str) -> (Fx, PathBuf, Vec<(String, String)>) {
    let fx = Fx::new(tag);
    let store = fx.root.join("homunculus");
    let observer_dir = store.join("projects").join("fixture-project");
    fs::create_dir_all(&observer_dir).unwrap();
    fs::write(
        store.join("projects.json"),
        serde_json::json!({"fixture": {"id": "fixture-project", "root": fx.project()}}).to_string(),
    )
    .unwrap();
    let env = vec![
        (
            "ECC_AGENT_DATA_HOME".to_string(),
            fx.root.join("agent-data").display().to_string(),
        ),
        (
            "CLAUDE_CONFIG_DIR".to_string(),
            fx.root.join("claude-config").display().to_string(),
        ),
        (
            "CLV2_HOMUNCULUS_DIR".to_string(),
            store.display().to_string(),
        ),
        (
            "XDG_DATA_HOME".to_string(),
            fx.root.join("xdg").display().to_string(),
        ),
        (
            "CLAUDE_PROJECT_DIR".to_string(),
            fx.project().display().to_string(),
        ),
        ("CLAUDE_PACKAGE_MANAGER".to_string(), "npm".to_string()),
        ("ECC_SESSION_START_CONTEXT".to_string(), "off".to_string()),
    ];
    (fx, observer_dir.join(".observer-sessions"), env)
}

fn run_observer(fx: &Fx, env: &[(String, String)], extra: &[(&str, &str)], input: &str) -> Out {
    let mut all: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    all.extend_from_slice(extra);
    let out = fx.run(input, &all);
    let payload: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(
        payload,
        serde_json::json!({"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": ""}})
    );
    assert!(
        !out.stderr.contains("[SessionStart] Error:"),
        "{}",
        out.stderr
    );
    out
}

#[test]
fn creates_observer_leases_from_stdin_session_ids() {
    //! Each stdin session_id gets its own lease with sessionId, hook and projectRoot.
    let (fx, leases, env) = observer_fixture("lease");
    for id in ["payload-one", "payload-two"] {
        let input = format!(
            r#"{{"session_id":"{id}","hook_event_name":"SessionStart","source":"startup"}}"#
        );
        let out = run_observer(&fx, &env, &[], &input);
        assert!(out
            .stderr
            .contains(&format!("Registered observer lease for {id}")));
        let text = fs::read_to_string(leases.join(format!("{id}.json"))).unwrap();
        assert!(text.ends_with("}\n"));
        assert!(text.starts_with("{\n  \"sessionId\": "));
        let lease: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(lease["sessionId"], id);
        assert_eq!(lease["hook"], "SessionStart");
        assert_eq!(lease["projectRoot"], fx.project().display().to_string());
        assert_eq!(lease["cwd"], fx.project().display().to_string());
        assert!(lease["pid"].is_u64());
        assert!(lease["updatedAt"].as_str().unwrap().ends_with('Z'));
    }
    assert_eq!(fs::read_dir(&leases).unwrap().count(), 2);
}

#[test]
fn falls_back_to_env_session_id_for_malformed_stdin() {
    //! Malformed stdin uses ECC_SESSION_ID or CLAUDE_SESSION_ID for the lease.
    for key in ["ECC_SESSION_ID", "CLAUDE_SESSION_ID"] {
        let (fx, leases, env) = observer_fixture("envid");
        run_observer(&fx, &env, &[(key, "env-session")], "{malformed payload\n");
        assert!(leases.join("env-session.json").exists(), "{key}");
    }
}

#[test]
fn payload_session_id_overrides_environment() {
    //! The stdin session_id wins over ECC_SESSION_ID and CLAUDE_SESSION_ID.
    let (fx, leases, env) = observer_fixture("override");
    run_observer(
        &fx,
        &env,
        &[
            ("ECC_SESSION_ID", "ecc-session"),
            ("CLAUDE_SESSION_ID", "claude-session"),
        ],
        r#"{"session_id":"payload-session","hook_event_name":"SessionStart","source":"startup"}"#,
    );
    assert!(leases.join("payload-session.json").exists());
    assert!(!leases.join("ecc-session.json").exists());
    assert!(!leases.join("claude-session.json").exists());
}

#[test]
fn sanitizes_lease_filenames() {
    //! Path characters collapse to dashes and Windows reserved names get a hash suffix.
    for (id, pattern) in [
        (r"../session\alpha:*?", r"^session-alpha\.json$"),
        ("CON", r"^CON-[a-f0-9]{6}\.json$"),
    ] {
        let (fx, leases, env) = observer_fixture("sanitize");
        let input = serde_json::json!({"session_id": id, "hook_event_name": "SessionStart", "source": "startup"}).to_string();
        run_observer(&fx, &env, &[], &input);
        let entries: Vec<String> = fs::read_dir(&leases)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries.len(), 1);
        assert!(
            regex::Regex::new(pattern).unwrap().is_match(&entries[0]),
            "{entries:?}"
        );
    }
}

#[test]
fn null_json_without_session_ids_writes_no_lease() {
    //! A null payload with no session IDs logs the skip and creates no lease directory.
    let (fx, leases, env) = observer_fixture("null");
    let out = run_observer(&fx, &env, &[], "null\n");
    assert!(!leases.exists());
    assert!(out
        .stderr
        .contains("No session ID available; skipping observer lease registration"));
}
