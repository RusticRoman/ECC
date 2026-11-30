use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use ecc_hook::hooks::llm_summary::llm_timeout_ms;
use serde_json::json;

const START: &str = "<!-- ECC:SUMMARY:START -->";
const END: &str = "<!-- ECC:SUMMARY:END -->";
const NOTICE: &str =
    "Your response above was stopped by a safety classifier \u{2014} this is not a tool or API error.";

static RUNS: AtomicUsize = AtomicUsize::new(0);

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "ecc-session-end-{}-{}",
            std::process::id(),
            RUNS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn sessions(&self) -> PathBuf {
        self.0.join(".claude").join("session-data")
    }

    fn transcript(&self, uuid: &str, lines: &[serde_json::Value]) -> PathBuf {
        let path = self.0.join(format!("{uuid}.jsonl"));
        let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, body).unwrap();
        path
    }

    fn empty_bin(&self) -> String {
        let bin = self.0.join("empty-bin");
        std::fs::create_dir_all(&bin).unwrap();
        bin.display().to_string()
    }

    fn session_files(&self, uuid: &str) -> Vec<PathBuf> {
        let suffix = format!("-{}-session.tmp", &uuid[uuid.len() - 8..].to_lowercase());
        let Ok(entries) = std::fs::read_dir(self.sessions()) else {
            return Vec::new();
        };
        entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(&suffix))
            .collect()
    }

    fn session(&self, uuid: &str) -> String {
        let files = self.session_files(uuid);
        assert_eq!(files.len(), 1, "expected one session file for {uuid}");
        std::fs::read_to_string(&files[0]).unwrap()
    }

    fn run(&self, input: &str, extra: &[(&str, &str)]) -> Output {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut command = Command::new(env!("CARGO_BIN_EXE_ecc-hook"));
        command
            .arg("stop:session-end")
            .current_dir(&self.0)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.0)
            .env("CLAUDE_PLUGIN_ROOT", &root)
            .env("ECC_PLUGIN_ROOT", &root)
            .env("ECC_HOOK_PROFILE", "standard")
            .env("ECC_AGENT_DATA_HOME", self.0.join(".claude"))
            .env("CLAUDE_CONFIG_DIR", self.0.join(".claude"))
            .env("CLAUDE_SESSION_ID", "")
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
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    fn run_transcript(&self, transcript: &Path, extra: &[(&str, &str)]) -> String {
        let input = json!({ "transcript_path": transcript }).to_string();
        String::from_utf8_lossy(&self.run(&input, extra).stderr).into_owned()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn user(text: &str) -> serde_json::Value {
    json!({ "type": "user", "content": text })
}

fn user_message(content: serde_json::Value) -> serde_json::Value {
    json!({ "type": "user", "message": { "role": "user", "content": content } })
}

fn summarize(uuid: &str, lines: &[serde_json::Value]) -> String {
    let home = Home::new();
    let transcript = home.transcript(uuid, lines);
    home.run_transcript(&transcript, &[]);
    home.session(uuid)
}

#[test]
fn drops_safety_classifier_notice() {
    //! A safety-classifier notice recorded as a user entry is not a summary task.
    let out = summarize(
        "3867aaaa-bbbb-4ccc-8ddd-eeeeeeee3867",
        &[
            user_message(json!("Refactor the config loader")),
            user_message(json!([{ "type": "text", "text": NOTICE }])),
        ],
    );
    assert!(out.contains("- Refactor the config loader"), "{out}");
    assert!(!out.contains("safety classifier"), "{out}");
}

#[test]
fn drops_long_classifier_notice() {
    //! The longer classifier notice is dropped while real user asks are kept.
    let long = format!("{NOTICE} The rest of it was withheld, and tool calls in it that had not finished did not run. Do not produce that content again, even reworded.");
    let out = summarize(
        "3867dddd-eeee-4fff-8aaa-bbbbbbbb3867",
        &[
            user_message(json!("Refactor the config loader")),
            user(&long),
            user("Why did this happen?"),
        ],
    );
    assert!(out.contains("- Refactor the config loader"), "{out}");
    assert!(out.contains("Why did this happen?"), "{out}");
    assert!(!out.contains("withheld"), "{out}");
    assert!(!out.contains("safety classifier"), "{out}");
}

#[test]
fn drops_classifier_notice_wrapped_across_lines() {
    //! A classifier notice wrapped across lines is still dropped.
    let wrapped = NOTICE.replace("safety classifier", "safety\nclassifier");
    let out = summarize(
        "3867eeee-ffff-4aaa-8bbb-cccccccc3867",
        &[user("Refactor the config loader"), user(&wrapped)],
    );
    assert!(out.contains("- Refactor the config loader"), "{out}");
    let squashed: String = out.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(!squashed.contains("safety classifier"), "{out}");
}

#[test]
fn notice_only_transcript_writes_no_summary_block() {
    //! A transcript holding only a classifier notice produces no summary block.
    let out = summarize("3867bbbb-cccc-4ddd-8eee-ffffffff3867", &[user(NOTICE)]);
    assert!(!out.contains(START), "{out}");
    assert!(!out.contains("safety classifier"), "{out}");
}

#[test]
fn keeps_user_message_quoting_the_notice() {
    //! A real user question that quotes the notice is kept.
    let text = "Why did I see \"Your response above was stopped by a safety classifier\" earlier?";
    let out = summarize("3867cccc-dddd-4eee-8fff-aaaaaaaa3867", &[user(text)]);
    assert!(out.contains(text), "{out}");
}

#[test]
fn preserves_dollar_sequences_when_rewriting_summary_block() {
    //! User text with $-sequences is written verbatim and the markers appear once each.
    let home = Home::new();
    let uuid = "abcdef12-3456-7890-abcd-ef0123456789";
    let text = "release $& fallback $$ done";
    let transcript = home.transcript(
        uuid,
        &[
            user_message(json!(text)),
            json!({ "type": "tool_use", "tool_name": "Edit", "tool_input": { "file_path": "/src/release.js" } }),
        ],
    );
    home.run_transcript(&transcript, &[]);
    let created = home.session_files(uuid);
    assert_eq!(created.len(), 1);
    let file = created[0].clone();
    std::fs::write(
        &file,
        format!("# Session: today\n**Date:** today\n---\n{START}\n## Session Summary\n\n### Tasks\n- old task\n{END}\n"),
    )
    .unwrap();
    home.run_transcript(&transcript, &[]);
    let out = std::fs::read_to_string(&file).unwrap();
    assert!(out.contains(&format!("- {text}")), "{out}");
    assert_eq!(out.matches(START).count(), 1, "{out}");
    assert_eq!(out.matches(END).count(), 1, "{out}");
}

#[test]
fn writes_session_for_multi_message_transcript() {
    //! A multi-message transcript writes a summary block, metadata and the latest task.
    let out = summarize(
        "11111111-2222-4333-8444-555555555555",
        &[
            user("Investigate the failing hook"),
            user("Add regression coverage"),
        ],
    );
    assert!(out.contains(START));
    assert!(out.contains(END));
    assert!(out.contains("**Last Updated:**"));
    assert!(out.contains("Add regression coverage"));
}

#[test]
fn writes_session_for_one_message_with_tool_activity() {
    //! One user message with tool activity creates a session file.
    summarize(
        "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
        &[
            user("Fix the configuration"),
            json!({ "type": "tool_use", "tool_name": "Edit", "tool_input": { "file_path": "/src/config.js" } }),
        ],
    );
}

#[test]
fn writes_session_for_one_message_without_tools() {
    //! A normal one-message prompt without tools stays resumable.
    summarize(
        "12345678-1234-4234-8234-123456789abc",
        &[user("Print the current version")],
    );
}

#[test]
fn summarizer_subprocess_creates_no_session() {
    //! The internal summarizer subprocess never creates a session file.
    let home = Home::new();
    let uuid = "fedcba98-7654-4321-8765-fedcba987654";
    let transcript = home.transcript(
        uuid,
        &[
            user_message(json!("Summarize the supplied conversation as concise markdown.")),
            json!({ "type": "assistant", "message": { "role": "assistant", "content": "## Summary\nThe hook behavior was reviewed." } }),
        ],
    );
    home.run_transcript(&transcript, &[("ECC_LLM_SUMMARY_SUBPROCESS", "1")]);
    assert!(home.session_files(uuid).is_empty());
}

#[test]
fn summarizer_subprocess_leaves_existing_session_untouched() {
    //! The internal summarizer subprocess changes neither content nor mtime of an existing session.
    let home = Home::new();
    let uuid = "99999999-8888-4777-8666-555555555555";
    let transcript = home.transcript(uuid, &[user("Internal summary request")]);
    std::fs::create_dir_all(home.sessions()).unwrap();
    let today = Command::new("date").arg("+%Y-%m-%d").output().unwrap();
    let today = String::from_utf8_lossy(&today.stdout).trim().to_string();
    let file = home
        .sessions()
        .join(format!("{today}-55555555-session.tmp"));
    let original =
        "# Session: preserved\n**Last Updated:** 09:00\n\n---\n\nUser-authored context\n";
    std::fs::write(&file, original).unwrap();
    let when = SystemTime::UNIX_EPOCH + Duration::from_millis(1_767_323_045_000);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(when)
        .unwrap();
    home.run_transcript(&transcript, &[("ECC_LLM_SUMMARY_SUBPROCESS", "1")]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), when);
}

#[test]
fn malformed_stdin_still_creates_placeholder_session() {
    //! Malformed stdin with a session id env still creates exactly one session file.
    let home = Home::new();
    home.run(
        "{not-json",
        &[
            ("CLAUDE_SESSION_ID", "fallback-session-12345678"),
            ("CLAUDE_TRANSCRIPT_PATH", ""),
        ],
    );
    let count = std::fs::read_dir(home.sessions())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with("-session.tmp"))
        .count();
    assert_eq!(count, 1);
}

#[test]
fn exhausted_lifecycle_budget_skips_llm() {
    //! An expired lifecycle deadline skips the LLM summary for insufficient time budget.
    assert_eq!(
        llm_timeout_ms(Some("1"), 1_700_000_000_000),
        Err("insufficient lifecycle time budget")
    );
}

#[test]
fn native_compact_budget_triggers_summary() {
    //! A native auto-compact window near its limit triggers the LLM summary with an 18% budget.
    for model in ["unknown-model", "claude-opus-4-5[1m]"] {
        let home = Home::new();
        let uuid = "12345678-1234-4234-8234-123456789abc";
        let transcript = home.transcript(
            uuid,
            &[
                user("Preserve this task before native compaction"),
                json!({ "type": "assistant", "message": { "model": model, "content": [], "usage": { "input_tokens": 330000 } } }),
            ],
        );
        let bin = home.empty_bin();
        let stderr = home.run_transcript(
            &transcript,
            &[
                ("ECC_CONTEXT_WINDOW_TOKENS", ""),
                ("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "400000"),
                ("ECC_LLM_SUMMARY_INTERVAL", "50"),
                ("ECC_LLM_SUMMARY_CONTEXT_THRESHOLD", "20"),
                ("ECC_SKIP_LLM_SUMMARY", ""),
                ("ECC_LLM_SUMMARY_SUBPROCESS", ""),
                ("PATH", &bin),
            ],
        );
        assert!(
            stderr.contains("LLM summary triggered (summary budget: 18%"),
            "{model}: {stderr}"
        );
        assert!(
            stderr.contains("LLM summary failed; falling back"),
            "{stderr}"
        );
        assert!(home
            .session(uuid)
            .contains("Preserve this task before native compaction"));
    }
}

#[test]
fn invalid_native_budget_does_not_trigger_summary() {
    //! An invalid native compact budget never triggers a summary from inferred capacity.
    for budget in ["200000tokens", "200000.5", "9007199254740992"] {
        let home = Home::new();
        let uuid = "12345678-1234-4234-8234-123456789abc";
        let transcript = home.transcript(
            uuid,
            &[
                user("Retain mechanical resume state with an invalid budget"),
                json!({ "type": "assistant", "message": { "model": "unknown-model", "content": [], "usage": { "input_tokens": 180000 } } }),
            ],
        );
        let bin = home.empty_bin();
        let stderr = home.run_transcript(
            &transcript,
            &[
                ("ECC_CONTEXT_WINDOW_TOKENS", ""),
                ("CLAUDE_CODE_AUTO_COMPACT_WINDOW", budget),
                ("ECC_LLM_SUMMARY_INTERVAL", "50"),
                ("ECC_LLM_SUMMARY_CONTEXT_THRESHOLD", "20"),
                ("ECC_SKIP_LLM_SUMMARY", ""),
                ("ECC_LLM_SUMMARY_SUBPROCESS", ""),
                ("PATH", &bin),
            ],
        );
        assert!(
            !stderr.contains("LLM summary triggered"),
            "{budget}: {stderr}"
        );
        assert!(home
            .session(uuid)
            .contains("Retain mechanical resume state with an invalid budget"));
    }
}

#[test]
fn explicit_llm_disable_is_logged_as_skipped() {
    //! ECC_SKIP_LLM_SUMMARY logs a skip, not a failure, and keeps mechanical resume state.
    let home = Home::new();
    let uuid = "12345678-1234-4234-8234-123456789abc";
    let transcript = home.transcript(uuid, &[user("Save context with LLM disabled")]);
    let bin = home.empty_bin();
    let stderr = home.run_transcript(
        &transcript,
        &[
            ("ECC_LLM_SUMMARY_INTERVAL", "1"),
            ("ECC_SKIP_LLM_SUMMARY", "1"),
            ("ECC_LLM_SUMMARY_SUBPROCESS", ""),
            ("PATH", &bin),
        ],
    );
    assert!(stderr.contains("LLM summary skipped (") && stderr.contains("ECC_SKIP_LLM_SUMMARY"));
    assert!(!stderr.contains("LLM summary failed"), "{stderr}");
    assert!(home
        .session(uuid)
        .contains("Save context with LLM disabled"));
}

#[test]
fn failing_summarizer_falls_back_to_mechanical_summary() {
    //! A failing summarizer CLI falls back to the mechanical summary and still saves the session.
    let home = Home::new();
    let uuid = "12345678-1234-4234-8234-123456789abc";
    let transcript = home.transcript(uuid, &[user("Persist after a failed summary")]);
    let bin = home.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(&claude, "#!/bin/sh\nexit 3\n").unwrap();
    let mut perms = std::fs::metadata(&claude).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
    std::fs::set_permissions(&claude, perms).unwrap();
    let path = bin.display().to_string();
    let stderr = home.run_transcript(
        &transcript,
        &[
            ("ECC_LLM_SUMMARY_INTERVAL", "1"),
            ("ECC_SKIP_LLM_SUMMARY", ""),
            ("ECC_LLM_SUMMARY_SUBPROCESS", ""),
            ("PATH", &path),
        ],
    );
    assert!(
        stderr.contains("LLM summary failed; falling back"),
        "{stderr}"
    );
    assert!(!stderr.contains("lifecycle runner failed"), "{stderr}");
    assert!(home
        .session(uuid)
        .contains("Persist after a failed summary"));
}
