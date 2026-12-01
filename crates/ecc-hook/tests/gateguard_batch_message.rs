mod support;

use regex::Regex;
use serde_json::{json, Value};
use support::gateguard::*;

fn message(id: &str, entries: &[(&str, &Value)]) -> Value {
    let content: Vec<Value> = entries
        .iter()
        .map(|(tool_id, input)| json!({ "type": "tool_use", "id": tool_id, "name": "Edit", "input": input }))
        .collect();
    json!({ "type": "assistant", "message": { "id": id, "role": "assistant", "content": content } })
}

fn write_jsonl(path: &std::path::Path, records: &[Value]) {
    let lines: Vec<String> = records.iter().map(Value::to_string).collect();
    std::fs::write(path, lines.join("\n") + "\n").unwrap();
}

/// Comment-first batch edits retain a re-read warning after later first-touch and sibling denials.
#[test]
fn comment_first_batch_edits_retain_reread_warning() {
    let gate = Gate::new();
    let root = gate.dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("table.js");
    let file_str = file.to_str().unwrap();
    std::fs::write(&file, "// old\nconst value = 1;\n").unwrap();
    let comment =
        json!({ "file_path": file_str, "old_string": "// old\n", "new_string": "// revised\n" });
    let edit = json!({ "file_path": file_str, "old_string": "1", "new_string": "2" });
    let sibling = json!({ "file_path": file_str, "old_string": "1", "new_string": "3" });
    let calls = [
        ("comment", &comment),
        ("code", &edit),
        ("sibling", &sibling),
    ];
    let transcript = root.join("transcript.jsonl");
    let initial = vec![
        json!({ "type": "user", "message": { "role": "user", "content": "Update the table" } }),
        message("batch-one", &calls),
    ];
    write_jsonl(&transcript, &initial);
    let root_str = root.to_str().unwrap();
    let transcript_str = transcript.to_str().unwrap();
    let run = |id: &str, input: &Value| -> Value {
        let payload = json!({
            "tool_name": "Edit", "tool_use_id": id, "tool_input": input,
            "cwd": root_str, "transcript_path": transcript_str
        });
        let result = gate.edit(
            &payload,
            &[
                ("CLAUDE_PROJECT_DIR", root_str),
                ("CLAUDE_SESSION_ID", "batch-message"),
                ("ECC_HOOKS_ENABLED", "true"),
                ("ECC_DISABLED_HOOKS", ""),
                ("GATEGUARD_EXEMPT_GLOBS", ""),
                ("GATEGUARD_FACT_FORCE_FULL_DENIALS", "3"),
                ("ECC_GATEGUARD", "on"),
                ("GATEGUARD_DISABLED", ""),
                ("GATEGUARD_FACT_FORCE_MAX_DENIALS", ""),
                ("CLAUDE_TRANSCRIPT_PATH", ""),
            ],
        );
        assert_eq!(result.status, 0, "{}", result.stderr);
        let output: Value = serde_json::from_str(&result.stdout)
            .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {}", result.stdout));
        let specific = &output["hookSpecificOutput"];
        if specific.is_object() {
            specific.clone()
        } else {
            json!({})
        }
    };

    assert_ne!(run("comment", &comment)["permissionDecision"], "deny");
    let text = std::fs::read_to_string(&file)
        .unwrap()
        .replacen("// old\n", "// revised\n", 1);
    std::fs::write(&file, &text).unwrap();
    let after_comment = std::fs::read_to_string(&file).unwrap();
    assert!(after_comment.contains("revised"));
    let unchanged = Regex::new(r"(?:file|table\.js) is unchanged").unwrap();
    let reread = Regex::new(r"(?i)re-read").unwrap();
    for (id, input) in &calls[1..] {
        let denial = run(id, input);
        assert_eq!(denial["permissionDecision"], "deny");
        let reason = denial["permissionDecisionReason"].as_str().unwrap();
        assert!(!unchanged.is_match(reason), "{reason}");
        assert!(reason.contains("may already have been applied"), "{reason}");
        assert!(reread.is_match(reason), "{reason}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), after_comment);
    }
    let saved: Value = serde_json::from_str(
        &std::fs::read_to_string(gate.state_dir().join("state-batch-message.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        saved["fact_force_denials"], 1,
        "sibling denial must not spend another first-touch denial"
    );
    let mut records = initial.clone();
    records.push(message("batch-two", &[("retry", &edit)]));
    write_jsonl(&transcript, &records);
    assert_ne!(run("retry", &edit)["permissionDecision"], "deny");
    let text = std::fs::read_to_string(&file)
        .unwrap()
        .replacen("1", "2", 1);
    std::fs::write(&file, &text).unwrap();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "// revised\nconst value = 2;\n"
    );
}
