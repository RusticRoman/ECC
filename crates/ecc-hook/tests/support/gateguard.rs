use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use super::{run_hook, Run, TempDir};

pub const SESSION_ID: &str = "gateguard-test-session";
pub const EDIT_HOOK: &str = "pre:edit-write:gateguard-fact-force";
pub const BASH_HOOK: &str = "pre:bash:dispatcher";
pub const POWERSHELL_HOOK: &str = "pre:powershell:gateguard-fact-force";
pub const READ_HEARTBEAT_MS: i64 = 60 * 1000;
pub const RAW_ECHO_SUPPRESSED: &str = "hook returned raw input as stdout";

pub struct Gate {
    pub dir: TempDir,
}

impl Gate {
    pub fn new() -> Gate {
        let gate = Gate {
            dir: TempDir::new("gateguard"),
        };
        std::fs::create_dir_all(gate.state_dir()).unwrap();
        gate
    }

    pub fn state_dir(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    pub fn state_file(&self) -> PathBuf {
        self.state_dir().join(format!("state-{SESSION_ID}.json"))
    }

    pub fn run_raw(&self, hook: &str, input: &[u8], env: &[(&str, &str)]) -> Run {
        let state_dir = self.state_dir();
        let state_dir = state_dir.to_str().unwrap();
        let mut vars: Vec<(&str, &str)> = vec![
            ("GATEGUARD_EXTERNAL_CONTRACT_QUESTION", ""),
            ("ECC_SHOW_RECOVERY_HINTS", "1"),
            ("ECC_HOOK_PROFILE", "standard"),
            ("GATEGUARD_STATE_DIR", state_dir),
            ("CLAUDE_SESSION_ID", SESSION_ID),
        ];
        vars.extend_from_slice(env);
        let mut run = run_hook(
            hook,
            input,
            self.dir.path(),
            &self.dir.path().join("home"),
            &vars,
        );
        if run.stdout.is_empty() && run.stderr.contains(RAW_ECHO_SUPPRESSED) {
            run.stdout = String::from_utf8_lossy(input).into_owned();
        }
        run
    }

    pub fn edit(&self, input: &Value, env: &[(&str, &str)]) -> Run {
        self.run_raw(EDIT_HOOK, input.to_string().as_bytes(), env)
    }

    pub fn bash(&self, input: &Value, env: &[(&str, &str)]) -> Run {
        self.run_raw(BASH_HOOK, input.to_string().as_bytes(), env)
    }

    pub fn powershell(&self, input: &Value, env: &[(&str, &str)]) -> Run {
        self.run_raw(POWERSHELL_HOOK, input.to_string().as_bytes(), env)
    }

    pub fn bash_cmd(&self, command: &str, env: &[(&str, &str)]) -> Run {
        self.bash(&bash_input(command), env)
    }

    pub fn write_state(&self, state: &Value) {
        std::fs::create_dir_all(self.state_dir()).unwrap();
        std::fs::write(self.state_file(), state.to_string()).unwrap();
    }

    pub fn write_expired_state(&self) {
        self.write_state(&json!({
            "checked": ["some_file.js", "__bash_session__"],
            "last_active": now_ms() - (8 * 60 + 1) * 60 * 1000
        }));
    }

    pub fn read_state(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.state_file()).unwrap()).unwrap()
    }

    pub fn checked(&self) -> Vec<String> {
        self.read_state()["checked"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn state_files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.state_dir())
            .map(|entries| {
                entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

pub fn bash_input(command: &str) -> Value {
    json!({ "tool_name": "Bash", "tool_input": { "command": command } })
}

pub fn edit_input(file_path: &str) -> Value {
    json!({
        "tool_name": "Edit",
        "tool_input": { "file_path": file_path, "old_string": "a", "new_string": "b" }
    })
}

pub fn write_input(file_path: &str) -> Value {
    json!({
        "tool_name": "Write",
        "tool_input": { "file_path": file_path, "content": "x" }
    })
}

pub fn multi_edit_input(file_paths: &[&str]) -> Value {
    let edits: Vec<Value> = file_paths
        .iter()
        .map(|p| json!({ "file_path": p, "old_string": "a", "new_string": "b" }))
        .collect();
    json!({ "tool_name": "MultiEdit", "tool_input": { "edits": edits } })
}

pub fn parse_output(stdout: &str) -> Option<Value> {
    serde_json::from_str(stdout).ok()
}

pub fn decision(run: &Run) -> Option<Value> {
    parse_output(&run.stdout)
        .map(|v| v["hookSpecificOutput"].clone())
        .filter(|v| !v.is_null())
}

pub fn is_denied(run: &Run) -> bool {
    decision(run).is_some_and(|d| d["permissionDecision"] == "deny")
}

pub fn assert_denied(run: &Run) -> String {
    assert_eq!(run.status, 0, "exit code should be 0: {}", run.stderr);
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("should produce JSON output: {:?}", run.stdout));
    let out = &output["hookSpecificOutput"];
    assert_eq!(out["permissionDecision"], "deny", "{}", run.stdout);
    out["permissionDecisionReason"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

pub fn assert_destructive(run: &Run) -> String {
    let reason = assert_denied(run);
    assert!(reason.contains("Destructive"), "{reason}");
    reason
}

pub fn assert_allowed(run: &Run, tool: &str) {
    assert_eq!(run.status, 0, "exit code should be 0: {}", run.stderr);
    if run.stdout.trim().is_empty() && tool == "Bash" {
        return;
    }
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("should produce valid JSON output: {:?}", run.stdout));
    if output["hookSpecificOutput"].is_object() {
        assert_ne!(
            output["hookSpecificOutput"]["permissionDecision"], "deny",
            "{}",
            run.stdout
        );
    } else {
        assert_eq!(
            output["tool_name"], tool,
            "pass-through should preserve input"
        );
    }
}

pub fn assert_passthrough(run: &Run, input: &Value) {
    assert_eq!(run.status, 0, "{}", run.stderr);
    if run.stdout.trim().is_empty() && input["tool_name"] == "Bash" {
        return;
    }
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("allow must be JSON pass-through: {:?}", run.stdout));
    assert_eq!(&output, input, "allow must be actual JSON pass-through");
}

pub fn assert_not_destructive(run: &Run, command: &str) {
    assert_eq!(run.status, 0, "hook should exit 0 for {command}");
    if run.stdout.trim().is_empty() {
        return;
    }
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("hook should produce JSON output for {command}"));
    let decision = &output["hookSpecificOutput"];
    if decision.is_object() {
        let reason = decision["permissionDecisionReason"]
            .as_str()
            .unwrap_or_default();
        assert!(
            decision["permissionDecision"] != "deny" || !reason.contains("Destructive"),
            "{command} must not be gated as destructive"
        );
    } else {
        assert_eq!(
            output["tool_name"], "Bash",
            "pass-through should preserve input"
        );
    }
}

pub fn expect_destructive_deny(command: &str) {
    let gate = Gate::new();
    let run = gate.bash_cmd(command, &[]);
    assert_destructive(&run);
}

pub fn expect_allow(command: &str) {
    let gate = Gate::new();
    gate.write_state(&json!({ "checked": ["__bash_session__"], "last_active": now_ms() }));
    let run = gate.bash_cmd(command, &[]);
    assert_allowed(&run, "Bash");
}

pub fn assert_not_denied_json(run: &Run) {
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("should produce valid JSON output: {:?}", run.stdout));
    if output["hookSpecificOutput"].is_object() {
        assert_ne!(
            output["hookSpecificOutput"]["permissionDecision"], "deny",
            "{}",
            run.stdout
        );
    }
}

pub fn set_mtime_ago(path: &std::path::Path, ago_ms: u64) {
    let time = SystemTime::now() - std::time::Duration::from_millis(ago_ms);
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

pub fn state_json_files(gate: &Gate) -> Vec<String> {
    gate.state_files()
        .into_iter()
        .filter(|n| n.starts_with("state-") && n.ends_with(".json"))
        .collect()
}

pub fn is_hashed_state_name(name: &str, prefix: &str) -> bool {
    name.strip_prefix(&format!("state-{prefix}-"))
        .and_then(|rest| rest.strip_suffix(".json"))
        .is_some_and(|hex| {
            hex.len() == 24 && hex.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
        })
}

pub const NO_SESSION_ENV: &[(&str, &str)] = &[("CLAUDE_SESSION_ID", ""), ("ECC_SESSION_ID", "")];

pub fn fresh_session_edit(gate: &Gate, file_path: &str, extra: Value) -> Run {
    let mut input = json!({
        "tool_name": "Edit",
        "tool_input": { "file_path": file_path, "old_string": "a", "new_string": "b" },
        "session_id": "subagent-fresh-session"
    });
    merge(&mut input, extra);
    gate.edit(&input, NO_SESSION_ENV)
}

pub fn fresh_session_bash(gate: &Gate, command: &str, extra: Value) -> Run {
    let mut input = json!({
        "tool_name": "Bash",
        "tool_input": { "command": command },
        "session_id": "subagent-fresh-session"
    });
    merge(&mut input, extra);
    gate.bash(&input, NO_SESSION_ENV)
}

pub fn merge(target: &mut Value, extra: Value) {
    if let (Some(target), Value::Object(extra)) = (target.as_object_mut(), extra) {
        target.extend(extra);
    }
}

pub fn assert_json_not_denied(run: &Run) {
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("should produce JSON output: {:?}", run.stdout));
    assert!(
        !output["hookSpecificOutput"].is_object()
            || output["hookSpecificOutput"]["permissionDecision"] != "deny",
        "{}",
        run.stdout
    );
}

pub fn bare_edit(file_path: &str) -> Value {
    json!({ "tool_name": "Edit", "tool_input": { "file_path": file_path } })
}

pub fn write_denials(gate: &Gate, denials: Value, checked: Value) {
    gate.write_state(&json!({
        "checked": checked,
        "last_active": now_ms(),
        "fact_force_denials": denials
    }));
}

pub fn assert_budget_passthrough(run: &Run, tool: &str) {
    assert_eq!(run.status, 0);
    let output = parse_output(&run.stdout).expect("should produce valid JSON output");
    assert!(
        output["hookSpecificOutput"].is_null(),
        "paths after the budget should pass through"
    );
    assert_eq!(
        output["tool_name"], tool,
        "pass-through should preserve input"
    );
}
