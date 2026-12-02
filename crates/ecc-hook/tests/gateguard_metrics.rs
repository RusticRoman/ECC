use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use ecc_hook::common::js::sha256_hex;
use ecc_hook::common::time::date_parse;
use ecc_hook::gateguard::metrics::{
    append_metrics, is_metrics_event, metrics_event, session_digest, MetricsInput, DECISIONS,
    METRICS_FILE_NAME, METRICS_MAX_BYTES,
};
use serde_json::{json, Value};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("gateguard-metrics-lib-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn now() -> i64 {
    date_parse("2026-09-01T10:00:00.000Z").unwrap() as i64
}

fn base<'a>() -> MetricsInput<'a> {
    MetricsInput {
        session_key: Some("sess-1"),
        tool: "Edit",
        decision: "deny",
        reason: Some("first-touch"),
        now: Some(now()),
        ..Default::default()
    }
}

fn line_count(path: &std::path::Path) -> usize {
    fs::read_to_string(path)
        .unwrap()
        .split('\n')
        .filter(|l| !l.is_empty())
        .count()
}

fn with(good: &Value, key: &str, value: Value) -> Value {
    let mut copy = good.clone();
    copy[key] = value;
    copy
}

/// Builds a schema 1 event with a 12-character session digest.
#[test]
fn builds_schema_1_event() {
    let profile = json!({"known": true, "language": "js", "touchesPublicSurface": true, "touchesData": false, "trivial": false, "extra": "x"});
    let event = metrics_event(&MetricsInput {
        cls: Some("code"),
        questions: Some(&["importers", "quote-instruction"]),
        sensitive: false,
        profile: Some(&profile),
        ..base()
    })
    .unwrap();
    let expected = json!({
        "v": 1,
        "ts": "2026-09-01T10:00:00.000Z",
        "session": &sha256_hex("sess-1")[..12],
        "tool": "Edit",
        "class": "code",
        "decision": "deny",
        "reason": "first-touch",
        "questions": ["importers", "quote-instruction"],
        "sensitive": false,
        "profile": {"known": true, "language": "js", "touchesPublicSurface": true, "touchesData": false, "trivial": false}
    });
    assert_eq!(event, expected);
    assert!(is_metrics_event(&event));
}

/// Returns null for unknown decisions or tools.
#[test]
fn null_for_unknown_decisions_or_tools() {
    assert_eq!(
        metrics_event(&MetricsInput {
            decision: "allow",
            ..base()
        }),
        None
    );
    assert_eq!(
        metrics_event(&MetricsInput {
            tool: "Read",
            ..base()
        }),
        None
    );
}

/// Drops any class, reason, question or language that is not a short code.
#[test]
fn drops_non_code_values() {
    let long = "x".repeat(100);
    let questions = ["importers", "/etc/passwd", long.as_str()];
    let profile = json!({"known": true, "language": "C:\\x"});
    let event = metrics_event(&MetricsInput {
        cls: Some("/src/app.js"),
        reason: Some("rm -rf /"),
        questions: Some(&questions),
        profile: Some(&profile),
        ..base()
    })
    .unwrap();
    assert_eq!(event["class"], Value::Null);
    assert_eq!(event["reason"], Value::Null);
    assert_eq!(event["questions"], json!(["importers"]));
    assert_eq!(event["profile"]["language"], Value::Null);
}

/// Records NotebookEdit decisions and the hard-linked reason codes.
#[test]
fn records_notebook_edit_and_hard_linked_reasons() {
    let event = metrics_event(&MetricsInput {
        tool: "NotebookEdit",
        reason: Some("hard-linked"),
        ..base()
    })
    .unwrap();
    assert_eq!(event["tool"], "NotebookEdit");
    assert_eq!(event["reason"], "hard-linked");
    assert!(is_metrics_event(&event));
    let sub = metrics_event(&MetricsInput {
        reason: Some("subagent-hard-linked"),
        ..base()
    })
    .unwrap();
    assert_eq!(sub["reason"], "subagent-hard-linked");
}

/// Keeps near-miss reason codes.
#[test]
fn keeps_near_miss_reason_codes() {
    let event = metrics_event(&MetricsInput {
        reason: Some("near-miss:out-of-scope"),
        ..base()
    })
    .unwrap();
    assert_eq!(event["reason"], "near-miss:out-of-scope");
}

/// Lists every decision the hook records.
#[test]
fn lists_every_decision() {
    let mut sorted = DECISIONS.to_vec();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        [
            "batch-deny",
            "cap",
            "credit",
            "deny",
            "destructive-deny",
            "pass",
            "pass-checked",
            "pass-exempt",
            "pass-subagent",
            "routine-deny",
            "routine-readonly",
            "sibling",
            "trivial"
        ]
    );
}

/// Rejects events with the wrong shape.
#[test]
fn rejects_wrong_shapes() {
    let good = metrics_event(&base()).unwrap();
    assert!(is_metrics_event(&good));
    let bad = [
        Value::Null,
        json!([]),
        with(&good, "v", json!(2)),
        with(&good, "session", json!("ABC")),
        with(&good, "decision", json!("allow")),
        with(&good, "tool", json!("Read")),
        with(&good, "reason", json!("/x")),
        with(&good, "class", json!("a b")),
        with(&good, "questions", json!(["ok", "/x"])),
        with(&good, "sensitive", json!("no")),
        with(&good, "ts", json!(5)),
    ];
    for value in &bad {
        assert!(!is_metrics_event(value), "{value}");
    }
}

/// Appends one line per event in a single write and rotates past the cap.
#[test]
fn appends_and_rotates_past_cap() {
    let tmp = TempDir::new();
    let dir = tmp.0.join("nested");
    let file = dir.join(METRICS_FILE_NAME);
    let rotated = dir.join(format!("{METRICS_FILE_NAME}.1"));
    let events = [
        metrics_event(&base()),
        None,
        metrics_event(&MetricsInput {
            decision: "credit",
            ..base()
        }),
    ];
    assert!(append_metrics(&dir, &events));
    assert_eq!(line_count(&file), 2);
    fs::write(&rotated, "old\n").unwrap();
    fs::write(&file, "x".repeat(METRICS_MAX_BYTES as usize)).unwrap();
    assert!(append_metrics(&dir, &[metrics_event(&base())]));
    assert_eq!(fs::metadata(&rotated).unwrap().len(), METRICS_MAX_BYTES);
    assert_eq!(line_count(&file), 1);
    assert!(!append_metrics(&dir, &[None]));
}

/// Rotates the file past 1 MiB and replaces the previous rotation.
#[test]
fn rotation_replaces_previous_rotation() {
    let tmp = TempDir::new();
    let file = tmp.0.join(METRICS_FILE_NAME);
    let rotated = tmp.0.join(format!("{METRICS_FILE_NAME}.1"));
    fs::write(&rotated, "stale\n").unwrap();
    let filler = format!("{}\n", json!({"v": 1, "filler": "x".repeat(200)}));
    fs::write(
        &file,
        filler.repeat((1024 * 1024usize).div_ceil(filler.len())),
    )
    .unwrap();
    let before = fs::metadata(&file).unwrap().len();
    assert!(before >= 1024 * 1024);
    assert!(append_metrics(&tmp.0, &[metrics_event(&base())]));
    assert_eq!(fs::metadata(&rotated).unwrap().len(), before);
    let text = fs::read_to_string(&file).unwrap();
    let lines: Vec<&str> = text.split('\n').filter(|l| !l.is_empty()).collect();
    assert_eq!(lines.len(), 1);
    let last: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(last["decision"], "deny");
}

/// Records a denial with schema, session hash, class, questions and profile.
#[test]
fn event_has_expected_keys_and_session_hash() {
    let profile = json!({"known": true, "language": "js", "touchesPublicSurface": false, "touchesData": false, "trivial": false});
    let event = metrics_event(&MetricsInput {
        session_key: Some("gateguard-metrics-session"),
        cls: Some("code"),
        questions: Some(&["local-callers", "quote-instruction"]),
        profile: Some(&profile),
        now: None,
        ..base()
    })
    .unwrap();
    let mut keys: Vec<&str> = event
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "class",
            "decision",
            "profile",
            "questions",
            "reason",
            "sensitive",
            "session",
            "tool",
            "ts",
            "v"
        ]
    );
    assert!(date_parse(event["ts"].as_str().unwrap()).is_some_and(|ms| !ms.is_nan()));
    assert_eq!(
        event["session"],
        sha256_hex("gateguard-metrics-session")[..12]
    );
    assert_eq!(
        session_digest(Some("gateguard-metrics-session")),
        sha256_hex("gateguard-metrics-session")[..12]
    );
    assert_eq!(event["profile"], profile);
}

/// Reports failure instead of throwing when the file cannot be written.
#[test]
fn reports_failure_when_file_is_a_directory() {
    let tmp = TempDir::new();
    fs::create_dir_all(tmp.0.join(METRICS_FILE_NAME)).unwrap();
    assert!(!append_metrics(&tmp.0, &[metrics_event(&base())]));
}

/// Never writes through a symlink in place of the metrics file.
#[test]
fn never_writes_through_symlink() {
    let tmp = TempDir::new();
    let victim = tmp.0.join("victim.txt");
    fs::write(&victim, "keep\n").unwrap();
    std::os::unix::fs::symlink(&victim, tmp.0.join(METRICS_FILE_NAME)).unwrap();
    assert!(!append_metrics(&tmp.0, &[metrics_event(&base())]));
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep\n");
    fs::write(&victim, "x".repeat(METRICS_MAX_BYTES as usize)).unwrap();
    assert!(!append_metrics(&tmp.0, &[metrics_event(&base())]));
    assert_eq!(
        fs::metadata(&victim).unwrap().len(),
        METRICS_MAX_BYTES,
        "a symlink is not rotated onto"
    );
}
