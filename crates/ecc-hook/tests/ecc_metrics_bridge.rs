mod support;

use std::fs;
use std::path::PathBuf;

use serde_json::{json, Value};
use support::{run_hook, Run, TempDir};

use ecc_hook::common::js::Json;
use ecc_hook::hooks::cost_snapshot::{append_row, snapshot_path};
use ecc_hook::hooks::ecc_metrics_bridge::{extract_file_paths, hash_tool_call};
use ecc_hook::Env;

const SYNC: &str = "post:dispatcher:sync";
const ONLY_BRIDGE: &str = "post:session-activity-tracker,post:ecc-context-monitor";

fn obj(value: Value) -> Json {
    Json::parse(&value.to_string()).unwrap()
}

fn hash(tool: &str, input: Value) -> String {
    hash_tool_call(tool, &obj(input))
}

struct Sandbox {
    root: TempDir,
}

impl Sandbox {
    fn new() -> Sandbox {
        let root = TempDir::new("metrics-bridge");
        fs::create_dir_all(root.path().join("tmp")).unwrap();
        fs::create_dir_all(root.path().join("data/metrics")).unwrap();
        Sandbox { root }
    }

    fn metrics(&self) -> PathBuf {
        self.root.path().join("data/metrics")
    }

    fn tmp(&self) -> PathBuf {
        self.root.path().join("tmp")
    }

    fn write_costs(&self, rows: &[String]) {
        fs::write(
            self.metrics().join("costs.jsonl"),
            format!("{}\n", rows.join("\n")),
        )
        .unwrap();
    }

    fn run_raw(&self, raw: &str) -> Run {
        let tmp = self.tmp().display().to_string();
        run_hook(
            SYNC,
            raw.as_bytes(),
            self.root.path(),
            &self.root.path().join("home"),
            &[("TMPDIR", &tmp), ("ECC_DISABLED_HOOKS", ONLY_BRIDGE)],
        )
    }

    fn run(&self, session: &str) -> Run {
        self.run_raw(
            &json!({
                "hook_event_name": "PostToolUse",
                "session_id": session,
                "tool_name": "Read",
                "tool_input": { "file_path": "a.txt" }
            })
            .to_string(),
        )
    }

    fn bridge(&self, session: &str) -> Value {
        let text = fs::read_to_string(self.tmp().join(format!("ecc-metrics-{session}.json")))
            .unwrap_or_else(|e| panic!("bridge for {session} missing: {e}"));
        serde_json::from_str(&text).unwrap()
    }

    fn bridge_files(&self) -> Vec<String> {
        fs::read_dir(self.tmp())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("ecc-metrics-") && !n.contains("cost-warnings"))
            .collect()
    }
}

fn row(session: &str, cost: f64, input: u64, output: u64) -> String {
    json!({
        "session_id": session,
        "estimated_cost_usd": cost,
        "input_tokens": input,
        "output_tokens": output
    })
    .to_string()
}

fn assert_cost(bridge: &Value, cost: f64, input: u64, output: u64) {
    assert_eq!(bridge["total_cost_usd"].as_f64(), Some(cost), "{bridge}");
    assert_eq!(
        bridge["total_input_tokens"].as_u64(),
        Some(input),
        "{bridge}"
    );
    assert_eq!(
        bridge["total_output_tokens"].as_u64(),
        Some(output),
        "{bridge}"
    );
}

#[test]
fn hash_is_eight_hex_chars() {
    //! hashToolCall returns an 8 character lowercase hex string.
    let h = hash("Bash", json!({ "command": "ls" }));
    assert_eq!(h.len(), 8);
    assert!(h.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')), "{h}");
}

#[test]
fn hash_separates_different_calls() {
    //! Different commands, paths, edits and long tails hash differently.
    let prefix = format!("python3 - <<EOF\n{}", "# ".repeat(120));
    let big = "x".repeat(4000);
    let pairs = [
        (
            ("Bash", json!({ "command": "ls" })),
            ("Bash", json!({ "command": "pwd" })),
        ),
        (
            ("Edit", json!({ "file_path": "a.js" })),
            ("Edit", json!({ "file_path": "b.js" })),
        ),
        (
            (
                "Edit",
                json!({ "file_path": "a.kt", "old_string": "foo", "new_string": "bar" }),
            ),
            (
                "Edit",
                json!({ "file_path": "a.kt", "old_string": "baz", "new_string": "qux" }),
            ),
        ),
        (
            (
                "Bash",
                json!({ "command": format!("{prefix}print(1)\nEOF") }),
            ),
            (
                "Bash",
                json!({ "command": format!("{prefix}print(2)\nEOF") }),
            ),
        ),
        (
            (
                "Write",
                json!({ "file_path": "big.txt", "content": format!("{big}AAA") }),
            ),
            (
                "Write",
                json!({ "file_path": "big.txt", "content": format!("{big}BBB") }),
            ),
        ),
        (
            ("Glob", json!({ "pattern": "**/*.js", "path": "/repo/a" })),
            ("Glob", json!({ "pattern": "**/*.md", "path": "/repo/a" })),
        ),
    ];
    for ((t1, i1), (t2, i2)) in pairs {
        assert_ne!(hash(t1, i1.clone()), hash(t2, i2.clone()), "{i1} vs {i2}");
    }
}

#[test]
fn hash_is_deterministic_and_key_order_stable() {
    //! Identical calls hash the same, including non-file tools with reordered keys.
    assert_eq!(
        hash("Write", json!({ "file_path": "x.txt" })),
        hash("Write", json!({ "file_path": "x.txt" }))
    );
    let edit = json!({ "file_path": "a.kt", "old_string": "foo", "new_string": "bar" });
    assert_eq!(hash("Edit", edit.clone()), hash("Edit", edit));
    assert_eq!(
        hash_tool_call(
            "Glob",
            &Json::parse(r#"{"pattern":"**/*.js","path":"/repo/a"}"#).unwrap()
        ),
        hash_tool_call(
            "Glob",
            &Json::parse(r#"{"path":"/repo/a","pattern":"**/*.js"}"#).unwrap()
        )
    );
}

#[test]
fn extract_file_paths_by_tool() {
    //! Edit and MultiEdit yield their file paths; Bash and null input yield none.
    assert_eq!(
        extract_file_paths("Edit", &obj(json!({ "file_path": "a.js" }))),
        vec!["a.js"]
    );
    assert_eq!(
        extract_file_paths(
            "MultiEdit",
            &obj(json!({ "edits": [{ "file_path": "a.js" }, { "file_path": "b.js" }] }))
        ),
        vec!["a.js", "b.js"]
    );
    assert!(extract_file_paths("Bash", &obj(json!({ "command": "ls" }))).is_empty());
    assert!(extract_file_paths("Edit", &Json::Null).is_empty());
}

#[test]
fn missing_cost_log_is_zero_and_silent() {
    //! Without costs.jsonl the bridge records zero totals and writes nothing to stderr.
    let sandbox = Sandbox::new();
    let out = sandbox.run("S1");
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!out.stderr.contains("ecc-metrics-bridge"), "{}", out.stderr);
    let bridge = sandbox.bridge("S1");
    assert_cost(&bridge, 0.0, 0, 0);
    assert_eq!(bridge["tool_count"], 1);
    assert_eq!(bridge["recent_tools"][0]["tool"], "Read");
}

#[test]
fn cost_is_last_cumulative_row_not_sum() {
    //! The last cumulative row per session wins over summing rows.
    let sandbox = Sandbox::new();
    sandbox.write_costs(&[
        row("S1", 0.01, 333, 166),
        row("S1", 0.02, 666, 333),
        row("S1", 0.03, 1000, 500),
    ]);
    sandbox.run("S1");
    assert_cost(&sandbox.bridge("S1"), 0.03, 1000, 500);
}

#[test]
fn snapshot_serves_its_session_after_another_appends() {
    //! The per-session snapshot serves session A after session B appends.
    let sandbox = Sandbox::new();
    sandbox.write_costs(&vec![row("HISTORY", 0.0, 0, 0); 200]);
    let env = Env::new();
    append_row(
        &sandbox.metrics(),
        "S1",
        &obj(serde_json::from_str(&row("S1", 1.0, 100, 50)).unwrap()),
        &env,
    )
    .unwrap();
    append_row(
        &sandbox.metrics(),
        "S2",
        &obj(serde_json::from_str(&row("S2", 2.0, 200, 100)).unwrap()),
        &env,
    )
    .unwrap();
    sandbox.run("S1");
    sandbox.run("S2");
    assert_cost(&sandbox.bridge("S1"), 1.0, 100, 50);
    assert_cost(&sandbox.bridge("S2"), 2.0, 200, 100);
}

#[test]
fn malformed_snapshot_falls_back_to_jsonl() {
    //! A malformed session snapshot falls back to scanning costs.jsonl.
    let sandbox = Sandbox::new();
    let snapshot = snapshot_path(&sandbox.metrics(), "S1").unwrap();
    fs::create_dir_all(snapshot.parent().unwrap()).unwrap();
    fs::write(&snapshot, "{broken").unwrap();
    sandbox.write_costs(&[row("S1", 1.5, 1500, 750)]);
    sandbox.run("S1");
    assert_cost(&sandbox.bridge("S1"), 1.5, 1500, 750);
}

#[test]
fn snapshot_with_invalid_totals_falls_back() {
    //! A snapshot row without valid numeric totals falls back to costs.jsonl.
    let sandbox = Sandbox::new();
    let valid = row("S1", 2.0, 200, 100);
    sandbox.write_costs(std::slice::from_ref(&valid));
    append_row(
        &sandbox.metrics(),
        "S1",
        &obj(serde_json::from_str(&valid).unwrap()),
        &Env::new(),
    )
    .unwrap();
    let path = snapshot_path(&sandbox.metrics(), "S1").unwrap();
    let mut snapshot: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    snapshot["row"] = json!({ "session_id": "S1" });
    fs::write(&path, snapshot.to_string()).unwrap();
    sandbox.run("S1");
    assert_cost(&sandbox.bridge("S1"), 2.0, 200, 100);
}

#[test]
fn invalid_cumulative_rows_are_skipped_with_breadcrumb() {
    //! Invalid cumulative rows after the last valid total are skipped and reported once.
    let sandbox = Sandbox::new();
    let rows = [
        json!({ "session_id": "S1", "estimated_cost_usd": 2, "input_tokens": 200, "output_tokens": 100 }),
        json!({ "session_id": "S1", "estimated_cost_usd": -999, "input_tokens": "invalid", "output_tokens": -5 }),
        json!({ "session_id": "S1", "input_tokens": 300, "output_tokens": 150 }),
        json!({ "session_id": "S1", "estimated_cost_usd": null, "input_tokens": 400, "output_tokens": 200 }),
        json!({ "session_id": "OTHER", "estimated_cost_usd": -1, "input_tokens": -1, "output_tokens": -1 }),
    ];
    sandbox.write_costs(&rows.iter().map(Value::to_string).collect::<Vec<_>>());
    let out = sandbox.run("S1");
    assert_cost(&sandbox.bridge("S1"), 2.0, 200, 100);
    assert!(
        out.stderr
            .contains("skipped 3 invalid cumulative row(s) for S1"),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr.contains("during the snapshot scan of"),
        "{}",
        out.stderr
    );
}

#[test]
fn session_row_beyond_old_tail_window_is_found() {
    //! A session row more than 8 KiB before the end of costs.jsonl is still found.
    let sandbox = Sandbox::new();
    let mut rows = vec![row("S1", 0.5, 500, 250)];
    rows.extend(vec![row("OTHER", 1.0, 100, 50); 200]);
    sandbox.write_costs(&rows);
    assert!(
        fs::metadata(sandbox.metrics().join("costs.jsonl"))
            .unwrap()
            .len()
            > 8192
    );
    sandbox.run("S1");
    assert_cost(&sandbox.bridge("S1"), 0.5, 500, 250);
}

#[test]
fn malformed_breadcrumb_is_written_once_across_processes() {
    //! The malformed-line breadcrumb is written once and suppressed in later hook processes.
    let sandbox = Sandbox::new();
    sandbox.write_costs(&[
        row("S1", 0.5, 500, 250),
        "NOT_JSON".to_string(),
        "{\"truncated\":".to_string(),
        row("S1", 0.7, 700, 350),
    ]);
    let first = sandbox.run("S1");
    let first_bridge = sandbox.bridge("S1");
    let second = sandbox.run("S1");
    assert_cost(&first_bridge, 0.7, 700, 350);
    assert_cost(&sandbox.bridge("S1"), 0.7, 700, 350);
    assert_eq!(
        first.stderr.matches("skipped 2 malformed line(s)").count(),
        1,
        "{}",
        first.stderr
    );
    assert!(
        first.stderr.contains("during the snapshot scan of"),
        "{}",
        first.stderr
    );
    assert!(!second.stderr.contains("malformed"), "{}", second.stderr);
}

#[test]
fn default_session_rows_are_not_counted() {
    //! Rows for the default session are not attributed to another session.
    let sandbox = Sandbox::new();
    sandbox.write_costs(&[
        row("default", 50.0, 1000, 2000),
        row("target-session", 1.25, 10, 20),
    ]);
    sandbox.run("target-session");
    assert_cost(&sandbox.bridge("target-session"), 1.25, 10, 20);
}

#[test]
fn input_without_session_is_left_alone() {
    //! Empty, whitespace-only and session-less input write no bridge and exit 0.
    let sandbox = Sandbox::new();
    for raw in [
        String::new(),
        "   ".to_string(),
        json!({ "tool_name": "Bash", "tool_input": { "command": "ls" } }).to_string(),
    ] {
        let out = sandbox.run_raw(&raw);
        assert_eq!(out.status, 0, "{}", out.stderr);
    }
    assert!(
        sandbox.bridge_files().is_empty(),
        "{:?}",
        sandbox.bridge_files()
    );
}
