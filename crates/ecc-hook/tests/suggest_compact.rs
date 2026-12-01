#[path = "support/native.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use support::{additional_context, run_hook, Run, TempDir};

const HOOK: &str = "pre:edit-write:suggest-compact";
const SESSION: &str = "test-compact";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

struct Fixture {
    tmp: TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        Fixture {
            tmp: TempDir::new("suggest-compact"),
        }
    }

    fn dir(&self) -> &Path {
        self.tmp.path()
    }

    fn counter(&self, session: &str) -> PathBuf {
        self.dir().join(format!("claude-tool-count-{session}"))
    }

    fn bucket(&self, session: &str) -> PathBuf {
        self.dir().join(format!("claude-context-bucket-{session}"))
    }

    fn run_input(&self, input: &str, extra: &[(&str, &str)]) -> Run {
        let dir = self.dir().to_str().unwrap();
        let mut env = vec![
            ("TMPDIR", dir),
            ("TMP", dir),
            ("TEMP", dir),
            ("ECC_CONTEXT_WINDOW_TOKENS", ""),
            ("CLAUDE_CODE_AUTO_COMPACT_WINDOW", ""),
        ];
        env.extend_from_slice(extra);
        run_hook(HOOK, input.as_bytes(), self.dir(), self.dir(), &env)
    }

    fn run(&self, extra: &[(&str, &str)]) -> Run {
        let mut env = vec![("CLAUDE_SESSION_ID", SESSION)];
        env.extend_from_slice(extra);
        self.run_input("{}", &env)
    }

    fn run_transcript(&self, transcript: &Path, extra: &[(&str, &str)]) -> Run {
        let input = json!({ "session_id": SESSION, "transcript_path": transcript }).to_string();
        self.run_input(&input, extra)
    }

    fn count(&self, session: &str) -> i64 {
        std::fs::read_to_string(self.counter(session))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    fn seed(&self, value: &str) {
        std::fs::write(self.counter(SESSION), value).unwrap();
    }

    fn transcript(&self, tokens: u64, model: &str) -> PathBuf {
        let path = self.dir().join("transcript.jsonl");
        write_tokens(&path, tokens, model);
        path
    }
}

fn write_tokens(path: &Path, tokens: u64, model: &str) {
    let record = json!({
        "type": "assistant",
        "message": {
            "model": model,
            "usage": { "input_tokens": tokens, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0, "output_tokens": 50 }
        }
    });
    std::fs::write(path, format!("{record}\n")).unwrap();
}

fn age(path: &Path, ago: Duration) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - ago).unwrap();
}

#[test]
fn counter_creates_increments_and_isolates_sessions() {
    //! The counter starts at 1, increments per run, is kept per session and falls back to the "default" session.
    let fx = Fixture::new();
    let first = fx.run(&[]);
    assert_eq!(first.status, 0);
    assert_eq!(fx.count(SESSION), 1);
    fx.run(&[]);
    fx.run(&[]);
    assert_eq!(fx.count(SESSION), 3);

    fx.run_input("{}", &[("CLAUDE_SESSION_ID", "compact-b")]);
    assert_eq!(fx.count("compact-b"), 1);
    assert_eq!(fx.count(SESSION), 3);

    let fallback = fx.run_input("{}", &[("CLAUDE_SESSION_ID", "")]);
    assert_eq!(fallback.status, 0);
    assert_eq!(fx.count("default"), 1);
}

#[test]
fn counter_resets_on_bad_content_and_honours_boundary() {
    //! Corrupt, empty or out-of-range counters reset to 1; 999999 increments to the valid boundary 1000000.
    let fx = Fixture::new();
    for bad in ["not-a-number", "9999999", "", "1000001"] {
        fx.seed(bad);
        assert_eq!(fx.run(&[]).status, 0);
        assert_eq!(fx.count(SESSION), 1, "{bad:?}");
    }
    fx.seed("999999");
    fx.run(&[("COMPACT_THRESHOLD", "3")]);
    assert_eq!(fx.count(SESSION), 1_000_000);
}

#[test]
fn threshold_and_interval_suggestions() {
    //! The count signal fires at the threshold and every 25 calls after, through stdout JSON and stderr, and stays silent before.
    let fx = Fixture::new();
    fx.run(&[("COMPACT_THRESHOLD", "3")]);
    fx.run(&[("COMPACT_THRESHOLD", "3")]);
    let at = fx.run(&[("COMPACT_THRESHOLD", "3")]);
    assert!(at.stderr.contains("3 tool calls reached"), "{}", at.stderr);

    let fx = Fixture::new();
    fx.run(&[("COMPACT_THRESHOLD", "5")]);
    let before = fx.run(&[("COMPACT_THRESHOLD", "5")]);
    assert_eq!(before.status, 0);
    assert!(
        !before.stderr.contains("StrategicCompact"),
        "{}",
        before.stderr
    );
    assert_eq!(before.stdout.trim(), "");

    fx.seed("27");
    let interval = fx.run(&[("COMPACT_THRESHOLD", "3")]);
    assert_eq!(interval.status, 0);
    assert!(
        interval.stderr.contains("28 tool calls"),
        "{}",
        interval.stderr
    );
    assert!(additional_context(&interval.stdout).contains("28 tool calls"));

    fx.seed("49");
    let default = fx.run(&[]);
    assert_eq!(default.status, 0);
    assert!(
        default.stderr.contains("[StrategicCompact]"),
        "{}",
        default.stderr
    );
    assert!(additional_context(&default.stdout).contains("50 tool calls reached"));
}

#[test]
fn compact_threshold_parsing() {
    //! Invalid, zero and over-max COMPACT_THRESHOLD fall back to 50; 10000 is accepted; 3.5 parses to 3.
    let fx = Fixture::new();
    for value in ["-5", "abc", "0", "10001"] {
        fx.seed("49");
        let result = fx.run(&[("COMPACT_THRESHOLD", value)]);
        assert!(
            result.stderr.contains("50 tool calls reached"),
            "{value}: {}",
            result.stderr
        );
    }
    fx.seed("9999");
    let max = fx.run(&[("COMPACT_THRESHOLD", "10000")]);
    assert!(
        max.stderr.contains("10000 tool calls reached"),
        "{}",
        max.stderr
    );

    fx.seed("49");
    let float = fx.run(&[("COMPACT_THRESHOLD", "3.5")]);
    assert_eq!(float.status, 0);
    assert!(
        !float.stderr.contains("StrategicCompact"),
        "{}",
        float.stderr
    );
}

#[test]
fn sweep_removes_only_stale_state_files() {
    //! Counter and bucket files older than the TTL are swept; fresh, boundary, active and unrelated files survive.
    let fx = Fixture::new();
    let stale = fx.counter("stale");
    let stale_bucket = fx.bucket("stale-bucket");
    let fresh = fx.counter("fresh");
    let boundary = fx.counter("boundary");
    let unrelated = fx.dir().join("unrelated.tmp");
    for (path, ago) in [
        (&stale, 30 * DAY),
        (&stale_bucket, 30 * DAY),
        (&fresh, 5 * DAY),
        (&boundary, 14 * DAY - Duration::from_secs(2)),
        (&unrelated, 60 * DAY),
    ] {
        std::fs::write(path, "1").unwrap();
        age(path, ago);
    }
    fx.seed("7");
    age(&fx.counter(SESSION), 30 * DAY);

    assert_eq!(fx.run(&[]).status, 0);
    assert!(!stale.exists());
    assert!(!stale_bucket.exists());
    assert!(fresh.exists());
    assert!(boundary.exists());
    assert!(unrelated.exists());
    assert_eq!(fx.count(SESSION), 8);
}

#[test]
fn sweep_ttl_env() {
    //! COMPACT_STATE_TTL_DAYS=3 sweeps a 5-day-old file; 0, -5 and abc fall back to 14 days.
    let fx = Fixture::new();
    let target = fx.counter("ttl");
    std::fs::write(&target, "1").unwrap();
    for bad in ["0", "-5", "abc"] {
        age(&target, 5 * DAY);
        assert_eq!(fx.run(&[("COMPACT_STATE_TTL_DAYS", bad)]).status, 0);
        assert!(target.exists(), "{bad}");
    }
    age(&target, 5 * DAY);
    assert_eq!(fx.run(&[("COMPACT_STATE_TTL_DAYS", "3")]).status, 0);
    assert!(!target.exists());
}

#[test]
fn context_signal_reports_tokens_and_buckets() {
    //! Usage over the context threshold yields one reminder per bucket, without a percentage for an assumed window.
    let fx = Fixture::new();
    let transcript = fx.transcript(170_000, "claude-sonnet-4-6");
    let first = fx.run_transcript(&transcript, &[]);
    assert_eq!(first.status, 0);
    let context = additional_context(&first.stdout);
    assert!(context.contains("Context ~170k tokens"), "{context}");
    assert!(!context.contains("% of"), "{context}");
    let second = fx.run_transcript(&transcript, &[]);
    assert_eq!(second.stdout.trim(), "");

    write_tokens(&transcript, 230_000, "claude-sonnet-4-6[1m]");
    let grown = fx.run_transcript(&transcript, &[("COMPACT_CONTEXT_THRESHOLD", "160000")]);
    assert!(
        grown.stdout.contains("Context ~230k tokens"),
        "{}",
        grown.stdout
    );
}

#[test]
fn context_signal_reads_usage_at_tail_boundary() {
    //! A usage line aligned with the 256 KiB tail boundary still fires and records bucket 0.
    let fx = Fixture::new();
    let transcript = fx.transcript(170_000, "claude-sonnet-4-6");
    let usage_line = std::fs::read_to_string(&transcript).unwrap();
    let tool_result = json!({ "type": "user", "message": { "content": "" } }).to_string();
    let padding = 256 * 1024 - (usage_line.len() + tool_result.len() + 1);
    let padded =
        json!({ "type": "user", "message": { "content": "x".repeat(padding) } }).to_string();
    std::fs::write(&transcript, format!("{{}}\n{usage_line}{padded}\n")).unwrap();
    let result = fx.run_transcript(&transcript, &[("COMPACT_CONTEXT_THRESHOLD", "160000")]);
    assert_eq!(result.status, 0);
    assert!(additional_context(&result.stdout).contains("Context ~170k tokens"));
    assert_eq!(
        std::fs::read_to_string(fx.bucket(SESSION)).unwrap().trim(),
        "0"
    );
}

#[test]
fn context_threshold_overrides_and_silence() {
    //! Below-threshold, zero-threshold, malformed transcripts and inferred 1M windows stay silent; a lower override fires.
    let fx = Fixture::new();
    let below = fx.transcript(100_000, "claude-sonnet-4-6");
    assert_eq!(fx.run_transcript(&below, &[]).stdout.trim(), "");

    let fx = Fixture::new();
    let small = fx.transcript(1500, "claude-sonnet-4-6");
    let fired = fx.run_transcript(&small, &[("COMPACT_CONTEXT_THRESHOLD", "1000")]);
    assert!(
        fired.stdout.contains("Context ~2k tokens"),
        "{}",
        fired.stdout
    );

    let fx = Fixture::new();
    let disabled = fx.transcript(170_000, "claude-sonnet-4-6");
    assert_eq!(
        fx.run_transcript(&disabled, &[("COMPACT_CONTEXT_THRESHOLD", "0")])
            .stdout
            .trim(),
        ""
    );

    let fx = Fixture::new();
    let inferred = fx.transcript(230_000, "claude-opus-4-5");
    assert_eq!(
        fx.run_transcript(&inferred, &[("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "786432")])
            .stdout
            .trim(),
        ""
    );

    let fx = Fixture::new();
    let broken = fx.dir().join("broken.jsonl");
    std::fs::write(&broken, "this is not json\n{broken").unwrap();
    let result = fx.run_transcript(&broken, &[]);
    assert_eq!(result.status, 0);
    assert_eq!(result.stdout.trim(), "");
}

#[test]
fn large_window_threshold() {
    //! [1m] models use the 250k default: 230k stays silent and 260k reports 26% of the 1M window.
    let fx = Fixture::new();
    let transcript = fx.transcript(230_000, "claude-opus-4-5[1m]");
    let silent = fx.run_transcript(
        &transcript,
        &[("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "786432")],
    );
    assert_eq!(silent.stdout.trim(), "");
    write_tokens(&transcript, 260_000, "claude-opus-4-5[1m]");
    let fired = fx.run_transcript(
        &transcript,
        &[("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "786432")],
    );
    assert!(
        fired.stdout.contains("26% of 1M window"),
        "{}",
        fired.stdout
    );
}

#[test]
fn native_budget_caps_default_threshold() {
    //! Only a smaller safe-integer native budget caps the default reminder; explicit thresholds stay authoritative.
    for (native, explicit, remind) in [
        ("200000", "", true),
        ("200000tokens", "", false),
        ("200000.5", "", false),
        ("9007199254740992", "", false),
        ("2000000", "", false),
        ("200000", "250000", false),
        ("200000", "100000", true),
        ("200000", "0", false),
    ] {
        let fx = Fixture::new();
        let transcript = fx.transcript(180_000, "claude-opus-4-5[1m]");
        let result = fx.run_transcript(
            &transcript,
            &[
                ("CLAUDE_CODE_AUTO_COMPACT_WINDOW", native),
                ("COMPACT_CONTEXT_THRESHOLD", explicit),
                ("COMPACT_THRESHOLD", "50"),
            ],
        );
        assert_eq!(result.status, 0, "{}", result.stderr);
        if remind {
            assert!(
                result.stdout.contains("18% of 1M window"),
                "{native}/{explicit}: {}",
                result.stdout
            );
        } else {
            assert_eq!(result.stdout.trim(), "", "{native}/{explicit}");
        }
    }
}

#[test]
fn both_signals_share_one_payload() {
    //! A missing transcript keeps the count signal, and when both signals fire stdout is exactly one JSON line with both.
    let fx = Fixture::new();
    fx.seed("49");
    let missing = fx.run_transcript(&fx.dir().join("missing.jsonl"), &[]);
    assert_eq!(missing.status, 0);
    assert!(
        missing.stdout.contains("50 tool calls reached"),
        "{}",
        missing.stdout
    );

    let fx = Fixture::new();
    fx.seed("49");
    let transcript = fx.transcript(170_000, "claude-sonnet-4-6");
    let result = fx.run_transcript(&transcript, &[]);
    let lines: Vec<&str> = result.stdout.trim().split('\n').collect();
    assert_eq!(lines.len(), 1, "{}", result.stdout);
    let parsed: Value = serde_json::from_str(lines[0]).unwrap();
    let context = parsed["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(context.contains("Context ~170k tokens"), "{context}");
    assert!(context.contains("50 tool calls reached"), "{context}");
}

#[test]
fn context_gate_deference() {
    //! An enforcing context gate silences both signals in its band; the advisory default and ECC_CONTEXT_GATE_PCT=0 restore them.
    let fx = Fixture::new();
    let transcript = fx.transcript(190_000, "claude-sonnet-4-6");
    let enforced = fx.run_transcript(&transcript, &[("ECC_CONTEXT_GATE_MODE", "enforce")]);
    assert_eq!(enforced.status, 0);
    assert_eq!(enforced.stdout.trim(), "");

    let fx = Fixture::new();
    let transcript = fx.transcript(190_000, "claude-sonnet-4-6");
    let advisory = fx.run_transcript(&transcript, &[]);
    assert!(
        advisory.stdout.contains("Context ~190k tokens"),
        "{}",
        advisory.stdout
    );

    let fx = Fixture::new();
    let transcript = fx.transcript(190_000, "claude-sonnet-4-6");
    let disabled = fx.run_transcript(
        &transcript,
        &[
            ("ECC_CONTEXT_GATE_MODE", "enforce"),
            ("ECC_CONTEXT_GATE_PCT", "0"),
        ],
    );
    assert!(
        disabled.stdout.contains("Context ~190k tokens"),
        "{}",
        disabled.stdout
    );

    for (pct, fires) in [(None, false), (Some("0"), true)] {
        let fx = Fixture::new();
        let transcript = fx.transcript(190_000, "claude-sonnet-4-6");
        fx.seed("49");
        std::fs::write(fx.bucket(SESSION), "1000000").unwrap();
        let mut env = vec![("ECC_CONTEXT_GATE_MODE", "enforce")];
        if let Some(pct) = pct {
            env.push(("ECC_CONTEXT_GATE_PCT", pct));
        }
        let result = fx.run_transcript(&transcript, &env);
        assert_eq!(result.status, 0);
        if fires {
            assert!(
                result.stdout.contains("50 tool calls reached"),
                "{}",
                result.stdout
            );
        } else {
            assert_eq!(result.stdout.trim(), "");
            assert!(
                !result.stderr.contains("50 tool calls reached"),
                "{}",
                result.stderr
            );
        }
    }
}
