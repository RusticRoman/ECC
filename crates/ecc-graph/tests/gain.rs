mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ecc_gain::{append, hooks_path, now_secs, project_of, Amount, Event, TestSel, SCHEMA};
use serde_json::Value;

const CALIBRATION: &str = r#"{"v":1,"date":"2026-12-03","model":"m","source":"s","graph":{"impact":{"input":1000,"output":2000,"cache_write":7000,"cache_read":40000},"callers":{"input":0,"output":0,"cache_write":0,"cache_read":0}},"hooks":{"pre:bash:dispatcher":40000}}"#;
const DAY_2026_12_08: u64 = 1_796_688_000;

struct Fx {
    repo: PathBuf,
    ledger: PathBuf,
    cal: PathBuf,
    home: PathBuf,
    project: String,
}

impl Fx {
    fn new(name: &str) -> Fx {
        let dir = common::tmp("gain", name);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        common::git_init(&repo);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let cal = dir.join("calibration.json");
        std::fs::write(&cal, CALIBRATION).unwrap();
        Fx {
            project: project_of(&repo),
            ledger: dir.join("ledger").join("gain.jsonl"),
            repo,
            cal,
            home,
        }
    }

    fn standard(name: &str) -> Fx {
        let fx = Fx::new(name);
        let ts = now_secs() - 60;
        for _ in 0..3 {
            fx.add("graph", "impact", ts, 1000, 0);
        }
        for _ in 0..2 {
            fx.add("graph", "callers", ts, 500, 0);
        }
        fx.add("graph", "refs", ts, 200, 0);
        fx.add("catch", "pre:bash:dispatcher", ts, 0, 0);
        for _ in 0..2 {
            fx.add("miss", "grep", ts, 2000, 0);
        }
        for _ in 0..4 {
            fx.add("hook", "pre:bash:dispatcher", ts, 0, 3000);
        }
        fx.add("hook", "post:dispatcher:async", ts, 0, 5000);
        fx
    }

    fn event(&self, tool: &str, kind: &str, ts: u64, tokens: u64, us: u64) -> Event {
        Event {
            v: SCHEMA,
            ts,
            tool: tool.into(),
            kind: kind.into(),
            project: self.project.clone(),
            session_id: "s1".into(),
            measured: Amount {
                tokens,
                us,
                calls: 1,
            },
            tests: None,
            ok: true,
        }
    }

    fn put(&self, e: &Event) {
        let path = if e.tool == "hook" {
            hooks_path(&self.ledger)
        } else {
            self.ledger.clone()
        };
        append(&path, e).unwrap();
    }

    fn add(&self, tool: &str, kind: &str, ts: u64, tokens: u64, us: u64) {
        self.put(&self.event(tool, kind, ts, tokens, us));
    }

    fn run_in(&self, cwd: &Path, args: &[&str], recording: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ecc-graph"))
            .arg("gain")
            .args(args)
            .current_dir(cwd)
            .env("HOME", &self.home)
            .env("ECC_GAIN", recording)
            .env("ECC_GAIN_LEDGER", &self.ledger)
            .env("ECC_GAIN_CALIBRATION", &self.cal)
            .env("GIT_CEILING_DIRECTORIES", cwd.parent().unwrap())
            .output()
            .unwrap()
    }

    fn json_in(&self, cwd: &Path, args: &[&str]) -> Value {
        let out = self.run_in(cwd, &[&["--json"], args].concat(), "1");
        assert_eq!(out.status.code(), Some(0), "{}", common::stdout(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        self.json_in(
            &self.repo,
            &[&["--all", "--model", "claude-opus-5-5"], args].concat(),
        )
    }
}

fn row<'a>(v: &'a Value, tool: &str, kind: &str) -> &'a Value {
    v["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["tool"] == tool && r["kind"] == kind)
        .unwrap_or_else(|| panic!("no row {tool} {kind}"))
}

fn assert_usd(v: &Value, expected: f64) {
    let got = v["totals"]["est_usd"].as_f64().unwrap();
    assert!((got - expected).abs() < 1e-9, "est_usd {got} != {expected}");
}

fn assert_fixture_totals(v: &Value) {
    let t = &v["totals"];
    assert_eq!(t["graph_queries"], 6);
    assert_eq!(t["graph_tokens_out"], 4200);
    assert_eq!(t["est_tokens_saved"], 150_000);
    assert_eq!(t["hook_us_measured"], 17_000);
    assert_eq!(t["hook_us_saved"], 160_000);
    assert_eq!(t["catches"], 1);
    assert_eq!(t["miss_count"], 2);
    assert_eq!(t["miss_tokens"], 4000);
    assert_usd(v, 0.261);
}

/// Fixture ledger produces the hand-computed totals with measured and estimated kept apart.
#[test]
fn fixture_totals() {
    let fx = Fx::standard("fixture_totals");
    assert_fixture_totals(&fx.json(&[]));
}

/// ECC_GAIN=0 stops writes only; the report still reads past events.
#[test]
fn report_reads_with_recording_off() {
    let fx = Fx::standard("recording_off");
    let out = fx.run_in(
        &fx.repo,
        &["--json", "--all", "--model", "claude-opus-5-5"],
        "0",
    );
    assert_eq!(out.status.code(), Some(0));
    assert_fixture_totals(&serde_json::from_slice(&out.stdout).unwrap());
}

/// A kind calibrated at equal cost shows an estimated saving of 0.
#[test]
fn seeded_zero_kind_shows_zero() {
    let fx = Fx::standard("seeded_zero");
    let v = fx.json(&[]);
    let callers = row(&v, "graph", "callers");
    assert_eq!(callers["has_estimate"], true);
    assert_eq!(callers["estimated_tokens"], 0);
}

/// A kind with no calibration key has no estimate: JSON null.
#[test]
fn uncalibrated_kind_has_no_estimate() {
    let fx = Fx::standard("uncalibrated");
    let v = fx.json(&[]);
    for r in [
        row(&v, "graph", "refs"),
        row(&v, "hook", "post:dispatcher:async"),
    ] {
        assert_eq!(r["has_estimate"], false);
        assert!(r["estimated_tokens"].is_null());
        assert!(r["estimated_us"].is_null());
    }
}

/// Default project is the cwd's repo; --all includes others; --project resolves symlinks.
#[test]
fn project_filter() {
    let fx = Fx::new("project_filter");
    let ts = now_secs() - 60;
    fx.add("graph", "impact", ts, 1000, 0);
    let mut other = fx.event("graph", "impact", ts, 1000, 0);
    other.project = "/elsewhere/other-repo".into();
    fx.put(&other);
    let own = fx.json_in(&fx.repo, &[]);
    assert_eq!(own["totals"]["graph_queries"], 1);
    let all = fx.json_in(&fx.repo, &["--all"]);
    assert_eq!(all["totals"]["graph_queries"], 2);
    let link = fx.home.join("repo-link");
    std::os::unix::fs::symlink(&fx.repo, &link).unwrap();
    let via = fx.json_in(&fx.home, &["--project", link.to_str().unwrap()]);
    assert_eq!(via["totals"]["graph_queries"], 1);
}

/// --since 7d drops an event 8 days old.
#[test]
fn since_filter() {
    let fx = Fx::new("since_filter");
    let now = now_secs();
    fx.add("graph", "impact", now - 8 * 86_400, 1000, 0);
    fx.add("graph", "impact", now - 86_400, 1000, 0);
    let v = fx.json(&["--since", "7d"]);
    assert_eq!(v["totals"]["graph_queries"], 1);
}

/// --since YYYY-MM-DD starts at that UTC midnight.
#[test]
fn since_date_form() {
    let fx = Fx::new("since_date");
    fx.add("graph", "impact", DAY_2026_12_08 - 1, 1000, 0);
    fx.add("graph", "impact", DAY_2026_12_08, 1000, 0);
    let v = fx.json(&["--since", "2026-12-08"]);
    assert_eq!(v["totals"]["graph_queries"], 1);
}

/// History has one row per UTC day, oldest first.
#[test]
fn history_rows_per_utc_day() {
    let fx = Fx::new("history_days");
    fx.add("graph", "impact", DAY_2026_12_08, 1000, 0);
    fx.add("graph", "impact", DAY_2026_12_08 - 1, 1000, 0);
    fx.add("graph", "refs", DAY_2026_12_08 + 3600, 1000, 0);
    let v = fx.json(&["--history"]);
    let h = v["history"].as_array().unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!(h[0][0], "2026-12-07");
    assert_eq!(h[0][1]["graph_queries"], 1);
    assert_eq!(h[1][0], "2026-12-08");
    assert_eq!(h[1][1]["graph_queries"], 2);
}

/// tests-for rows sum selected and total tests and carry no time estimate.
#[test]
fn tests_for_shows_counts() {
    let fx = Fx::new("tests_for");
    let ts = now_secs() - 60;
    for (selected, total) in [(3, 10), (1, 10)] {
        let mut e = fx.event("graph", "tests-for", ts, 100, 0);
        e.tests = Some(TestSel { selected, total });
        fx.put(&e);
    }
    let v = fx.json(&[]);
    let r = row(&v, "graph", "tests-for");
    assert_eq!(r["tests_selected"], 4);
    assert_eq!(r["tests_total"], 20);
    assert_eq!(r["has_estimate"], false);
    assert!(r["estimated_us"].is_null());
}

/// Text output labels measured and estimated figures and prints the calibration date.
#[test]
fn text_labels_measured_and_estimated() {
    let fx = Fx::standard("text_labels");
    let out = fx.run_in(&fx.repo, &["--all"], "1");
    assert_eq!(out.status.code(), Some(0));
    let text = common::stdout(&out);
    assert!(
        text.contains("Measured") && text.contains("Estimated"),
        "{text}"
    );
    let line = |prefix: &str| {
        text.lines()
            .find(|l| l.starts_with(prefix))
            .unwrap_or_else(|| panic!("no {prefix} line in {text}"))
            .to_string()
    };
    assert!(line("Tokens saved:").contains("est."));
    assert!(line("Est. value").contains('$'));
    assert!(text.contains("2026-12-03"));
    let refs = text
        .lines()
        .find(|l| l.contains("graph refs"))
        .expect("refs row");
    assert!(refs.trim_end().ends_with(" -"), "{refs}");
}

/// --model prices the calibrated tokens at that model's rates.
#[test]
fn model_flag_changes_price() {
    let fx = Fx::standard("model_flag");
    let v = fx.json_in(&fx.repo, &["--all", "--model", "claude-fable-5-2"]);
    assert_usd(&v, 0.7125);
}

/// A missing ledger prints one no-events line, or an empty JSON report, and exits 0.
#[test]
fn empty_ledger_text_and_json() {
    let fx = Fx::new("empty_ledger");
    let out = fx.run_in(&fx.repo, &[], "1");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(common::stdout(&out), "[ecc-gain] no events yet\n");
    let v = fx.json_in(&fx.repo, &[]);
    assert_eq!(v["rows"], Value::Array(Vec::new()));
    assert_eq!(v["totals"]["graph_queries"], 0);
}

/// An unreadable ledger line is counted in skipped_lines.
#[test]
fn skipped_lines_reported() {
    let fx = Fx::new("skipped_lines");
    fx.add("graph", "impact", now_secs() - 60, 1000, 0);
    let mut text = std::fs::read_to_string(&fx.ledger).unwrap();
    text.push_str("not json\n");
    std::fs::write(&fx.ledger, text).unwrap();
    let v = fx.json(&[]);
    assert_eq!(v["skipped_lines"], 1);
    assert_eq!(v["totals"]["graph_queries"], 1);
}

/// An unusable calibration override falls back to the built-in file and exits 0.
#[test]
fn calibration_bad_file_falls_back() {
    let fx = Fx::standard("calibration_fallback");
    std::fs::write(&fx.cal, "{").unwrap();
    let out = fx.run_in(&fx.repo, &["--json", "--all"], "1");
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stderr).contains("[ecc-gain]"));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let builtin: Value = serde_json::from_str(include_str!("../calibration.json")).unwrap();
    assert_eq!(v["calibration_date"], builtin["date"]);
    assert_eq!(v["calibration_source"], builtin["source"]);
    assert_eq!(v["totals"]["graph_queries"], 6);
}

fn query_events(name: &str, args: &[&str]) -> (Output, Vec<Event>) {
    let root = common::indexed("gain", name);
    let ledger = common::tmp("gain", &format!("{name}_ledger")).join("gain.jsonl");
    let out = common::runner(&[])
        .apply(&mut Command::new(env!("CARGO_BIN_EXE_ecc-graph")))
        .args(args)
        .current_dir(&root)
        .env("GIT_CEILING_DIRECTORIES", root.parent().unwrap())
        .env("ECC_GAIN", "1")
        .env("ECC_GAIN_LEDGER", &ledger)
        .output()
        .unwrap();
    let mut events = Vec::new();
    ecc_gain::read(&ledger, |e| events.push(e));
    (out, events)
}

/// A callers query writes one graph event whose tokens are its stdout bytes / 4.
#[test]
fn query_records_event() {
    let (out, events) = query_events("query_event", &["callers", "alpha::session_items"]);
    assert_eq!(out.status.code(), Some(0), "{}", common::stdout(&out));
    assert_eq!(events.len(), 1, "{events:?}");
    let e = &events[0];
    assert_eq!((e.tool.as_str(), e.kind.as_str()), ("graph", "callers"));
    assert_eq!(e.measured.tokens, out.stdout.len() as u64 / 4);
    assert_eq!(e.measured.calls, 1);
    assert!(e.ok);
}

/// tests-for records the number of tests it printed as tests.selected.
#[test]
fn query_tests_for_records_counts() {
    let (out, events) = query_events("query_tests_for", &["tests-for", "beta::only_tested"]);
    assert_eq!(out.status.code(), Some(0), "{}", common::stdout(&out));
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].kind, "tests-for");
    let t = events[0].tests.expect("tests recorded");
    assert_eq!(t.selected, 1);
    assert!(t.total >= t.selected, "{t:?}");
}

/// A query for an unknown symbol writes one event with ok false.
#[test]
fn query_failure_records_not_ok() {
    let (out, events) = query_events("query_failure", &["callers", "no_such_symbol_xyz"]);
    assert_ne!(out.status.code(), Some(0));
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(!events[0].ok);
}
