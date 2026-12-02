use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use ecc_hook::common::js::sha256_hex;
use serde_json::{json, Value};

static RUNS: AtomicUsize = AtomicUsize::new(0);

struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new(config: Option<&str>) -> Self {
        let base = std::env::temp_dir().join(format!(
            "ecc-evaluate-session-{}-{}",
            std::process::id(),
            RUNS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let fixture = Fixture { base };
        for dir in ["home", "work", "plugin/bin", "homunculus"] {
            std::fs::create_dir_all(fixture.base.join(dir)).unwrap();
        }
        std::fs::set_permissions(fixture.homunculus(), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        std::fs::write(fixture.plugin().join("bin/ecc-hook"), "").unwrap();
        if let Some(config) = config {
            let dir = fixture.plugin().join("skills/continuous-learning");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("config.json"), config).unwrap();
        }
        fixture
    }

    fn opted_in() -> Self {
        Self::new(Some(
            r#"{"min_session_length": 10, "stop_nudge_opt_in": true}"#,
        ))
    }

    fn home(&self) -> PathBuf {
        self.base.join("home")
    }

    fn work(&self) -> PathBuf {
        self.base.join("work")
    }

    fn plugin(&self) -> PathBuf {
        self.base.join("plugin")
    }

    fn homunculus(&self) -> PathBuf {
        self.base.join("homunculus")
    }

    fn transcript(&self, user_messages: usize) -> String {
        let path = self.work().join("transcript.jsonl");
        let mut body = String::new();
        for i in 1..=user_messages {
            body.push_str(&format!(
                "{}\n{}\n",
                json!({ "type": "user", "content": format!("Message {i}") }),
                json!({ "type": "assistant", "content": format!("Response {i}") })
            ));
        }
        std::fs::write(&path, body).unwrap();
        path.display().to_string()
    }

    fn register_lease(&self, session_id: &str) {
        let project_id = &sha256_hex(&self.work().display().to_string())[..12];
        let dir = self
            .homunculus()
            .join("projects")
            .join(project_id)
            .join(".observer-sessions");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{session_id}.json")),
            json!({ "sessionId": session_id, "hook": "SessionStart" }).to_string(),
        )
        .unwrap();
    }

    fn marker(&self, session_id: &str) -> PathBuf {
        self.homunculus()
            .join("delivery-markers")
            .join(format!("claude-continuous-learning-delivered-{session_id}"))
    }

    fn stop_payload(&self, transcript: &str, session_id: &str) -> Value {
        json!({
            "session_id": session_id,
            "transcript_path": transcript,
            "cwd": self.work(),
            "hook_event_name": "Stop",
            "stop_hook_active": false,
        })
    }

    fn run(&self, input: &str, extra: &[(&str, &str)]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ecc-hook"));
        command
            .arg("stop:evaluate-session")
            .current_dir(self.work())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.home())
            .env("CLAUDE_PLUGIN_ROOT", self.plugin())
            .env("ECC_PLUGIN_ROOT", self.plugin())
            .env("ECC_HOOK_PROFILE", "standard")
            .env("ECC_AGENT_DATA_HOME", self.home().join(".claude"))
            .env("CLV2_HOMUNCULUS_DIR", self.homunculus())
            .env("CLAUDE_PROJECT_DIR", self.work())
            .env("ECC_SKIP_LLM_SUMMARY", "1")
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
        assert_eq!(output.status.code(), Some(0));
        output
    }

    fn run_payload(&self, payload: &Value) -> (String, String) {
        let output = self.run(&payload.to_string(), &[]);
        (
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn stderr_for(&self, user_messages: usize) -> String {
        let transcript = self.transcript(user_messages);
        self.run_payload(&json!({ "transcript_path": transcript }))
            .1
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(self.homunculus(), std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn lifecycle_runs_from_a_root_with_only_the_launcher() {
    //! A lifecycle id runs when the plugin root has bin/ecc-hook and no scripts/hooks JS.
    let fixture = Fixture::new(None);
    assert!(fixture.plugin().join("bin/ecc-hook").is_file());
    assert!(!fixture.plugin().join("scripts").exists());
    let stderr = fixture.stderr_for(9);
    assert!(!stderr.contains("could not resolve"), "{stderr}");
    assert!(stderr.contains("too short"), "{stderr}");
}

#[test]
fn below_threshold_is_too_short() {
    //! Nine user messages are below the default threshold of ten.
    let stderr = Fixture::new(None).stderr_for(9);
    assert!(
        stderr.contains("too short") && stderr.contains("9 messages"),
        "{stderr}"
    );
}

#[test]
fn at_and_above_threshold_evaluates() {
    //! Ten and eleven user messages trigger evaluation, not "too short".
    for count in [10, 11] {
        let stderr = Fixture::new(None).stderr_for(count);
        assert!(!stderr.contains("too short"), "{stderr}");
        assert!(stderr.contains(&format!("{count} messages")), "{stderr}");
        assert!(stderr.contains("evaluate"), "{stderr}");
    }
}

#[test]
fn missing_or_unreadable_input_exits_zero() {
    //! Missing transcript_path, a missing file, invalid JSON and empty stdin all exit 0 silently.
    let fixture = Fixture::new(None);
    let missing = fixture.work().join("missing.jsonl");
    for input in [
        "{}".to_string(),
        json!({ "transcript_path": missing }).to_string(),
        "not valid json".to_string(),
        String::new(),
    ] {
        let output = fixture.run(&input, &[]);
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn counts_only_user_messages() {
    //! Assistant entries are not counted; an empty or assistant-only transcript counts zero.
    let fixture = Fixture::new(None);
    let transcript = fixture.work().join("assistant.jsonl");
    std::fs::write(
        &transcript,
        "{\"type\":\"assistant\",\"content\":\"a\"}\n".repeat(15),
    )
    .unwrap();
    let (_, stderr) = fixture.run_payload(&json!({ "transcript_path": transcript }));
    assert!(stderr.contains("too short (0 messages)"), "{stderr}");
    std::fs::write(&transcript, "").unwrap();
    let (_, stderr) = fixture.run_payload(&json!({ "transcript_path": transcript }));
    assert!(stderr.contains("too short (0 messages)"), "{stderr}");
}

#[test]
fn malformed_lines_and_spaced_colons_still_count() {
    //! Valid user lines count despite malformed lines, including "type" : "user" with spaces.
    let fixture = Fixture::new(None);
    let transcript = fixture.work().join("mixed.jsonl");
    let mut body = String::new();
    for i in 0..5 {
        body.push_str(&format!(
            "{{\"type\":\"user\",\"content\":\"m{i}\"}}\n{{broken json\n"
        ));
    }
    for i in 0..5 {
        body.push_str(&format!("{{\"type\" : \"user\", \"content\": \"s{i}\"}}\n"));
    }
    std::fs::write(&transcript, body).unwrap();
    let (_, stderr) = fixture.run_payload(&json!({ "transcript_path": transcript }));
    assert!(stderr.contains("10 messages"), "{stderr}");
    assert!(!stderr.contains("too short"), "{stderr}");
}

#[test]
fn invalid_stdin_falls_back_to_transcript_env() {
    //! Invalid stdin JSON falls back to CLAUDE_TRANSCRIPT_PATH.
    let fixture = Fixture::new(None);
    let transcript = fixture.transcript(12);
    let output = fixture.run("not json", &[("CLAUDE_TRANSCRIPT_PATH", &transcript)]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("12 messages"), "{stderr}");
}

#[test]
fn custom_min_session_length_is_honored() {
    //! min_session_length from the config file overrides the default threshold.
    let stderr = Fixture::new(Some(r#"{"min_session_length": 3}"#)).stderr_for(5);
    assert!(!stderr.contains("too short"), "{stderr}");
    assert!(stderr.contains("5 messages"), "{stderr}");
    let stderr = Fixture::new(Some(r#"{"min_session_length": 20}"#)).stderr_for(15);
    assert!(stderr.contains("too short"), "{stderr}");
}

#[test]
fn invalid_config_falls_back_to_defaults() {
    //! A corrupt config logs a parse failure and uses the default threshold.
    let stderr = Fixture::new(Some("NOT VALID JSON {{{ corrupt data !!!")).stderr_for(12);
    assert!(!stderr.contains("too short"), "{stderr}");
    assert!(stderr.contains("12 messages"), "{stderr}");
    assert!(stderr.contains("Failed to parse config"), "{stderr}");
}

#[test]
fn learned_skills_path_expands_tilde() {
    //! A learned_skills_path starting with ~ expands to the home directory.
    let fixture = Fixture::new(Some(
        r#"{"min_session_length": 10, "learned_skills_path": "~/custom-learned-skills-dir"}"#,
    ));
    let stderr = fixture.stderr_for(12);
    assert!(!stderr.contains("~/custom-learned-skills-dir"), "{stderr}");
    assert!(stderr.contains("custom-learned-skills-dir"), "{stderr}");
    assert!(
        stderr.contains(&fixture.home().display().to_string()),
        "{stderr}"
    );
}

#[test]
fn no_stdout_when_opt_in_is_off() {
    //! With opt-in off the model receives nothing, and the stderr log is unchanged.
    let fixture = Fixture::new(None);
    let transcript = fixture.transcript(12);
    fixture.register_lease("delivery-optoff-1");
    let (stdout, stderr) =
        fixture.run_payload(&fixture.stop_payload(&transcript, "delivery-optoff-1"));
    assert_eq!(stdout, "");
    assert!(stderr.contains("evaluate"), "{stderr}");
}

#[test]
fn no_stdout_without_session_lease() {
    //! An opted-in session without a SessionStart lease never reaches the model.
    let fixture = Fixture::opted_in();
    let transcript = fixture.transcript(12);
    let (stdout, _) = fixture.run_payload(&fixture.stop_payload(&transcript, "delivery-nolease-1"));
    assert_eq!(stdout, "");
}

#[test]
fn delivers_one_stop_block_then_nothing_on_repeat() {
    //! Opt-in plus a lease emits one Stop block JSON with a private marker, then nothing for the same session.
    let fixture = Fixture::opted_in();
    let transcript = fixture.transcript(12);
    let session = "delivery-ok-1";
    fixture.register_lease(session);
    let payload = fixture.stop_payload(&transcript, session);
    let (first, _) = fixture.run_payload(&payload);
    let marker = fixture.marker(session);
    assert!(marker.is_file());
    assert_eq!(mode(&marker), 0o600);
    assert_eq!(mode(marker.parent().unwrap()), 0o700);
    let parsed: Value = serde_json::from_str(&first).expect("stdout is one JSON document");
    assert_eq!(parsed["decision"], "block");
    let reason = parsed["reason"].as_str().unwrap();
    assert!(reason.contains("12 messages"), "{reason}");
    assert!(
        reason.contains(&fixture.home().display().to_string()) && reason.contains("learned"),
        "{reason}"
    );
    let (second, _) = fixture.run_payload(&payload);
    assert_eq!(second, "");
}

#[test]
fn refuses_shared_writable_observer_root() {
    //! An observer root writable by other users fails closed and keeps its mode.
    let fixture = Fixture::opted_in();
    let transcript = fixture.transcript(12);
    let session = "delivery-unsafe-root-1";
    fixture.register_lease(session);
    std::fs::set_permissions(fixture.homunculus(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let (stdout, stderr) = fixture.run_payload(&fixture.stop_payload(&transcript, session));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("could not record delivery marker"),
        "{stderr}"
    );
    assert!(!fixture.marker(session).exists());
    assert_eq!(mode(&fixture.homunculus()), 0o777);
}

#[test]
fn unwritable_marker_skips_delivery() {
    //! A delivery marker that cannot be written fails closed and is logged.
    let fixture = Fixture::opted_in();
    let transcript = fixture.transcript(12);
    let session = "delivery-marker-fail-1";
    fixture.register_lease(session);
    std::fs::write(
        fixture.homunculus().join("delivery-markers"),
        "not a directory\n",
    )
    .unwrap();
    let (stdout, stderr) = fixture.run_payload(&fixture.stop_payload(&transcript, session));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("could not record delivery marker"),
        "{stderr}"
    );
}

#[test]
fn registration_is_synchronous() {
    //! The stop:evaluate-session registration in hooks.json is not async.
    let hooks: Value = serde_json::from_str(
        &std::fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../hooks/hooks.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let entry = hooks["hooks"]["Stop"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|group| group["hooks"].as_array().cloned().unwrap_or_default())
        .rfind(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("stop:evaluate-session"))
        })
        .expect("stop:evaluate-session is registered");
    assert_ne!(entry.get("async"), Some(&Value::Bool(true)));
}

#[test]
fn no_stdout_when_stop_hook_active() {
    //! A re-fired Stop passes through and never re-blocks.
    let fixture = Fixture::opted_in();
    let transcript = fixture.transcript(12);
    fixture.register_lease("delivery-loop-1");
    let mut payload = fixture.stop_payload(&transcript, "delivery-loop-1");
    payload["stop_hook_active"] = json!(true);
    let (stdout, _) = fixture.run_payload(&payload);
    assert_eq!(stdout, "");
}

#[test]
fn no_stdout_for_short_session() {
    //! A below-threshold session never delivers and still logs as too short.
    let fixture = Fixture::opted_in();
    let transcript = fixture.transcript(5);
    fixture.register_lease("delivery-short-1");
    let (stdout, stderr) =
        fixture.run_payload(&fixture.stop_payload(&transcript, "delivery-short-1"));
    assert_eq!(stdout, "");
    assert!(stderr.contains("too short"), "{stderr}");
}

#[test]
fn no_stdout_for_non_stop_event() {
    //! Delivery is Stop-only.
    let fixture = Fixture::opted_in();
    let transcript = fixture.transcript(12);
    fixture.register_lease("delivery-wrongevent-1");
    let mut payload = fixture.stop_payload(&transcript, "delivery-wrongevent-1");
    payload["hook_event_name"] = json!("PreToolUse");
    let (stdout, _) = fixture.run_payload(&payload);
    assert_eq!(stdout, "");
}

#[test]
fn no_stdout_without_session_id() {
    //! Without a session id there is nothing to bind delivery to.
    let fixture = Fixture::opted_in();
    let transcript = fixture.transcript(12);
    let mut payload = fixture.stop_payload(&transcript, "unused");
    payload.as_object_mut().unwrap().remove("session_id");
    let (stdout, _) = fixture.run_payload(&payload);
    assert_eq!(stdout, "");
}
