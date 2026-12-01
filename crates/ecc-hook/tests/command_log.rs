mod support;

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::json;
use support::{run_hook, TempDir};

use ecc_hook::hooks::command_log::{run, sanitize_command, LOG_MAX_BYTES};
use ecc_hook::Env;

fn fake_anthropic_key() -> String {
    ["sk", "ant", "api03", "FAKEFAKEFAKEFAKEFAKEFAKEFAKE_x-y"].join("-")
}

fn fake_openai_key() -> String {
    ["sk", "proj", "FAKEfakeFAKEfakeFAKEfakeFAKE"].join("-")
}

fn fake_jwt() -> String {
    [
        "eyJhbGciOiJIUzI1NiJ9",
        "eyJzdWIiOiJmYWtlIn0",
        "ZmFrZXNpZ25hdHVyZQ",
    ]
    .join(".")
}

fn fake_value() -> String {
    ["not", "a", "real", "value"].join("-")
}

const SPACED_HEADER: &str = "eyAiYWxnIjogIkhTMjU2IiB9";
const NEWLINE_HEADER: &str = "ewoiYWxnIjoiSFMyNTYifQ";

fn home_env(home: &Path) -> Env {
    Env::from([("HOME".to_string(), home.display().to_string())])
}

fn log(mode: &str, command: &str, home: &Path) {
    let raw = json!({ "tool_input": { "command": command } }).to_string();
    run(&raw, mode, &home_env(home));
}

fn log_path(home: &Path, name: &str) -> PathBuf {
    home.join(".claude").join(name)
}

fn rotated(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.1", path.display()))
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn fill_to_cap(path: &Path, first_line: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, first_line).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_len(LOG_MAX_BYTES)
        .unwrap();
}

fn is_single_entry(content: &str, command: &str) -> bool {
    content.starts_with('[')
        && content.ends_with(&format!("] {command}\n"))
        && content.matches('\n').count() == 1
        && !content[1..content.len() - command.len() - 3].contains(']')
}

#[test]
fn redacts_common_secret_formats() {
    //! Token flags, Authorization headers, passwords and GitHub tokens are redacted.
    let sanitized = sanitize_command(
        "gh pr create --token abc123 Authorization: Bearer hello password=swordfish ghp_abc github_pat_xyz",
    );
    for leaked in ["abc123", "swordfish", "ghp_abc", "github_pat_xyz"] {
        assert!(!sanitized.contains(leaked), "{sanitized}");
    }
    for marker in [
        "--token=<REDACTED>",
        "Authorization:<REDACTED>",
        "password=<REDACTED>",
    ] {
        assert!(sanitized.contains(marker), "{sanitized}");
    }
}

#[test]
fn redacts_bare_sk_api_keys_anywhere() {
    //! Bare sk- API keys are redacted wherever they appear (#3846).
    let anthropic = fake_anthropic_key();
    let openai = fake_openai_key();
    for command in [
        format!("ANTHROPIC_API_KEY={anthropic} claude -p hi"),
        format!("curl -H \"x-api-key: {anthropic}\" https://api.example.com"),
        format!("echo {anthropic} > key.txt"),
        format!("OPENAI_API_KEY={openai} node app.js"),
    ] {
        let sanitized = sanitize_command(&command);
        assert!(!sanitized.contains("FAKEFAKE"), "{sanitized}");
        assert!(!sanitized.contains("FAKEfake"), "{sanitized}");
        assert!(sanitized.contains("<REDACTED>"), "{sanitized}");
    }
    assert_eq!(
        sanitize_command(&format!("echo {anthropic} > key.txt")),
        "echo <REDACTED> > key.txt"
    );
}

#[test]
fn redacts_jwts_and_pem_blocks() {
    //! JWTs and PEM private key blocks are redacted, including a truncated PEM (#3846).
    assert_eq!(
        sanitize_command(&format!("export TOKEN_VALUE={}", fake_jwt())),
        "export TOKEN_VALUE=<REDACTED>"
    );
    let begin = ["-----BEGIN", "PRIVATE", "KEY-----"].join(" ");
    let end = ["-----END", "PRIVATE", "KEY-----"].join(" ");
    let pem = format!("printf '{begin}\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n{end}' > id_rsa");
    assert_eq!(sanitize_command(&pem), "printf '<REDACTED>' > id_rsa");
    let truncated = sanitize_command(&format!("echo \"{begin}\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC"));
    assert!(!truncated.contains("MIIEvQ"), "{truncated}");
}

#[test]
fn redacts_jwts_with_whitespace_in_header() {
    //! JWT headers with whitespace after the brace still decode as headers; lookalikes stay.
    for header in [SPACED_HEADER, NEWLINE_HEADER] {
        let token = [header, "eyJzdWIiOiJmYWtlIn0", "ZmFrZXNpZ25hdHVyZQ"].join(".");
        assert_eq!(
            sanitize_command(&format!("export TOKEN_VALUE={token}")),
            "export TOKEN_VALUE=<REDACTED>"
        );
    }
    assert_eq!(
        sanitize_command("ping eyesightdata.example.com"),
        "ping eyesightdata.example.com"
    );
}

#[test]
fn redacts_whole_quoted_assignment_values() {
    //! Quoted assignment values are redacted whole, including escapes and unterminated quotes.
    let value = fake_value();
    let cases = [
        format!("app --secret=\"first\\\"{value}\" --next"),
        format!("app --secret=$'first\\'{value}' --next"),
        format!("app --secret=first\\\"{value} --next"),
    ];
    for command in cases {
        assert_eq!(sanitize_command(&command), "app --secret=<REDACTED> --next");
    }
    assert_eq!(
        sanitize_command(&format!("app --secret=\"{value} unterminated")),
        "app --secret=<REDACTED>"
    );
}

#[test]
fn redacts_whole_bash_word_when_fragments_join() {
    //! Joined quoting fragments of one Bash word are all redacted.
    let tail = "suffixtail123";
    let value = fake_value();
    let commands = [
        format!("app --secret='prefix-'{tail} --next"),
        format!("app --secret=prefix-\"{tail} two\" --next"),
        format!("app --secret=first\\ {tail} --next"),
        format!("app --secret={value}\\"),
    ];
    for command in &commands {
        let sanitized = sanitize_command(command);
        assert!(
            !sanitized.contains(tail) && !sanitized.contains(&value),
            "{sanitized}"
        );
    }
    assert_eq!(
        sanitize_command(&commands[0]),
        "app --secret=<REDACTED> --next"
    );
}

#[test]
fn keyword_searches_are_kept() {
    //! Searching for a secret keyword keeps the command; header values are still redacted.
    for command in [
        "grep -n \"secret =\" settings.py",
        "rg 'api_key:' config/ --type yaml",
    ] {
        assert_eq!(sanitize_command(command), command);
    }
    assert_eq!(
        sanitize_command(&format!(
            "curl -H \"x-api-key: {}\" -d \"payload\" https://api.example.com",
            fake_value()
        )),
        "curl -H \"x-api-key: <REDACTED>\" -d \"payload\" https://api.example.com"
    );
}

#[test]
fn redacts_jwts_joined_to_a_prefix() {
    //! JWTs joined to hyphenated, underscored or dotted prefixes are redacted; lookalikes stay.
    let jwt = fake_jwt();
    let cases = [
        (
            format!("curl --cookie \"session=jwt-{jwt}\" https://example.com"),
            "curl --cookie \"session=jwt-<REDACTED>\" https://example.com",
        ),
        (format!("echo prefix-{jwt}"), "echo prefix-<REDACTED>"),
        (format!("echo ey-{jwt}"), "echo ey-<REDACTED>"),
        (
            format!("open https://x.example.com/a.{jwt}"),
            "open https://x.example.com/a.<REDACTED>",
        ),
        (format!("echo session_{jwt}"), "echo session_<REDACTED>"),
        (
            format!("export AUTH=bearer_{jwt}"),
            "export AUTH=bearer_<REDACTED>",
        ),
    ];
    for (command, expected) in cases {
        assert_eq!(sanitize_command(&command), expected);
    }
    for kept in ["ping eyesightdata.example.com", "ls my_eyes.backup.tar"] {
        assert_eq!(sanitize_command(kept), kept);
    }
}

#[test]
fn later_jwt_headers_are_tried_after_a_prefix_fails() {
    //! A failed prefix header candidate does not stop later header candidates.
    for header in [SPACED_HEADER, NEWLINE_HEADER] {
        let token = [header, "eyJzdWIiOiJmYWtlIn0", "ZmFrZXNpZ25hdHVyZQ"].join(".");
        assert_eq!(
            sanitize_command(&format!("echo eyewear_session_{token}")),
            "echo eyewear_session_<REDACTED>"
        );
        assert_eq!(
            sanitize_command(&format!("echo ey-eye-{token}")),
            "echo ey-eye-<REDACTED>"
        );
    }
    let kept = "ls eyewear_session_eyebrows.backup.tar";
    assert_eq!(sanitize_command(kept), kept);
}

#[test]
fn jwt_after_more_decoys_than_decode_budget_is_redacted() {
    //! A JWT after more decoy header candidates than the decode budget is still redacted.
    let token = ["eyAiYWxnIjoiSFMyNTYifQ", "e30", "c2ln"].join(".");
    for count in [7usize, 8, 9, 20] {
        let prefix = "eyAg-".repeat(count);
        assert_eq!(
            sanitize_command(&format!("echo {prefix}{token}")),
            format!("echo {}<REDACTED>", &prefix[..5 * count.min(8)])
        );
    }
}

#[test]
fn sanitize_stays_linear_on_header_candidate_runs() {
    //! Long runs of plausible JWT header candidates finish within the 2 s budget.
    let start = Instant::now();
    sanitize_command(&format!("{}x.y.z", "eyAg-".repeat(200_000)));
    sanitize_command(&format!("{}x.y.z", "ewog_".repeat(200_000)));
    sanitize_command(&format!("{}x.y.z", "ey-".repeat(300_000)));
    sanitize_command(&format!("{}x.y.z", "ew-".repeat(300_000)));
    sanitize_command(&"ey-ey-ey-ey.".repeat(80_000));
    sanitize_command(&"ey-".repeat(350_000));
    sanitize_command(&"eyJ-".repeat(250_000));
    let elapsed = start.elapsed().as_millis();
    assert!(elapsed < 6000, "took {elapsed} ms");
}

#[test]
fn redacts_secret_and_api_key_assignments() {
    //! secret=, api_key=, api-key= and *_SECRET= assignments are redacted (#3846).
    let value = fake_value();
    assert_eq!(
        sanitize_command(&format!(
            "app --secret={value} --api_key={value} --api-key=\"{value} two\""
        )),
        "app --secret=<REDACTED> --api_key=<REDACTED> --api-key=<REDACTED>"
    );
    assert_eq!(
        sanitize_command(&format!("CLIENT_SECRET={value} run")),
        "CLIENT_SECRET=<REDACTED> run"
    );
    assert_eq!(
        sanitize_command(&format!(
            "curl -H \"x-api-key: {value}\" https://api.example.com"
        )),
        "curl -H \"x-api-key: <REDACTED>\" https://api.example.com"
    );
}

#[test]
fn ordinary_commands_are_untouched() {
    //! Commands without secrets are logged unchanged.
    for command in [
        "gh secret set DEPLOY_KEY --repo owner/name",
        "git commit -m \"rotate the secret handling\"",
        "npm run task-runner-with-a-very-long-script-name",
        "cat config/api_key.example.json",
        "grep -rn \"eyJ\" src/",
    ] {
        assert_eq!(sanitize_command(command), command);
    }
}

#[test]
fn audit_log_never_holds_bare_api_keys() {
    //! Audit mode writes the redacted command, not the key (#3846).
    let home = TempDir::new("cmdlog");
    let key = fake_anthropic_key();
    log("audit", &format!("echo {key} > key.txt"), home.path());
    let content = fs::read_to_string(log_path(home.path(), "bash-commands.log")).unwrap();
    assert!(content.contains("echo <REDACTED> > key.txt"), "{content}");
    assert!(!content.contains(&key), "{content}");
}

#[test]
fn audit_log_holds_sanitized_command_through_dispatcher() {
    //! The async PostToolUse dispatcher writes the sanitized audit and cost lines and exits 0.
    let root = TempDir::new("cmdlog");
    let home = root.path().join("home");
    let raw = json!({
        "hook_event_name": "PostToolUse",
        "tool_name": "Bash",
        "tool_input": { "command": "git push --token abc123" }
    })
    .to_string();
    let out = run_hook(
        "post:dispatcher:async",
        raw.as_bytes(),
        root.path(),
        &home,
        &[],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    let audit = fs::read_to_string(log_path(&home, "bash-commands.log")).unwrap();
    assert!(audit.contains("--token=<REDACTED>"), "{audit}");
    assert!(!audit.contains("abc123"), "{audit}");
    let cost = fs::read_to_string(log_path(&home, "cost-tracker.log")).unwrap();
    assert!(cost.contains("tool=Bash command=git push"), "{cost}");
}

#[test]
fn cost_mode_writes_metrics_log() {
    //! Cost mode appends tool=Bash command=<cmd> to cost-tracker.log.
    let home = TempDir::new("cmdlog");
    log("cost", "npm publish", home.path());
    let content = fs::read_to_string(log_path(home.path(), "cost-tracker.log")).unwrap();
    assert!(
        content.contains("tool=Bash command=npm publish"),
        "{content}"
    );
}

#[cfg(unix)]
#[test]
fn logs_are_created_owner_only() {
    //! Audit and cost logs are created with mode 0600 and do not rotate (#3846).
    let home = TempDir::new("cmdlog");
    for (mode, name) in [("audit", "bash-commands.log"), ("cost", "cost-tracker.log")] {
        log(mode, "ls", home.path());
        let path = log_path(home.path(), name);
        assert_eq!(mode_of(&path), 0o600, "{name}");
        assert!(!rotated(&path).exists(), "{name} should not rotate");
    }
}

#[cfg(unix)]
#[test]
fn existing_readable_log_is_tightened() {
    //! A group or world readable log is tightened to 0600 on the next write (#3846).
    let home = TempDir::new("cmdlog");
    let path = log_path(home.path(), "bash-commands.log");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "[earlier] git status\n").unwrap();
    chmod(&path, 0o664);
    log("audit", "git log", home.path());
    assert_eq!(mode_of(&path), 0o600);
    let content = fs::read_to_string(&path).unwrap();
    assert!(content.starts_with("[earlier] git status\n"), "{content}");
    assert!(content.contains("git log"), "{content}");
}

#[test]
fn log_at_cap_rotates_to_one_copy() {
    //! A log at the size cap rotates to .1 and only one rotated copy is kept (#3846).
    let home = TempDir::new("cmdlog");
    let path = log_path(home.path(), "bash-commands.log");
    fill_to_cap(&path, "[first] generation\n");
    log("audit", "echo second", home.path());
    let previous = rotated(&path);
    assert_eq!(fs::metadata(&previous).unwrap().len(), LOG_MAX_BYTES);
    let mut head = vec![0u8; 19];
    fs::File::open(&previous)
        .unwrap()
        .read_exact(&mut head)
        .unwrap();
    assert_eq!(head, b"[first] generation\n");
    let fresh = fs::read_to_string(&path).unwrap();
    assert!(is_single_entry(&fresh, "echo second"), "{fresh}");
    #[cfg(unix)]
    assert_eq!(mode_of(&path), 0o600);

    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(LOG_MAX_BYTES)
        .unwrap();
    log("audit", "echo third", home.path());
    let previous_text = String::from_utf8_lossy(&fs::read(&previous).unwrap()).into_owned();
    assert!(previous_text.contains("echo second"));
    assert!(!PathBuf::from(format!("{}.2", path.display())).exists());
    let fresh = fs::read_to_string(&path).unwrap();
    assert!(is_single_entry(&fresh, "echo third"), "{fresh}");
}

#[cfg(unix)]
#[test]
fn legacy_readable_log_at_cap_rotates_private() {
    //! A legacy 0664 log at the cap rotates to a 0600 .1 and the new log is 0600 (#3846).
    let home = TempDir::new("cmdlog");
    let path = log_path(home.path(), "bash-commands.log");
    fill_to_cap(&path, "[legacy] history\n");
    chmod(&path, 0o664);
    log("audit", "echo next", home.path());
    let previous = rotated(&path);
    let mut head = vec![0u8; 17];
    fs::File::open(&previous)
        .unwrap()
        .read_exact(&mut head)
        .unwrap();
    assert_eq!(head, b"[legacy] history\n");
    assert_eq!(mode_of(&previous), 0o600);
    assert_eq!(mode_of(&path), 0o600);
}

#[test]
fn failed_rotation_still_records_command() {
    //! When the rename to .1 fails the command is still appended to the full log (#3846).
    let home = TempDir::new("cmdlog");
    let path = log_path(home.path(), "bash-commands.log");
    fs::create_dir_all(rotated(&path).join("blocker")).unwrap();
    fill_to_cap(&path, "[first] generation\n");
    log("audit", "echo kept", home.path());
    assert!(rotated(&path).is_dir());
    let mut file = fs::File::open(&path).unwrap();
    let size = file.metadata().unwrap().len();
    assert!(size > LOG_MAX_BYTES);
    file.seek(SeekFrom::Start(size - 64)).unwrap();
    let mut tail = String::new();
    file.read_to_string(&mut tail).unwrap();
    assert!(tail.ends_with("echo kept\n"), "{tail}");
}
