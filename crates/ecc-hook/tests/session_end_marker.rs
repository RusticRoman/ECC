use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;
use sha2::{Digest, Sha256};

static RUNS: AtomicUsize = AtomicUsize::new(0);

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Fixture {
        let root = std::env::temp_dir().join(format!(
            "ecc-observer-lifecycle-{}-{}",
            std::process::id(),
            RUNS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        let fixture = Fixture { root };
        std::fs::create_dir_all(fixture.project()).unwrap();
        std::fs::create_dir_all(fixture.observer_dir("fixture-project")).unwrap();
        fixture.registry(json!({"fixture": {"id": "fixture-project", "root": fixture.project()}}));
        fixture
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn store(&self) -> PathBuf {
        self.root.join("homunculus")
    }

    fn observer_dir(&self, id: &str) -> PathBuf {
        self.store().join("projects").join(id)
    }

    fn registry(&self, value: serde_json::Value) {
        std::fs::write(self.store().join("projects.json"), value.to_string()).unwrap();
    }

    fn lease(&self, id: &str, session: &str) -> PathBuf {
        self.observer_dir(id)
            .join(".observer-sessions")
            .join(format!("{session}.json"))
    }

    fn seed(&self, id: &str, session: &str) {
        let path = self.lease(id, session);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, json!({"sessionId": session}).to_string()).unwrap();
    }

    fn pid_file(&self, id: &str) -> PathBuf {
        self.observer_dir(id).join(".observer.pid")
    }

    fn sleeper(&self, id: &str) -> Child {
        let child = Command::new("sleep").arg("30").spawn().unwrap();
        std::fs::create_dir_all(self.observer_dir(id)).unwrap();
        std::fs::write(self.pid_file(id), child.id().to_string()).unwrap();
        child
    }

    fn run(&self, input: &str, extra: &[(&str, &str)]) -> Output {
        let plugin = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut command = Command::new(env!("CARGO_BIN_EXE_ecc-hook"));
        command
            .arg("session:end:marker")
            .current_dir(self.project())
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &self.root)
            .env("TMPDIR", &self.root)
            .env("ECC_AGENT_DATA_HOME", self.root.join("agent-data"))
            .env("CLV2_HOMUNCULUS_DIR", self.store())
            .env("XDG_DATA_HOME", self.root.join("xdg"))
            .env("CLAUDE_PROJECT_DIR", self.project())
            .env("CLAUDE_PLUGIN_ROOT", &plugin)
            .env("ECC_PLUGIN_ROOT", &plugin)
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
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stdout.is_empty());
        output
    }

    fn two_ids(&self) {
        self.registry(json!({
            "fixture-project": {"id": "fixture-project", "root": self.project(), "last_seen": "2026-10-19T00:00:00Z"},
            "remote-project": {"id": "remote-project", "root": self.project(), "last_seen": "2026-10-20T00:00:00Z"}
        }));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn assert_terminated(mut child: Child) {
    let status = child.wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGTERM));
}

#[test]
fn removes_payload_lease_retains_others_then_cleans_up_final_observer() {
    //! Each SessionEnd removes its own lease; the pid file goes only after the final lease, and pid 1 is never signalled.
    let fixture = Fixture::new();
    fixture.seed("fixture-project", "first");
    fixture.seed("fixture-project", "second");
    let pid_file = fixture.pid_file("fixture-project");
    std::fs::write(&pid_file, "1").unwrap();

    let first = fixture.run(
        " {\"session_id\":\"first\",\"hook_event_name\":\"SessionEnd\"}\n",
        &[],
    );
    assert!(!fixture.lease("fixture-project", "first").exists());
    assert!(fixture.lease("fixture-project", "second").exists());
    assert!(pid_file.exists());
    assert!(stderr(&first).contains(
        "[SessionEnd] Retained observer for project fixture-project; 1 session lease(s) remain"
    ));

    let second = fixture.run(
        " {\"session_id\":\"second\",\"hook_event_name\":\"SessionEnd\"}\n",
        &[],
    );
    assert!(!fixture.lease("fixture-project", "second").exists());
    assert!(!pid_file.exists());
    assert!(stderr(&second)
        .contains("[SessionEnd] No running observer to stop for project fixture-project"));
}

#[test]
fn stops_live_observer_only_after_final_lease() {
    //! A running observer is signalled with SIGTERM only once the last lease is gone.
    let fixture = Fixture::new();
    fixture.seed("fixture-project", "first");
    fixture.seed("fixture-project", "second");
    let observer = fixture.sleeper("fixture-project");
    std::fs::write(
        fixture
            .observer_dir("fixture-project")
            .join(".observer-signal-counter"),
        "3",
    )
    .unwrap();
    let first = fixture.run("{\"session_id\":\"first\"}\n", &[]);
    assert!(!stderr(&first).contains("Stopped observer"));
    assert!(fixture.pid_file("fixture-project").exists());
    let second = fixture.run("{\"session_id\":\"second\"}\n", &[]);
    assert!(stderr(&second).contains(
        "[SessionEnd] Stopped observer for project fixture-project after final session lease ended"
    ));
    assert_terminated(observer);
    assert!(!fixture.pid_file("fixture-project").exists());
    assert!(!fixture
        .observer_dir("fixture-project")
        .join(".observer-signal-counter")
        .exists());
}

#[test]
fn releases_lease_under_older_id_and_stops_both_observers() {
    //! A lease under the root's older id is released, then observers stop for the chosen id before the alias.
    let fixture = Fixture::new();
    fixture.two_ids();
    fixture.seed("fixture-project", "started-before-remote");
    let remote = fixture.sleeper("remote-project");
    let older = fixture.sleeper("fixture-project");
    let output = fixture.run("{\"session_id\":\"started-before-remote\"}\n", &[]);
    assert!(!fixture
        .lease("fixture-project", "started-before-remote")
        .exists());
    let text = stderr(&output);
    let remote_at = text
        .find("Stopped observer for project remote-project")
        .expect(&text);
    let older_at = text
        .find("Stopped observer for project fixture-project")
        .expect(&text);
    assert!(remote_at < older_at);
    assert_terminated(remote);
    assert_terminated(older);
}

#[test]
fn keeps_observers_while_a_lease_remains_under_an_older_id() {
    //! Observers keep running while another session holds a lease under an alias id.
    let fixture = Fixture::new();
    fixture.two_ids();
    fixture.seed("fixture-project", "older-one");
    fixture.seed("fixture-project", "older-two");
    let remote = fixture.sleeper("remote-project");
    let older = fixture.sleeper("fixture-project");
    let first = fixture.run("{\"session_id\":\"older-one\"}\n", &[]);
    assert!(!fixture.lease("fixture-project", "older-one").exists());
    assert!(fixture.lease("fixture-project", "older-two").exists());
    assert!(stderr(&first).contains(
        "[SessionEnd] Retained observer for project remote-project; 1 session lease(s) remain"
    ));
    assert!(fixture.pid_file("remote-project").exists());
    assert!(fixture.pid_file("fixture-project").exists());
    let second = fixture.run("{\"session_id\":\"older-two\"}\n", &[]);
    assert!(!fixture.lease("fixture-project", "older-two").exists());
    let text = stderr(&second);
    assert!(
        text.find("project remote-project after").unwrap()
            < text.find("project fixture-project after").unwrap()
    );
    assert_terminated(remote);
    assert_terminated(older);
}

#[test]
fn env_session_ids_back_up_malformed_stdin() {
    //! ECC_SESSION_ID and CLAUDE_SESSION_ID each serve as the fallback for malformed stdin.
    for key in ["ECC_SESSION_ID", "CLAUDE_SESSION_ID"] {
        let fixture = Fixture::new();
        fixture.seed("fixture-project", "env-session");
        fixture.run("{malformed payload\n", &[(key, "env-session")]);
        assert!(!fixture.lease("fixture-project", "env-session").exists());
    }
}

#[test]
fn payload_id_overrides_environment_ids() {
    //! The stdin session_id wins over ECC_SESSION_ID and CLAUDE_SESSION_ID.
    let fixture = Fixture::new();
    fixture.seed("fixture-project", "payload-session");
    fixture.seed("fixture-project", "ecc-session");
    fixture.run(
        "{\"session_id\":\"payload-session\",\"hook_event_name\":\"SessionStart\",\"source\":\"startup\"}",
        &[
            ("ECC_SESSION_ID", "ecc-session"),
            ("CLAUDE_SESSION_ID", "claude-session"),
        ],
    );
    assert!(!fixture.lease("fixture-project", "payload-session").exists());
    assert!(fixture.lease("fixture-project", "ecc-session").exists());
}

#[test]
fn lease_names_sanitize_path_characters_and_windows_reserved_ids() {
    //! Path characters collapse to dashes and Windows reserved ids gain a six-hex sha256 suffix.
    let fixture = Fixture::new();
    let digest = Sha256::digest(b"CON");
    let suffix: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    for (session, file) in [
        ("../session\\alpha:*?", "session-alpha".to_string()),
        ("CON", format!("CON-{}", &suffix[..6])),
    ] {
        fixture.seed("fixture-project", &file);
        fixture.run(&json!({"session_id": session}).to_string(), &[]);
        let dir = fixture
            .observer_dir("fixture-project")
            .join(".observer-sessions");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "{session}");
    }
}

#[test]
fn null_json_without_session_ids_skips_cleanup() {
    //! A null payload with no environment ids logs the skip and creates no lease directory.
    let fixture = Fixture::new();
    let output = fixture.run("null\n", &[]);
    assert!(
        stderr(&output).contains("[SessionEnd] No session ID available; skipping observer cleanup")
    );
    assert!(!fixture
        .observer_dir("fixture-project")
        .join(".observer-sessions")
        .exists());
}
