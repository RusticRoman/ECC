use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ecc_hook::dispatch::run_native;
use ecc_hook::input::{read_bounded, resolve_max_stdin, HookContext, Input, DEFAULT_MAX_STDIN};
use ecc_hook::output::is_raw_passthrough;
use ecc_hook::registry::{self, Launch};
use ecc_hook::watchdog::{resolve_deadline, DEFAULT_HARD_DEADLINE_MS};
use ecc_hook::{Env, HookCtx, HookResult};
use serde_json::json;

const DOC: &str = "pre:write:doc-file-warning";
const EDIT_GATE: &str = "pre:edit-write:gateguard-fact-force";
const GATEGUARD: [(&str, &str); 2] = [
    (EDIT_GATE, "Edit"),
    ("pre:powershell:gateguard-fact-force", "PowerShell"),
];

type Case = (
    &'static str,
    Option<&'static str>,
    &'static [(&'static str, &'static str)],
    bool,
);

static RUNS: AtomicUsize = AtomicUsize::new(0);

struct Run {
    status: i32,
    stdout: String,
    stderr: String,
}

struct Home(PathBuf);

impl Home {
    fn new() -> Home {
        let dir = std::env::temp_dir().join(format!(
            "ecc-plumbing-{}-{}",
            std::process::id(),
            RUNS.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn spawn(args: &[&str], home: &Home, extra: &[(&str, &str)]) -> Child {
    let root = repo_root();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ecc-hook"));
    command
        .args(args)
        .current_dir(&home.0)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &home.0)
        .env("USERPROFILE", &home.0)
        .env("CLAUDE_PLUGIN_ROOT", &root)
        .env("ECC_PLUGIN_ROOT", &root)
        .env("ECC_HOOK_CONFIG", home.0.join("no-such-hook-config.json"))
        .env("ECC_AGENT_DATA_HOME", home.0.join("data"))
        .env("GATEGUARD_STATE_DIR", home.0.join("gateguard"))
        .env("ECC_HOOK_PROFILE", "standard")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in extra {
        command.env(key, value);
    }
    command.spawn().unwrap()
}

fn run_args(args: &[&str], input: &[u8], extra: &[(&str, &str)]) -> Run {
    let home = Home::new();
    let mut child = spawn(args, &home, extra);
    let mut stdin = child.stdin.take().unwrap();
    let payload = input.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&payload);
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    Run {
        status: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn run(id: &str, input: &[u8], extra: &[(&str, &str)]) -> Run {
    run_args(&[id], input, extra)
}

fn write_payload(file_path: &str, content: &str) -> Vec<u8> {
    json!({ "tool_name": "Write", "tool_input": { "file_path": file_path, "content": content } })
        .to_string()
        .into_bytes()
}

fn oversized(tool_name: &str, max: usize) -> Vec<u8> {
    let tool_input = if tool_name == "Edit" {
        json!({ "file_path": "/tmp/a.py", "old_string": "a", "new_string": "b" })
    } else {
        json!({ "command": "git reset --hard" })
    };
    json!({
        "session_id": "trunc",
        "tool_name": tool_name,
        "tool_input": tool_input,
        "pad": "p".repeat(max + 2048),
    })
    .to_string()
    .into_bytes()
}

fn env_of(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn hook_gate_matches_check_hook_enabled_table() {
    //! The profile and disable gate gives the expected answer for ids, profiles and env.
    let cases: [Case; 9] = [
        ("", None, &[], true),
        ("my-hook", None, &[], true),
        ("my-hook", Some("standard,strict"), &[], true),
        ("my-hook", Some("strict"), &[], false),
        ("my-hook", Some("minimal"), &[], false),
        ("my-hook", None, &[("ECC_DISABLED_HOOKS", "my-hook")], false),
        (
            "my-hook",
            None,
            &[("ECC_DISABLED_HOOKS", "other-hook")],
            true,
        ),
        (
            "my-hook",
            Some("strict"),
            &[("ECC_HOOK_PROFILE", "strict")],
            true,
        ),
        (
            "my-hook",
            Some("minimal"),
            &[("ECC_HOOK_PROFILE", "minimal")],
            true,
        ),
    ];
    for (id, profiles, pairs, expected) in cases {
        let env = env_of(pairs);
        assert_eq!(
            ecc_hook::flags::is_hook_enabled(id, profiles, &env),
            expected,
            "{id} {profiles:?} {pairs:?}"
        );
    }
}

#[test]
fn disabled_hook_paths_stay_silent() {
    //! A hook off by id, profile or plugin option runs nothing and echoes nothing, also for a 256 KB payload.
    let warn = write_payload("/tmp/NOTES.md", "x");
    let enabled = run(DOC, &warn, &[]);
    assert_eq!(enabled.status, 0, "{}", enabled.stderr);
    assert!(
        enabled.stdout.contains("Ad-hoc documentation"),
        "{}",
        enabled.stdout
    );
    let medium = write_payload("/tmp/NOTES.md", &"z".repeat(256 * 1024));
    for extra in [
        ("ECC_DISABLED_HOOKS", DOC),
        ("ECC_HOOK_PROFILE", "minimal"),
        ("CLAUDE_PLUGIN_OPTION_HOOKS_ENABLED", "false"),
    ] {
        for input in [&warn, &medium] {
            let result = run(DOC, input, &[extra]);
            assert_eq!(result.status, 0, "{extra:?}: {}", result.stderr);
            assert_eq!(result.stdout, "", "{extra:?}");
        }
    }
}

#[test]
fn missing_or_unknown_hook_id_emits_empty_stdout() {
    //! Without a known hook id the binary exits 0 and never echoes the payload, even over the cap.
    let big = oversized("Bash", DEFAULT_MAX_STDIN);
    let small = write_payload("/tmp/edge.md", &"y".repeat(DEFAULT_MAX_STDIN - 1024));
    for args in [&[][..], &["no:such-hook"][..]] {
        for input in [&big, &small] {
            let result = run_args(args, input, &[]);
            assert_eq!(result.status, 0, "{args:?}: {}", result.stderr);
            assert_eq!(result.stdout, "", "{args:?}");
        }
    }
}

#[test]
fn normal_sized_silent_hook_does_not_echo() {
    //! A hook with nothing to say on a normal payload exits 0 with empty stdout.
    let result = run(DOC, &write_payload("/tmp/small.js", "const x = 1;\n"), &[]);
    assert_eq!(result.status, 0, "{}", result.stderr);
    assert_eq!(result.stdout, "");
}

#[test]
fn oversized_payload_suppresses_raw_passthrough() {
    //! Over the cap an enabled or disabled fail-open hook exits 0, stdout stays empty and the cap is logged.
    let payload = write_payload("/tmp/big.md", &"x".repeat(DEFAULT_MAX_STDIN + 64 * 1024));
    let result = run(DOC, &payload, &[]);
    assert_eq!(result.status, 0, "{}", result.stderr);
    assert_eq!(result.stdout, "");
    assert!(
        result.stderr.contains(&format!(
            "stdin exceeded {DEFAULT_MAX_STDIN} bytes for {DOC}"
        )),
        "{}",
        result.stderr
    );
    assert!(
        result.stderr.contains("suppressing raw passthrough"),
        "{}",
        result.stderr
    );
    let disabled = run(DOC, &payload, &[("ECC_DISABLED_HOOKS", DOC)]);
    assert_eq!(disabled.status, 0, "{}", disabled.stderr);
    assert_eq!(disabled.stdout, "");
}

#[test]
fn gateguard_fails_closed_on_truncated_input() {
    //! Each GateGuard id blocks truncated input with exit 2 and no stdout, at the default and a 64 byte cap (#3762).
    let max = DEFAULT_MAX_STDIN.to_string();
    for (id, tool) in GATEGUARD {
        let result = run(
            id,
            &oversized(tool, DEFAULT_MAX_STDIN),
            &[("ECC_HOOK_INPUT_MAX_BYTES", &max)],
        );
        assert_eq!(result.status, 2, "{id}: {}", result.stderr);
        assert_eq!(result.stdout, "", "{id}");
        assert!(
            result.stderr.contains("could not safely inspect"),
            "{id}: {}",
            result.stderr
        );

        let small = run(
            id,
            &oversized(tool, 256),
            &[("ECC_HOOK_INPUT_MAX_BYTES", "64")],
        );
        assert_eq!(small.status, 2, "{id}: {}", small.stderr);
        assert_eq!(small.stdout, "", "{id}");
        assert!(
            small.stderr.contains("complete request"),
            "{id}: {}",
            small.stderr
        );
        assert!(
            small.stderr.contains("bootstrap: stdin exceeded 64 bytes"),
            "{id}: {}",
            small.stderr
        );
    }
}

#[test]
fn gateguard_off_switches_allow_truncated_input() {
    //! ECC_GATEGUARD=off, GATEGUARD_DISABLED=1 or a disabled id let truncated GateGuard input pass with exit 0 and no stdout.
    for (id, tool) in GATEGUARD {
        for off in [
            ("ECC_GATEGUARD", "off"),
            ("GATEGUARD_DISABLED", "1"),
            ("ECC_DISABLED_HOOKS", id),
        ] {
            let result = run(
                id,
                &oversized(tool, 256),
                &[("ECC_HOOK_INPUT_MAX_BYTES", "64"), off],
            );
            assert_eq!(result.status, 0, "{id} {off:?}: {}", result.stderr);
            assert_eq!(result.stdout, "", "{id} {off:?}");
        }
    }
}

#[test]
fn truncation_block_hint_follows_show_recovery_hints() {
    //! The disable-hook hint is hidden by default and shown for normalized truthy ECC_SHOW_RECOVERY_HINTS.
    let payload = oversized("Edit", 256);
    let base = [("ECC_HOOK_INPUT_MAX_BYTES", "64"), ("ECC_GATEGUARD", "on")];
    let hidden = run(
        EDIT_GATE,
        &payload,
        &[base[0], base[1], ("ECC_SHOW_RECOVERY_HINTS", "")],
    );
    assert_eq!(hidden.status, 2, "{}", hidden.stderr);
    assert!(
        !hidden.stderr.contains("explicitly disable this hook"),
        "{}",
        hidden.stderr
    );
    for value in [" true ", "enable"] {
        let shown = run(
            EDIT_GATE,
            &payload,
            &[base[0], base[1], ("ECC_SHOW_RECOVERY_HINTS", value)],
        );
        assert_eq!(shown.status, 2, "{value}: {}", shown.stderr);
        assert!(
            shown.stderr.contains("explicitly disable this hook"),
            "{value}: {}",
            shown.stderr
        );
    }
}

#[test]
fn stdin_cap_counts_utf8_bytes() {
    //! The cap truncates at N bytes, keeps an exact multibyte fit and drops an incomplete UTF-8 tail.
    let mut quiet = |_: &str| {};
    let capped = read_bounded(Cursor::new(vec![b'x'; 256]), 128, false, 0, &mut quiet);
    assert_eq!(capped.raw, "x".repeat(128));
    assert!(capped.truncated);

    let accents = "\u{e9}\u{e9}".as_bytes().to_vec();
    let exact = read_bounded(Cursor::new(accents.clone()), 4, false, 0, &mut quiet);
    assert_eq!(exact.raw, "\u{e9}\u{e9}");
    assert!(!exact.truncated);

    let split = read_bounded(Cursor::new(accents.clone()), 3, false, 0, &mut quiet);
    assert_eq!(split.raw, "\u{e9}");
    assert_eq!(split.raw.len(), 2);
    assert!(split.truncated);

    let under = run(DOC, &accents, &[("ECC_HOOK_INPUT_MAX_BYTES", "4")]);
    assert_eq!(under.status, 0, "{}", under.stderr);
    assert!(!under.stderr.contains("stdin exceeded"), "{}", under.stderr);
    for (cap, input) in [("3", accents), ("128", vec![b'x'; 256])] {
        let over = run(DOC, &input, &[("ECC_HOOK_INPUT_MAX_BYTES", cap)]);
        assert_eq!(over.status, 0, "{}", over.stderr);
        assert_eq!(over.stdout, "");
        assert!(
            over.stderr.contains(&format!("stdin exceeded {cap} bytes")),
            "{}",
            over.stderr
        );
    }
}

#[test]
fn invalid_stdin_caps_warn_and_fall_back() {
    //! Non-positive, fractional or non-numeric caps warn, fall back to 1 MiB and leave the hook running.
    let warn = write_payload("/tmp/NOTES.md", "x");
    for value in ["0", "-1", "1.5", "not-a-number"] {
        let mut messages = String::new();
        let resolved = resolve_max_stdin(Some(value), &mut |m: &str| messages.push_str(m));
        assert_eq!(resolved, 1024 * 1024, "{value}");
        assert!(
            messages.contains("must be a positive safe integer"),
            "{value}: {messages}"
        );
        let result = run(DOC, &warn, &[("ECC_HOOK_INPUT_MAX_BYTES", value)]);
        assert_eq!(result.status, 0, "{value}: {}", result.stderr);
        assert!(
            result.stderr.contains("must be a positive safe integer"),
            "{value}: {}",
            result.stderr
        );
        assert!(
            result.stdout.contains("Ad-hoc documentation"),
            "{value}: {}",
            result.stdout
        );
    }
}

#[test]
fn stdin_cap_override_is_clamped_to_one_mib() {
    //! A cap above 1 MiB warns and clamps, so a 1 MiB + 1 payload still truncates with empty stdout.
    let two_mib = (2 * 1024 * 1024).to_string();
    let result = run(
        DOC,
        &vec![b'x'; 1024 * 1024 + 1],
        &[("ECC_HOOK_INPUT_MAX_BYTES", &two_mib)],
    );
    assert_eq!(result.status, 0, "{}", result.stderr);
    assert_eq!(result.stdout, "");
    assert!(
        result.stderr.contains("exceeds the 1 MiB safety maximum"),
        "{}",
        result.stderr
    );
    assert!(
        result.stderr.contains("stdin exceeded 1048576 bytes"),
        "{}",
        result.stderr
    );
}

#[test]
fn dry_run_previews_without_running_or_echoing() {
    //! ECC_DRY_RUN=1 logs a [DryRun] preview with hook id, tool, target and command, and stdout stays empty.
    let write =
        json!({ "tool": "Write", "tool_input": { "file_path": "/tmp/test.md" } }).to_string();
    let result = run(DOC, write.as_bytes(), &[("ECC_DRY_RUN", "1")]);
    assert_eq!(result.status, 0, "{}", result.stderr);
    assert_eq!(result.stdout, "");
    for part in ["[DryRun]", DOC, "tool=Write", "target=/tmp/test.md"] {
        assert!(result.stderr.contains(part), "{part}: {}", result.stderr);
    }

    let bash = json!({ "tool": "Bash", "tool_input": { "command": "git commit --no-verify -m \"test\"" } })
        .to_string();
    let result = run(
        "pre:bash:block-no-verify",
        bash.as_bytes(),
        &[("ECC_DRY_RUN", "1")],
    );
    assert_eq!(result.status, 0, "{}", result.stderr);
    assert_eq!(result.stdout, "");
    assert!(result.stderr.contains("tool=Bash"), "{}", result.stderr);
    assert!(
        result.stderr.contains("command=git commit --no-verify"),
        "{}",
        result.stderr
    );

    let text = run(
        "session:start",
        b"not valid json at all",
        &[("ECC_DRY_RUN", "1")],
    );
    assert_eq!(text.status, 0, "{}", text.stderr);
    assert_eq!(text.stdout, "");
    assert!(text.stderr.contains("[DryRun]"), "{}", text.stderr);
    assert!(!text.stderr.contains("tool="), "{}", text.stderr);

    let empty = run("stop:session-end", b"", &[("ECC_DRY_RUN", "1")]);
    assert_eq!(empty.status, 0, "{}", empty.stderr);
    assert!(empty.stderr.contains("[DryRun]"), "{}", empty.stderr);
    assert!(!empty.stderr.contains("target="), "{}", empty.stderr);

    let normal = run(DOC, write.as_bytes(), &[]);
    assert_eq!(normal.status, 0, "{}", normal.stderr);
    assert!(!normal.stderr.contains("[DryRun]"), "{}", normal.stderr);
}

#[test]
fn dry_run_preview_survives_oversized_stdin() {
    //! An oversized dry-run payload keeps stdout empty and still logs the complete command preview.
    let command = "x".repeat(900 * 1024);
    let document = json!({ "tool": "Bash", "tool_input": { "command": command } }).to_string();
    let input = format!(
        "{document}{}",
        " ".repeat(1024 * 1024 + 1024 - document.len())
    );
    let result = run(
        "pre:bash:block-no-verify",
        input.as_bytes(),
        &[("ECC_DRY_RUN", "1")],
    );
    assert_eq!(result.status, 0, "{}", result.stderr);
    assert_eq!(result.stdout, "");
    assert!(
        result.stderr.contains(&format!("command={command}\n")),
        "{} stderr chars",
        result.stderr.len()
    );
}

#[test]
fn lifecycle_with_unresolved_root_stays_silent() {
    //! A lifecycle hook whose plugin root is missing exits 0 with empty stdout and logs the skip.
    let home = Home::new();
    let missing = home.0.join("missing-root");
    let missing = missing.to_str().unwrap();
    let result = run(
        "session:end:marker",
        br#"{"session_id":"s"}"#,
        &[
            ("CLAUDE_PLUGIN_ROOT", missing),
            ("ECC_PLUGIN_ROOT", missing),
        ],
    );
    assert_eq!(result.status, 0, "{}", result.stderr);
    assert_eq!(result.stdout, "");
    assert!(
        result.stderr.contains("could not resolve ECC plugin root"),
        "{}",
        result.stderr
    );
}

#[test]
fn blank_claude_plugin_root_falls_back_to_ecc_plugin_root() {
    //! A blank CLAUDE_PLUGIN_ROOT is skipped: a valid ECC_PLUGIN_ROOT runs the lifecycle hook and a missing one skips it.
    let home = Home::new();
    let missing = home.0.join("missing-root");
    let root = repo_root();
    for (ecc_root, resolves) in [
        (root.to_str().unwrap(), true),
        (missing.to_str().unwrap(), false),
    ] {
        let result = run(
            "session:end:marker",
            br#"{"session_id":"s"}"#,
            &[("CLAUDE_PLUGIN_ROOT", " "), ("ECC_PLUGIN_ROOT", ecc_root)],
        );
        assert_eq!(result.status, 0, "{}", result.stderr);
        assert_eq!(
            !result.stderr.contains("could not resolve ECC plugin root"),
            resolves,
            "{ecc_root}: {}",
            result.stderr
        );
    }
}

#[test]
fn watchdog_deadline_honors_only_earlier_inherited_values() {
    //! The default hard deadline is above 300 s; an earlier inherited deadline wins and later, past or malformed ones are ignored.
    let now = 1_000_000_000;
    let hard = now + DEFAULT_HARD_DEADLINE_MS;
    const { assert!(DEFAULT_HARD_DEADLINE_MS > 300_000) };
    assert_eq!(resolve_deadline(now, &Env::new()), hard);
    let earlier = (now + 5_000).to_string();
    assert_eq!(
        resolve_deadline(now, &env_of(&[("ECC_HOOK_DEADLINE_MS", &earlier)])),
        now + 5_000
    );
    let later = (hard + 60_000).to_string();
    let past = (now - 1).to_string();
    for value in [later.as_str(), past.as_str(), "soon", ""] {
        assert_eq!(
            resolve_deadline(now, &env_of(&[("ECC_HOOK_DEADLINE_MS", value)])),
            hard,
            "{value}"
        );
    }
}

fn assert_watchdog_fires(id: &str, extra: &[(&str, &str)], within: Duration) -> Duration {
    let home = Home::new();
    let mut extra = extra.to_vec();
    extra.push(("ECC_HOOK_INPUT_IDLE_TIMEOUT_MS", "0"));
    let mut child = spawn(&[id], &home, &extra);
    let stdin = child.stdin.take().unwrap();
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() && started.elapsed() < within {
        std::thread::sleep(Duration::from_millis(50));
    }
    let elapsed = started.elapsed();
    let finished = child.try_wait().unwrap().is_some();
    if !finished {
        let _ = child.kill();
    }
    let output = child.wait_with_output().unwrap();
    drop(stdin);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(finished, "watchdog did not fire: {stderr}");
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(output.stdout.is_empty());
    assert!(stderr.contains("watchdog: deadline of"), "{stderr}");
    elapsed
}

#[test]
fn watchdog_exits_zero_when_stdin_never_closes() {
    //! A hook stuck waiting on open stdin exits 0 with empty stdout once the inherited deadline passes.
    let deadline = (ecc_hook::watchdog::now_ms() + 500).to_string();
    assert_watchdog_fires(
        DOC,
        &[("ECC_HOOK_DEADLINE_MS", &deadline)],
        Duration::from_secs(20),
    );
}

#[test]
fn lifecycle_watchdog_enforces_the_hook_budget() {
    //! A lifecycle hook stops at its own registry budget, not the 330 s hard deadline.
    let id = "stop:hookify-runtime";
    let Launch::Lifecycle(budget_ms) = registry::find(id).unwrap().launch else {
        panic!("{id} is not a lifecycle hook");
    };
    let budget = Duration::from_millis(budget_ms);
    let elapsed = assert_watchdog_fires(id, &[], budget + Duration::from_secs(3));
    assert!(elapsed + Duration::from_secs(1) >= budget, "{elapsed:?}");
}

#[test]
fn raw_passthrough_is_classified_by_bytes() {
    //! Byte prefixes of the input, including one split inside UTF-8, count as raw echo; a flipped byte does not.
    let raw = format!("{}tail", "a".repeat(64 * 1024)).into_bytes();
    for len in [8 * 1024, 16 * 1024, 64 * 1024] {
        assert!(is_raw_passthrough(&raw, &raw[..len]), "{len}");
    }
    let mut mismatched = raw[..8 * 1024].to_vec();
    *mismatched.last_mut().unwrap() ^= 1;
    assert!(!is_raw_passthrough(&raw, &mismatched));

    let split = format!("{}\u{e9}tail", "a".repeat(65535)).into_bytes();
    let capped = &split[..64 * 1024];
    assert_eq!(*capped.last().unwrap(), "\u{e9}".as_bytes()[0]);
    assert!(is_raw_passthrough(&split, capped));
}

#[test]
fn child_output_capture_is_capped() {
    //! A child writing more than 16 MiB to stdout is captured up to the cap and still exits normally.
    use ecc_hook::common::spawn::{run_command, MAX_CAPTURE_BYTES};
    let mut command = Command::new("sh");
    command
        .args(["-c", "head -c 17000000 /dev/zero"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let outcome = run_command(command, "sh", b"", Some(Duration::from_secs(30)));
    assert_eq!(outcome.status, Some(0));
    assert_eq!(outcome.stdout.len() as u64, MAX_CAPTURE_BYTES);
}

#[test]
fn plugin_root_falls_back_to_ecc_plugin_root() {
    //! With only ECC_PLUGIN_ROOT set, the plugin root is that directory, as in the JS lifecycle bootstrap.
    let env = env_of(&[("CLAUDE_PLUGIN_ROOT", " "), ("ECC_PLUGIN_ROOT", "/opt/ecc")]);
    assert_eq!(ecc_hook::root::plugin_root(&env), PathBuf::from("/opt/ecc"));
}

#[test]
fn panic_exit_code_follows_fail_closed_policy() {
    //! A panicking hook exits 2 only when it fails closed, honoring the GateGuard and MCP health fail-open switches.
    let broken: fn(&HookCtx) -> HookResult = |_| panic!("boom");
    let input = Input {
        raw: "{}".to_string(),
        truncated: false,
        context: HookContext::default(),
    };
    let cases = [
        ("pre:bash:dispatcher", None, 2),
        (EDIT_GATE, Some(("ECC_GATEGUARD", "on")), 2),
        (EDIT_GATE, Some(("ECC_GATEGUARD", "off")), 0),
        ("pre:mcp-health-check", None, 2),
        (
            "pre:mcp-health-check",
            Some(("ECC_MCP_HEALTH_FAIL_OPEN", "1")),
            0,
        ),
        (DOC, None, 0),
    ];
    for (id, extra, expected) in cases {
        let hook = registry::find(id).unwrap();
        let (_, code) = run_native(hook, broken, &input, 1024, "", &env_of(extra.as_slice()));
        assert_eq!(code, expected, "{id} {extra:?}");
    }
}
