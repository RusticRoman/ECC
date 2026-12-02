use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use ecc_hook::hooks::desktop_notify::quote_powershell_string;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

static RUNS: AtomicUsize = AtomicUsize::new(0);

fn run_hook(input: &[u8], extra: &[(&str, &str)]) -> Output {
    let home = std::env::temp_dir().join(format!(
        "ecc-desktop-notify-{}-{}",
        std::process::id(),
        RUNS.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&home).unwrap();
    let root = repo_root();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ecc-hook"));
    command
        .arg("stop:desktop-notify")
        .current_dir(&home)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &home)
        .env("CLAUDE_PLUGIN_ROOT", &root)
        .env("ECC_PLUGIN_ROOT", &root)
        .env("ECC_HOOK_PROFILE", "standard")
        .env("ECC_AGENT_DATA_HOME", home.join("data"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in extra {
        command.env(key, value);
    }
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let payload = input.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&payload);
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let _ = std::fs::remove_dir_all(&home);
    output
}

fn stop_payload(message_len: usize) -> Vec<u8> {
    serde_json::json!({
        "session_id": "desktop-notify-test",
        "hook_event_name": "Stop",
        "stop_hook_active": false,
        "last_assistant_message": "x".repeat(message_len),
    })
    .to_string()
    .into_bytes()
}

#[test]
fn doubles_ascii_and_typographic_single_quotes() {
    //! PowerShell single-quoted strings must double every quote character PowerShell treats as a delimiter.
    assert_eq!(quote_powershell_string("it's"), "'it''s'");
    assert_eq!(
        quote_powershell_string("it\u{2019}s"),
        "'it\u{2019}\u{2019}s'"
    );
    assert_eq!(
        quote_powershell_string("\u{2018}\u{2019}\u{201A}\u{201B}"),
        "'\u{2018}\u{2018}\u{2019}\u{2019}\u{201A}\u{201A}\u{201B}\u{201B}'"
    );
}

#[test]
fn powershell_parses_quoted_samples_back_unchanged() {
    //! A quoted sample must round-trip through a real PowerShell parser when one is on PATH.
    let Some(ps) = ["pwsh", "powershell"].into_iter().find(|c| {
        Command::new(c)
            .args(["-NoProfile", "-Command", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }) else {
        return;
    };
    let samples = [
        "I've finished",
        "I\u{2019}ve finished the task",
        "Done\u{2019}; Write-Output INJECTED; \u{2019}",
        "\u{2018}a\u{2019} \u{201A}b\u{201B} c'\u{2019}",
        "cost: $(Get-Date) $env:PATH `n",
    ];
    for sample in samples {
        let command = format!(
            "$s = {}; ($s.ToCharArray() | ForEach-Object {{ [int]$_ }}) -join ','",
            quote_powershell_string(sample)
        );
        let output = Command::new(ps)
            .args(["-NoProfile", "-Command", &command])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected: Vec<String> = sample.encode_utf16().map(|u| u.to_string()).collect();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            expected.join(",")
        );
    }
}

#[test]
fn oversized_stop_payload_fails_open_without_echo() {
    //! A >1MB Stop payload exits 0 and never echoes the truncated stdin.
    let output = run_hook(
        &stop_payload(1024 * 1024 + 64 * 1024),
        &[("ECC_DISABLED_HOOKS", "")],
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("lifecycle stdin exceeded 1048576 bytes")
    );
}

#[test]
fn disabled_hook_stays_silent_for_a_100kb_payload() {
    //! A disabled registered Stop hook exits 0 with empty stdout.
    let output = run_hook(
        &stop_payload(100 * 1024),
        &[("ECC_DISABLED_HOOKS", "stop:desktop-notify")],
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn invalid_json_logs_error_and_suppresses_raw_output() {
    //! Unparseable input is logged to stderr and the raw payload is not echoed.
    let output = run_hook(b"{not json", &[("ECC_DISABLED_HOOKS", "")]);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("[DesktopNotify] Error:"));
}

#[test]
fn missing_plugin_root_skips_silently() {
    //! An unresolved plugin root exits 0 with empty stdout and a lifecycle diagnostic.
    let missing = std::env::temp_dir().join(format!("ecc-missing-root-{}", std::process::id()));
    let missing = missing.to_str().unwrap();
    let output = run_hook(
        &stop_payload(16),
        &[
            ("CLAUDE_PLUGIN_ROOT", missing),
            ("ECC_PLUGIN_ROOT", missing),
        ],
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("lifecycle bootstrap could not resolve")
    );
}
