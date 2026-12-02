use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

static RUNS: AtomicUsize = AtomicUsize::new(0);

struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new() -> Sandbox {
        let dir = std::env::temp_dir().join(format!(
            "ecc-cost-tracker-{}-{}",
            std::process::id(),
            RUNS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("tmp")).unwrap();
        Sandbox { dir }
    }

    fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    fn tmp(&self) -> PathBuf {
        self.dir.join("tmp")
    }

    fn metrics(&self) -> PathBuf {
        self.home().join(".claude").join("metrics")
    }

    fn run(&self, input: &str, extra: &[(&str, &str)]) -> Output {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut command = Command::new(env!("CARGO_BIN_EXE_ecc-hook"));
        command
            .arg("stop:cost-tracker")
            .current_dir(self.home())
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.home())
            .env("TMPDIR", self.tmp())
            .env("TMP", self.tmp())
            .env("TEMP", self.tmp())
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
        output
    }

    fn transcript(&self, entries: &[Value]) -> String {
        let path = self.home().join("session.jsonl");
        let body: Vec<String> = entries.iter().map(Value::to_string).collect();
        std::fs::write(&path, body.join("\n") + "\n").unwrap();
        path.to_string_lossy().into_owned()
    }

    fn rows(&self) -> Vec<Value> {
        std::fs::read_to_string(self.metrics().join("costs.jsonl"))
            .unwrap()
            .trim()
            .split('\n')
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn row(&self) -> Value {
        let mut rows = self.rows();
        assert_eq!(rows.len(), 1);
        rows.remove(0)
    }

    fn price(&self, entries: &[Value]) -> Value {
        let transcript = self.transcript(entries);
        let output = self.run(
            &json!({"session_id": "pricing", "transcript_path": transcript}).to_string(),
            &[],
        );
        assert_eq!(output.status.code(), Some(0));
        self.row()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn assistant(model: Option<&str>, id: Option<&str>, usage: Value) -> Value {
    let mut message = json!({"usage": usage});
    if let Some(model) = model {
        message["model"] = json!(model);
    }
    if let Some(id) = id {
        message["id"] = json!(id);
    }
    json!({"type": "assistant", "message": message})
}

fn price_one(model: &str, usage: Value) -> f64 {
    let sandbox = Sandbox::new();
    sandbox.price(&[assistant(Some(model), Some("msg"), usage)])["estimated_cost_usd"]
        .as_f64()
        .unwrap()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn snapshot(metrics: &Path, session: &str) -> PathBuf {
    metrics
        .join("cost-snapshots")
        .join(format!("session-{session}.json"))
}

#[test]
fn passthrough_stdout_is_suppressed_under_the_launcher() {
    //! The hook exits 0 and the lifecycle launcher never echoes a passthrough payload.
    let sandbox = Sandbox::new();
    let input = json!({"model": "claude-sonnet-4-20250514", "usage": {"input_tokens": 100, "output_tokens": 50}});
    let output = sandbox.run(&input.to_string(), &[]);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn snapshot_publication_failure_keeps_jsonl_and_warns_once() {
    //! A blocked snapshot path still appends the JSONL row and warns once per persistent failure.
    let sandbox = Sandbox::new();
    std::fs::create_dir_all(snapshot(&sandbox.metrics(), "snapshot-failure")).unwrap();
    let input = json!({"session_id": "snapshot-failure"}).to_string();
    let first = sandbox.run(&input, &[]);
    assert_eq!(first.status.code(), Some(0));
    let rows = sandbox.rows();
    assert_eq!(rows.last().unwrap()["session_id"], "snapshot-failure");
    let stderr = String::from_utf8_lossy(&first.stderr);
    assert!(
        stderr.contains("[cost-snapshot] publication failed"),
        "{stderr}"
    );
    let second = sandbox.run(&input, &[]);
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&second.stderr), "");
}

#[test]
fn records_transcript_totals_and_mirrors_snapshot() {
    //! Transcript usage is summed into one row and the per-session snapshot mirrors it.
    let sandbox = Sandbox::new();
    let transcript = sandbox.transcript(&[
        json!({"type": "user", "message": {"content": "ignored"}}),
        assistant(
            Some("claude-sonnet-4-20250514"),
            None,
            json!({"input_tokens": 1000, "output_tokens": 500, "cache_creation_input_tokens": 200, "cache_read_input_tokens": 300}),
        ),
        json!({"notJsonShape": true}),
        assistant(
            Some("claude-opus-4-20250514"),
            None,
            json!({"input_tokens": 25, "output_tokens": 5}),
        ),
    ]);
    let output = sandbox.run(
        &json!({"session_id": "session-from-hook", "transcript_path": transcript}).to_string(),
        &[],
    );
    assert_eq!(output.status.code(), Some(0));
    let row = sandbox.row();
    assert_eq!(row["session_id"], "session-from-hook");
    assert_eq!(row["transcript_path"], transcript.as_str());
    assert_eq!(row["model"], "claude-opus-4-20250514");
    assert_eq!(row["input_tokens"], 1025);
    assert_eq!(row["output_tokens"], 505);
    assert_eq!(row["cache_write_tokens"], 200);
    assert_eq!(row["cache_read_tokens"], 300);
    assert!(row["timestamp"].as_str().is_some_and(|t| !t.is_empty()));
    assert!(row["estimated_cost_usd"].as_f64().unwrap() > 0.0);
    let snap: Value = serde_json::from_str(
        &std::fs::read_to_string(snapshot(&sandbox.metrics(), "session-from-hook")).unwrap(),
    )
    .unwrap();
    assert_eq!(snap["schema_version"], "ecc.cost-snapshot.v1");
    assert_eq!(snap["row"], row);
}

#[test]
fn counts_usage_once_per_message_id() {
    //! Lines sharing a message.id count their usage once.
    let sandbox = Sandbox::new();
    let shared = json!({"input_tokens": 1000, "output_tokens": 500, "cache_creation_input_tokens": 200, "cache_read_input_tokens": 300});
    let model = Some("claude-sonnet-4-20250514");
    let row = sandbox.price(&[
        assistant(model, Some("msg_01AAA"), shared.clone()),
        assistant(model, Some("msg_01AAA"), shared.clone()),
        assistant(model, Some("msg_01AAA"), shared),
        assistant(
            model,
            Some("msg_01BBB"),
            json!({"input_tokens": 25, "output_tokens": 5}),
        ),
    ]);
    assert_eq!(row["input_tokens"], 1025);
    assert_eq!(row["output_tokens"], 505);
    assert_eq!(row["cache_write_tokens"], 200);
    assert_eq!(row["cache_read_tokens"], 300);
}

#[test]
fn normalizes_negative_and_non_finite_usage() {
    //! Negative, non-numeric and overflowing usage totals are recorded as zero.
    let sandbox = Sandbox::new();
    let model = Some("claude-sonnet-4-20250514");
    let row = sandbox.price(&[
        assistant(
            model,
            Some("msg_invalid_usage"),
            json!({"input_tokens": -100, "output_tokens": "Infinity", "cache_creation_input_tokens": -20, "cache_read_input_tokens": "not-a-number"}),
        ),
        assistant(
            model,
            Some("msg_overflow_1"),
            json!({"input_tokens": 1e308, "output_tokens": 0}),
        ),
        assistant(
            model,
            Some("msg_overflow_2"),
            json!({"input_tokens": 1e308, "output_tokens": 0}),
        ),
    ]);
    for key in [
        "input_tokens",
        "output_tokens",
        "cache_write_tokens",
        "cache_read_tokens",
        "estimated_cost_usd",
    ] {
        assert_eq!(row[key].as_f64(), Some(0.0), "{key}");
    }
}

#[test]
fn empty_and_invalid_input_exit_cleanly() {
    //! Empty or unparseable stdin exits 0 without stdout.
    let sandbox = Sandbox::new();
    for input in ["", "not valid json {{{"] {
        let output = sandbox.run(input, &[]);
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn missing_usage_records_a_zero_row() {
    //! Input without a transcript still records a row with zero tokens and cost.
    let sandbox = Sandbox::new();
    let output = sandbox.run(
        &json!({"model": "claude-sonnet-4-20250514"}).to_string(),
        &[],
    );
    assert_eq!(output.status.code(), Some(0));
    let row = sandbox.row();
    assert_eq!(row["input_tokens"], 0);
    assert_eq!(row["output_tokens"], 0);
    assert_eq!(row["estimated_cost_usd"].as_f64(), Some(0.0));
}

#[test]
fn session_id_precedence() {
    //! ECC_SESSION_ID wins over CLAUDE_SESSION_ID, and input session_id wins when env ids are empty.
    let sandbox = Sandbox::new();
    let input = json!({"model": "claude-sonnet-4-20250514"}).to_string();
    sandbox.run(
        &input,
        &[
            ("ECC_SESSION_ID", "ecc-session-1234"),
            ("CLAUDE_SESSION_ID", "claude-session-9999"),
        ],
    );
    assert_eq!(sandbox.row()["session_id"], "ecc-session-1234");

    let other = Sandbox::new();
    other.run(
        &json!({"session_id": "hook-session-abc"}).to_string(),
        &[("ECC_SESSION_ID", ""), ("CLAUDE_SESSION_ID", "")],
    );
    assert_eq!(other.row()["session_id"], "hook-session-abc");
}

#[test]
fn fresh_harness_cost_wins_and_stale_is_ignored() {
    //! A harness cost cache under 300s old replaces the transcript estimate; an hour-old one does not.
    for (age, cost) in [(0u64, 1.23f64), (3600, 999.99)] {
        let sandbox = Sandbox::new();
        let transcript = sandbox.transcript(&[assistant(
            Some("claude-opus-4-20250514"),
            None,
            json!({"input_tokens": 10000, "output_tokens": 5000}),
        )]);
        std::fs::write(
            sandbox.tmp().join("harness-cost-harness.json"),
            json!({"ts": now_secs() - age, "cost_usd": cost}).to_string(),
        )
        .unwrap();
        sandbox.run(
            &json!({"session_id": "harness", "transcript_path": transcript}).to_string(),
            &[],
        );
        let row = sandbox.row();
        let recorded = row["estimated_cost_usd"].as_f64().unwrap();
        assert_eq!(row["input_tokens"], 10000);
        assert_eq!(row["output_tokens"], 5000);
        if age == 0 {
            assert_eq!(recorded, 1.23);
        } else {
            assert!(recorded > 0.0 && recorded < 1.0, "{recorded}");
        }
    }
}

#[test]
fn prices_model_generations() {
    //! Per-model rates match the documented pricing table.
    let mm = json!({"input_tokens": 1_000_000, "output_tokens": 1_000_000});
    assert_eq!(price_one("claude-sonnet-5", mm.clone()), 12.0);
    assert_eq!(
        price_one(
            "claude-sonnet-5",
            json!({"input_tokens": 1_000_000, "output_tokens": 1_000_000, "cache_creation_input_tokens": 1_000_000, "cache_read_input_tokens": 1_000_000})
        ),
        14.7
    );
    assert_eq!(
        price_one(
            "claude-sonnet-5",
            json!({"input_tokens": 1_000_000, "output_tokens": 1_000_000, "cache_creation_input_tokens": 1_000_000})
        ),
        14.5
    );
    assert_eq!(
        price_one(
            "claude-sonnet-5",
            json!({"input_tokens": 1_000_000, "output_tokens": 1_000_000, "cache_read_input_tokens": 1_000_000})
        ),
        12.2
    );
    assert_eq!(price_one("claude-sonnet-4-6", mm.clone()), 18.0);
    assert_eq!(price_one("claude-sonnet-5-20261001", mm.clone()), 12.0);
    assert_eq!(price_one("claude-sonnet-50", mm.clone()), 18.0);
    assert_eq!(price_one("claude-opus-4-20250514", mm.clone()), 90.0);
    assert_eq!(price_one("claude-opus-4-5-20251101", mm), 30.0);
}

#[test]
fn prices_5_5_generations_and_haiku_long_prompts_per_request() {
    //! Claude 5.5 rates, the Haiku 5.5 long-prompt tier and per-request model retention.
    let io = |input: u64, output: u64| json!({"input_tokens": input, "output_tokens": output});
    assert_eq!(price_one("claude-opus-5-5", io(1000, 1000)), 0.024);
    assert_eq!(price_one("claude-haiku-5-5", io(1000, 1000)), 0.0006);
    assert_eq!(price_one("claude-haiku-5-5", io(100000, 1000)), 0.0105);
    assert_eq!(price_one("claude-haiku-5-5", io(100001, 1000)), 0.052501);
    assert_eq!(price_one("claude-opus-5-50", io(1000, 1000)), 0.03);
    assert_eq!(price_one("claude-haiku-5-50", io(1000, 1000)), 0.006);
    let cache = json!({"cache_creation_input_tokens": 1000, "cache_read_input_tokens": 1000});
    assert_eq!(price_one("claude-opus-5-5", cache.clone()), 0.0052);
    assert_eq!(
        price_one(
            "claude-sonnet-5-5",
            json!({"cache_read_input_tokens": 1000})
        ),
        0.0001
    );
    assert_eq!(price_one("claude-haiku-5-5", cache), 0.000135);
    assert_eq!(
        price_one(
            "claude-haiku-5-5",
            json!({"input_tokens": 50000, "output_tokens": 1000, "cache_read_input_tokens": 50001})
        ),
        0.03
    );
    assert_eq!(
        price_one(
            "claude-haiku-5-5",
            json!({"input_tokens": 50000, "cache_creation_input_tokens": 50001})
        ),
        0.056251
    );
    for later_model in [None, Some("unknown")] {
        let row = Sandbox::new().price(&[
            assistant(Some("claude-haiku-5-5"), Some("duplicate"), io(500, 500)),
            assistant(later_model, Some("duplicate"), io(1000, 1000)),
            assistant(Some("claude-opus-5-5"), Some("other"), io(1000, 1000)),
        ]);
        assert_eq!(row["input_tokens"], 2000);
        assert_eq!(row["estimated_cost_usd"].as_f64(), Some(0.0246));
    }
    let first = assistant(Some("claude-haiku-5-5"), Some("first"), io(60000, 1000));
    let second = assistant(Some("claude-haiku-5-5"), Some("second"), io(60000, 1000));
    let row = Sandbox::new().price(&[first.clone(), first, second]);
    assert_eq!(row["input_tokens"], 120000);
    assert_eq!(row["estimated_cost_usd"].as_f64(), Some(0.013));
    let row = Sandbox::new().price(&[
        assistant(Some("claude-haiku-5-5"), None, io(1000, 1000)),
        assistant(Some("claude-opus-5-5"), None, io(1000, 1000)),
    ]);
    assert_eq!(row["estimated_cost_usd"].as_f64(), Some(0.0246));
}
