mod support;

use std::cell::Cell;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use support::gateguard::*;
use support::Run;

const METRICS_SESSION: &str = "gateguard-metrics-session";
const SESSION_HASH: &str = "84a309a76879";

const FIXTURE_STRINGS: &[&str] = &[
    "fixture-project-zqx",
    "secret-widget-alpha",
    "quiet-helper-beta",
    "credited-gamma",
    "nearmiss-delta",
    "scaffold-epsilon",
    "scaffold-zeta",
    "capped-eta",
    "exempt-theta",
    "subagent-iota",
    "multi-kappa",
    "multi-lambda",
    "token-mu-echo",
    "token-nu-rm",
    "token-xi-ls",
    "token-omicron-ps",
    "CODE-BODY-PI",
    "COMMENT-BODY-RHO",
];

struct Metrics {
    gate: Gate,
    seq: Cell<usize>,
}

struct Outcome {
    run: Run,
    decision: String,
}

impl Metrics {
    fn new() -> Metrics {
        let gate = Gate::new();
        let m = Metrics {
            gate,
            seq: Cell::new(0),
        };
        std::fs::create_dir_all(m.root().join("src").join("widgets")).unwrap();
        std::fs::create_dir_all(m.transcript_dir()).unwrap();
        m
    }

    fn root(&self) -> PathBuf {
        self.gate.dir.path().join("fixture-project-zqx")
    }

    fn transcript_dir(&self) -> PathBuf {
        self.gate.dir.path().join("transcripts")
    }

    fn metrics_file(&self) -> PathBuf {
        self.gate.state_dir().join("metrics.jsonl")
    }

    fn src(&self, name: &str) -> String {
        self.root()
            .join("src")
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    fn path(&self, rel: &str) -> String {
        self.root().join(rel).to_string_lossy().into_owned()
    }

    fn reset(&self) {
        let _ = std::fs::remove_dir_all(self.gate.state_dir());
        std::fs::create_dir_all(self.gate.state_dir()).unwrap();
    }

    fn run(&self, hook: &str, payload: Value, env: &[(&str, &str)]) -> Outcome {
        let mut input = json!({ "cwd": self.root().to_string_lossy() });
        merge(&mut input, payload);
        let root = self.root();
        let root = root.to_str().unwrap();
        let mut vars: Vec<(&str, &str)> = vec![
            ("CLAUDE_SESSION_ID", METRICS_SESSION),
            ("CLAUDE_PROJECT_DIR", root),
            ("CLAUDE_TRANSCRIPT_PATH", ""),
            ("GATEGUARD_METRICS", "1"),
        ];
        vars.extend_from_slice(env);
        let run = self.gate.run_raw(hook, input.to_string().as_bytes(), &vars);
        let decision = parse_output(&run.stdout)
            .and_then(|v| {
                v["hookSpecificOutput"]["permissionDecision"]
                    .as_str()
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "pass".to_string());
        Outcome { run, decision }
    }

    fn edit_with(
        &self,
        file: &str,
        old: &str,
        new: &str,
        extra: Value,
        env: &[(&str, &str)],
    ) -> Outcome {
        let mut payload = json!({
            "tool_name": "Edit",
            "tool_input": { "file_path": file, "old_string": old, "new_string": new }
        });
        merge(&mut payload, extra);
        self.run(EDIT_HOOK, payload, env)
    }

    fn edit(&self, file: &str) -> Outcome {
        self.edit_with(file, "const a = 1;", "const a = 2;", json!({}), &[])
    }

    fn write(&self, file: &str, content: &str) -> Outcome {
        self.run(
            EDIT_HOOK,
            json!({ "tool_name": "Write", "tool_input": { "file_path": file, "content": content } }),
            &[],
        )
    }

    fn bash(&self, command: &str, env: &[(&str, &str)]) -> Outcome {
        self.run(
            BASH_HOOK,
            json!({ "tool_name": "Bash", "tool_input": { "command": command } }),
            env,
        )
    }

    fn powershell(&self, command: &str) -> Outcome {
        self.run(
            POWERSHELL_HOOK,
            json!({ "tool_name": "PowerShell", "tool_input": { "command": command } }),
            &[],
        )
    }

    fn events(&self) -> Vec<Value> {
        std::fs::read_to_string(self.metrics_file())
            .map(|text| {
                text.lines()
                    .filter(|l| !l.is_empty())
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn last(&self) -> Value {
        self.events().last().cloned().expect("a metrics event")
    }

    fn transcript(&self, searches: &[(&str, Value)]) -> Value {
        let seq = self.seq.get() + 1;
        self.seq.set(seq);
        let mut records = vec![json!({
            "type": "user", "uuid": format!("u-{seq}-0"),
            "message": { "role": "user", "content": "fix it" }
        })];
        for (index, (name, input)) in searches.iter().enumerate() {
            let id = format!("toolu_{seq}_{index}");
            records.push(json!({
                "type": "assistant", "uuid": format!("u-{seq}-a{index}"),
                "message": { "id": format!("msg_{id}"), "role": "assistant",
                    "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] }
            }));
            records.push(json!({
                "type": "user", "uuid": format!("u-{seq}-r{index}"),
                "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": false, "content": "ok" }] }
            }));
        }
        let pending = format!("toolu_pending_{seq}");
        records.push(json!({
            "type": "assistant", "uuid": format!("u-{seq}-p"),
            "message": { "id": format!("msg_{pending}"), "role": "assistant",
                "content": [{ "type": "tool_use", "id": pending, "name": "Edit", "input": {} }] }
        }));
        let file = self.transcript_dir().join(format!("t-{seq}.jsonl"));
        let body: Vec<String> = records.iter().map(Value::to_string).collect();
        std::fs::write(&file, body.join("\n") + "\n").unwrap();
        json!({ "transcript_path": file.to_string_lossy(), "tool_use_id": pending })
    }
}

fn seed(file: &str, content: &str) {
    let path = Path::new(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn pairs(events: &[Value], keys: &[&str]) -> Vec<Vec<Value>> {
    events
        .iter()
        .map(|e| keys.iter().map(|k| e[*k].clone()).collect())
        .collect()
}

/// Writes no metrics file when GATEGUARD_METRICS is unset.
#[test]
fn writes_no_metrics_file_when_unset() {
    let m = Metrics::new();
    m.reset();
    let off = [("GATEGUARD_METRICS", "")];
    let file = m.src("secret-widget-alpha.js");
    assert_eq!(
        m.edit_with(&file, "a", "b", json!({}), &off).decision,
        "deny"
    );
    assert_eq!(m.bash("echo token-mu-echo", &off).decision, "deny");
    assert!(!m.metrics_file().exists());
}

/// Writes no metrics file for values outside the truthy set.
#[test]
fn writes_no_metrics_file_for_non_truthy_values() {
    let m = Metrics::new();
    m.reset();
    for value in ["0", "false", "off", "nope"] {
        let file = m.src(&format!("secret-widget-alpha-{value}.js"));
        m.edit_with(&file, "a", "b", json!({}), &[("GATEGUARD_METRICS", value)]);
    }
    assert!(!m.metrics_file().exists());
}

/// Accepts the truthy spellings used by other GateGuard switches.
#[test]
fn accepts_truthy_spellings() {
    let m = Metrics::new();
    for value in ["1", "true", " Yes ", "on", "enabled", "enable"] {
        m.reset();
        let file = m.src("secret-widget-alpha.js");
        m.edit_with(&file, "a", "b", json!({}), &[("GATEGUARD_METRICS", value)]);
        assert_eq!(m.events().len(), 1, "value {value:?}");
    }
}

/// Records a first-touch denial with schema, session hash, class, questions and profile, then a pass for the checked file.
#[test]
fn records_first_touch_denial_then_checked_pass() {
    let m = Metrics::new();
    m.reset();
    let file = m.src("secret-widget-alpha.js");
    assert_eq!(m.edit(&file).decision, "deny");
    let events = m.events();
    assert_eq!(events.len(), 1);
    let event = &events[0];
    let mut keys: Vec<&String> = event.as_object().unwrap().keys().collect();
    keys.sort();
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
    assert_eq!(event["v"], 1);
    let ts = event["ts"].as_str().unwrap();
    assert!(
        ts.len() >= 20 && ts.as_bytes()[4] == b'-' && ts.contains('T'),
        "{ts}"
    );
    assert_eq!(event["session"], SESSION_HASH);
    assert_eq!(event["tool"], "Edit");
    assert_eq!(event["class"], "code");
    assert_eq!(event["decision"], "deny");
    assert_eq!(event["reason"], "first-touch");
    assert_eq!(event["sensitive"], false);
    assert_eq!(
        event["questions"],
        json!(["local-callers", "quote-instruction"])
    );
    assert_eq!(
        event["profile"],
        json!({ "known": true, "language": "js", "touchesPublicSurface": false, "touchesData": false, "trivial": false })
    );

    m.edit(&file);
    let event = m.last();
    assert_eq!(event["decision"], "pass-checked");
    assert_eq!(event["reason"], "checked");
    assert_eq!(event["class"], "code");
    assert!(event["questions"].is_null());
    assert!(event["profile"].is_null());
}

/// Records a sensitive denial with the full question set.
#[test]
fn records_sensitive_denial() {
    let m = Metrics::new();
    m.reset();
    let file = m.path(".env.local");
    assert_eq!(
        m.edit_with(&file, "A=1", "A=2", json!({}), &[]).decision,
        "deny"
    );
    let event = m.last();
    assert_eq!(event["decision"], "deny");
    assert_eq!(event["reason"], "sensitive");
    assert_eq!(event["sensitive"], true);
    assert_eq!(event["class"], "config");
    assert_eq!(
        event["questions"],
        json!([
            "config-reader",
            "config-effect",
            "no-plaintext-secrets",
            "quote-instruction"
        ])
    );
}

/// Records a comment-only edit as trivial.
#[test]
fn records_comment_only_edit_as_trivial() {
    let m = Metrics::new();
    m.reset();
    let file = m.src("quiet-helper-beta.js");
    seed(&file, "run(); // COMMENT-BODY-RHO old\n");
    let result = m.edit_with(
        &file,
        "run(); // COMMENT-BODY-RHO old",
        "run(); // COMMENT-BODY-RHO new",
        json!({}),
        &[],
    );
    assert_eq!(result.decision, "pass");
    let event = m.last();
    assert_eq!(event["decision"], "trivial");
    assert_eq!(event["reason"], "comment-whitespace");
    assert_eq!(event["profile"]["trivial"], true);
}

/// Records prior-search credit.
#[test]
fn records_prior_search_credit() {
    let m = Metrics::new();
    m.reset();
    let turn = m.transcript(&[(
        "Grep",
        json!({ "pattern": "credited-gamma", "path": m.path("src") }),
    )]);
    let file = m.src("credited-gamma.js");
    assert_eq!(m.edit_with(&file, "a", "b", turn, &[]).decision, "pass");
    let event = m.last();
    assert_eq!(event["decision"], "credit");
    assert_eq!(event["reason"], "prior-search");
    assert_eq!(event["class"], "code");
}

/// Records a near-miss denial with the miss code.
#[test]
fn records_near_miss_denial() {
    let m = Metrics::new();
    m.reset();
    let turn = m.transcript(&[(
        "Grep",
        json!({ "pattern": "nearmiss-delta", "path": m.path("docs") }),
    )]);
    let file = m.src("nearmiss-delta.js");
    assert_eq!(m.edit_with(&file, "a", "b", turn, &[]).decision, "deny");
    let event = m.last();
    assert_eq!(event["decision"], "deny");
    assert_eq!(event["reason"], "near-miss:out-of-scope");
}

/// Records sibling collapse for a second new file in the same directory.
#[test]
fn records_sibling_collapse() {
    let m = Metrics::new();
    m.reset();
    assert_eq!(
        m.write(&m.src("widgets/scaffold-epsilon.js"), "CODE-BODY-PI")
            .decision,
        "deny"
    );
    assert_eq!(
        m.write(&m.src("widgets/scaffold-zeta.js"), "CODE-BODY-PI")
            .decision,
        "pass"
    );
    let events = m.events();
    let decisions: Vec<&Value> = events.iter().map(|e| &e["decision"]).collect();
    assert_eq!(decisions, [&json!("deny"), &json!("sibling")]);
    assert_eq!(
        events[0]["questions"],
        json!(["callers", "no-duplicate", "quote-instruction"])
    );
    assert_eq!(events[1]["reason"], "same-turn-dir");
}

/// Records the denial cap.
#[test]
fn records_denial_cap() {
    let m = Metrics::new();
    m.reset();
    let file = m.src("capped-eta.js");
    let env = [("GATEGUARD_FACT_FORCE_MAX_DENIALS", "0")];
    assert_eq!(
        m.edit_with(&file, "a", "b", json!({}), &env).decision,
        "pass"
    );
    let event = m.last();
    assert_eq!(event["decision"], "cap");
    assert_eq!(event["reason"], "max-denials");
}

/// Records exempt and subagent passes.
#[test]
fn records_exempt_and_subagent_passes() {
    let m = Metrics::new();
    m.reset();
    m.edit_with(
        &m.src("exempt-theta.js"),
        "a",
        "b",
        json!({}),
        &[("GATEGUARD_EXEMPT_GLOBS", "src/exempt-*.js")],
    );
    m.edit_with(
        &m.src("subagent-iota.js"),
        "a",
        "b",
        json!({ "agent_id": "agent-1" }),
        &[],
    );
    assert_eq!(
        pairs(&m.events(), &["decision", "reason"]),
        vec![
            vec![json!("pass-exempt"), json!("exempt-glob")],
            vec![json!("pass-subagent"), json!("subagent")],
        ]
    );
}

/// Records a subagent denial on a sensitive target.
#[test]
fn records_subagent_sensitive_denial() {
    let m = Metrics::new();
    m.reset();
    let file = m.src("auth/subagent-iota.js");
    let result = m.edit_with(&file, "a", "b", json!({ "agent_id": "agent-1" }), &[]);
    assert_eq!(result.decision, "deny");
    let event = m.last();
    assert_eq!(event["decision"], "deny");
    assert_eq!(event["reason"], "subagent-sensitive");
    assert_eq!(event["sensitive"], true);
}

/// Records one line per file decided by a MultiEdit call.
#[test]
fn records_one_line_per_multiedit_file() {
    let m = Metrics::new();
    m.reset();
    let kappa = m.src("multi-kappa.js");
    seed(&kappa, "x(); // a\ny(); // a\n");
    let result = m.run(
        EDIT_HOOK,
        json!({
            "tool_name": "MultiEdit",
            "tool_input": { "edits": [
                { "file_path": kappa, "old_string": "x(); // a", "new_string": "x(); // b" },
                { "file_path": kappa, "old_string": "y(); // a", "new_string": "y(); // b" },
                { "file_path": m.src("multi-lambda.js"), "old_string": "a", "new_string": "b" }
            ] }
        }),
        &[],
    );
    assert_eq!(result.decision, "deny");
    assert_eq!(
        pairs(&m.events(), &["tool", "decision"]),
        vec![
            vec![json!("MultiEdit"), json!("trivial")],
            vec![json!("MultiEdit"), json!("deny")],
        ]
    );
}

/// Records shell decisions for Bash and PowerShell.
#[test]
fn records_shell_decisions() {
    let m = Metrics::new();
    m.reset();
    assert_eq!(m.bash("git status", &[]).decision, "pass");
    assert_eq!(m.bash("ls token-xi-ls", &[]).decision, "pass");
    assert_eq!(m.bash("rm -rf /tmp/token-nu-rm", &[]).decision, "deny");
    assert_eq!(m.bash("rm -rf /tmp/token-nu-rm", &[]).decision, "pass");
    assert_eq!(m.bash("echo token-mu-echo > out.txt", &[]).decision, "deny");
    assert_eq!(m.bash("echo token-mu-echo > out.txt", &[]).decision, "pass");
    assert_eq!(
        m.powershell("Get-ChildItem token-omicron-ps").decision,
        "pass"
    );
    assert_eq!(
        m.bash(
            "echo token-mu-echo",
            &[("GATEGUARD_BASH_ROUTINE_DISABLED", "1")]
        )
        .decision,
        "pass"
    );
    let events = m.events();
    let expected = [
        ["Bash", "pass", "readonly-git"],
        ["Bash", "routine-readonly", "readonly"],
        ["Bash", "destructive-deny", "destructive"],
        ["Bash", "pass-checked", "destructive-retry"],
        ["Bash", "routine-deny", "first-command"],
        ["Bash", "pass-checked", "routine-checked"],
        ["PowerShell", "pass-checked", "routine-checked"],
        ["Bash", "pass-exempt", "routine-disabled"],
    ];
    let expected: Vec<Vec<Value>> = expected
        .iter()
        .map(|row| row.iter().map(|s| json!(s)).collect())
        .collect();
    assert_eq!(pairs(&events, &["tool", "decision", "reason"]), expected);
    for event in &events {
        assert!(event["class"].is_null());
        assert_eq!(event["sensitive"], false);
        assert!(event["questions"].is_null());
        assert!(event["profile"].is_null());
    }
}

/// Records a read-only first PowerShell command.
#[test]
fn records_readonly_first_powershell_command() {
    let m = Metrics::new();
    m.reset();
    assert_eq!(
        m.powershell("Get-ChildItem token-omicron-ps").decision,
        "pass"
    );
    let event = m.last();
    assert_eq!(event["tool"], "PowerShell");
    assert_eq!(event["decision"], "routine-readonly");
}

/// Never writes paths, commands, content or session ids to the metrics file.
#[test]
fn never_writes_paths_commands_content_or_session_ids() {
    let m = Metrics::new();
    m.reset();
    m.edit_with(
        &m.src("secret-widget-alpha.js"),
        "CODE-BODY-PI",
        "CODE-BODY-PI 2",
        json!({}),
        &[],
    );
    m.edit_with(&m.path(".env.local"), "A=1", "A=2", json!({}), &[]);
    m.edit_with(
        &m.src("quiet-helper-beta.js"),
        "run(); // COMMENT-BODY-RHO old",
        "run(); // COMMENT-BODY-RHO new",
        json!({}),
        &[],
    );
    let turn = m.transcript(&[(
        "Grep",
        json!({ "pattern": "nearmiss-delta", "path": m.path("docs") }),
    )]);
    m.edit_with(&m.src("nearmiss-delta.js"), "a", "b", turn, &[]);
    m.write(&m.src("widgets/scaffold-epsilon.js"), "CODE-BODY-PI");
    m.write(&m.src("widgets/scaffold-zeta.js"), "CODE-BODY-PI");
    m.bash("rm -rf /tmp/token-nu-rm", &[]);
    m.bash("echo token-mu-echo > out.txt", &[]);
    m.powershell("Get-ChildItem token-omicron-ps");
    let combined = std::fs::read_to_string(m.metrics_file()).unwrap();
    assert!(combined.lines().filter(|l| !l.is_empty()).count() >= 9);
    let base = m.gate.dir.path().to_string_lossy().into_owned();
    let extra = [
        METRICS_SESSION,
        base.as_str(),
        "/tmp",
        ".env",
        "rm -rf",
        "Grep",
    ];
    for fixture in FIXTURE_STRINGS.iter().chain(extra.iter()) {
        assert!(
            !combined.contains(fixture),
            "metrics must not contain {fixture}"
        );
    }
}

/// Rotates the file past 1 MiB and replaces the previous rotation.
#[test]
fn rotates_past_one_mib() {
    let m = Metrics::new();
    m.reset();
    let file = m.metrics_file();
    let rotated = PathBuf::from(format!("{}.1", file.display()));
    std::fs::write(&rotated, "stale\n").unwrap();
    let filler = format!("{}\n", json!({ "v": 1, "filler": "x".repeat(200) }));
    let count = (1024 * 1024usize).div_ceil(filler.len());
    std::fs::write(&file, filler.repeat(count)).unwrap();
    let before = std::fs::metadata(&file).unwrap().len();
    assert!(before >= 1024 * 1024);
    m.edit(&m.src("secret-widget-alpha.js"));
    assert_eq!(std::fs::metadata(&rotated).unwrap().len(), before);
    assert_eq!(m.events().len(), 1);
    assert_eq!(m.last()["decision"], "deny");
}

/// Keeps the gate decision when the metrics file cannot be written.
#[test]
fn keeps_gate_decision_when_metrics_unwritable() {
    let m = Metrics::new();
    m.reset();
    std::fs::create_dir_all(m.metrics_file()).unwrap();
    let result = m.edit(&m.src("secret-widget-alpha.js"));
    assert_eq!(result.run.status, 0);
    assert_eq!(result.decision, "deny");
    assert_eq!(m.bash("echo token-mu-echo", &[]).decision, "deny");
}
