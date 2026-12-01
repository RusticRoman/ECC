use std::path::Path;

use serde_json::{json, Value};

use crate::support::gateguard::*;
use crate::support::{Run, TempDir};

const QUOTE_LINE: &str = "Quote the user's current instruction verbatim";
const RETRY_LINE: &str = "Present the facts, then retry the same operation.";
const SEARCH_HINT: &str = "(search the tree \u{2014} Glob/Grep, or find/grep via Bash)";

fn decision_of(run: &Run) -> Option<String> {
    decision(run).and_then(|d| d["permissionDecision"].as_str().map(str::to_string))
}

fn reason_of(run: &Run) -> String {
    decision(run)
        .and_then(|d| d["permissionDecisionReason"].as_str().map(str::to_string))
        .unwrap_or_default()
}

fn denial_count(gate: &Gate) -> Value {
    gate.read_state()["fact_force_denials"].clone()
}

fn assert_exempt_pass(run: &Run, tool: &str) {
    assert_eq!(run.status, 0, "exit code should be 0");
    let output = parse_output(&run.stdout).expect("should produce valid JSON output");
    if output["hookSpecificOutput"].is_object() {
        assert_ne!(
            output["hookSpecificOutput"]["permissionDecision"], "deny",
            "exempt path must not be denied"
        );
    } else {
        assert_eq!(
            output["tool_name"], tool,
            "pass-through should preserve input"
        );
    }
}

/// GATEGUARD_EXEMPT_GLOBS exempts a matching Edit path.
#[test]
fn exempts_an_edit_whose_path_matches_gateguard_exempt_globs() {
    let gate = Gate::new();
    let run = gate.edit(
        &edit_input("/proj/tests/test_x.js"),
        &[
            ("GATEGUARD_EXEMPT_GLOBS", "**/tests/**"),
            ("CLAUDE_PROJECT_DIR", "/proj"),
        ],
    );
    assert_exempt_pass(&run, "Edit");
}

/// A path outside the exempt globs stays gated.
#[test]
fn does_not_exempt_a_non_matching_path_under_the_same_globs() {
    let gate = Gate::new();
    let run = gate.edit(
        &edit_input("/proj/src/core/x.js"),
        &[("GATEGUARD_EXEMPT_GLOBS", "**/tests/**")],
    );
    assert!(
        parse_output(&run.stdout).is_some(),
        "should produce JSON output"
    );
    assert!(is_denied(&run), "non-matching path still gated");
}

/// Comma-separated exempt globs each apply; other paths stay gated.
#[test]
fn supports_multiple_comma_separated_exempt_globs() {
    let globs = "**/tests/**,**/scratchpad/**";
    let gate = Gate::new();
    let root = gate.dir.path().join("x");
    let root = root.to_str().unwrap();
    let exempt = gate.edit(
        &write_input(&format!("{root}/scratchpad/s.js")),
        &[
            ("GATEGUARD_EXEMPT_GLOBS", globs),
            ("CLAUDE_PROJECT_DIR", root),
        ],
    );
    assert!(
        parse_output(&exempt.stdout).is_some(),
        "should produce JSON output"
    );
    assert!(!is_denied(&exempt), "scratchpad path exempt");
    let gate = Gate::new();
    let gated = gate.edit(
        &write_input("/proj/src/s.js"),
        &[("GATEGUARD_EXEMPT_GLOBS", globs)],
    );
    assert!(
        parse_output(&gated.stdout).is_some(),
        "should produce JSON output"
    );
    assert!(is_denied(&gated), "src path still gated");
}

/// Exempt globs are default-off.
#[test]
fn is_default_off_unset_gateguard_exempt_globs_gates_tests() {
    let gate = Gate::new();
    let run = gate.edit(
        &edit_input("/proj/tests/test_x.js"),
        &[("GATEGUARD_EXEMPT_GLOBS", "")],
    );
    assert!(
        parse_output(&run.stdout).is_some(),
        "should produce JSON output"
    );
    assert!(is_denied(&run), "no exemptions when unset");
}

/// Exempt globs are scoped to the project root and match exactly.
#[test]
fn scopes_exempt_globs_to_the_project() {
    let cases: &[(&str, &str, &str, bool)] = &[
        ("services/**", "/proj/services/api.js", "/proj", true),
        ("services/**", "/other/services/api.js", "/proj", false),
        (
            "services/**",
            "/proj/vendor/services/api.js",
            "/proj",
            false,
        ),
        ("services/**", "/proj/my-services/api.js", "/proj", false),
        ("*.md", "/proj/notes.md/outline.txt", "/proj", false),
        ("*.md", "/proj/docs/notes.md", "/proj", false),
        ("*.md", "/other/notes.md", "/proj", false),
        ("README.md", "/proj/readme.md", "/proj", true),
        ("*.md", "./notes.md", "/proj", true),
        ("**/*.md", "/proj/docs/notes.md", "/proj", true),
        ("**/*.md", "/proj/notes.md", "/proj", true),
        ("**/*.md", "../other/notes.md", "/proj", false),
        ("docs/?otes.md", "/proj/docs/notes.md", "/proj", true),
        ("docs?notes.md", "/proj/docs/notes.md", "/proj", false),
        (
            "services/**",
            "C:\\proj\\services\\api.js",
            "C:\\proj",
            true,
        ),
        (
            "services/**",
            "C:\\other\\services\\api.js",
            "C:\\proj",
            false,
        ),
        (
            "/approved/docs/**",
            "/approved/docs/notes.md",
            "/proj",
            true,
        ),
    ];
    let mut failures = Vec::new();
    for (glob, file_path, cwd, exempt) in cases {
        let gate = Gate::new();
        let input =
            json!({ "cwd": cwd, "tool_name": "Edit", "tool_input": { "file_path": file_path } });
        let run = gate.edit(
            &input,
            &[
                ("GATEGUARD_EXEMPT_GLOBS", glob),
                ("CLAUDE_PROJECT_DIR", cwd),
            ],
        );
        if is_denied(&run) == *exempt {
            failures.push(format!("{glob} {file_path} exempt={exempt}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// MultiEdit gates an outside-project entry even when another entry is exempt.
#[test]
fn multiedit_gates_outside_project_targets_even_when_another_target_is_exempt() {
    let gate = Gate::new();
    let input = json!({
        "cwd": "/proj",
        "tool_name": "MultiEdit",
        "tool_input": { "edits": [{ "file_path": "/proj/docs/a.md" }, { "file_path": "/other/docs/b.md" }] }
    });
    let run = gate.edit(
        &input,
        &[
            ("GATEGUARD_EXEMPT_GLOBS", "docs/**"),
            ("CLAUDE_PROJECT_DIR", "/proj"),
        ],
    );
    assert!(is_denied(&run));
    assert!(reason_of(&run).contains("/other/docs/b.md"));
}

struct ExemptLinks {
    base: TempDir,
}

impl ExemptLinks {
    fn new() -> ExemptLinks {
        let base = TempDir::new("gateguard-exempt-link");
        let links = ExemptLinks { base };
        let root = links.root();
        std::fs::create_dir_all(root.join("scratch")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("README.md"), "x").unwrap();
        std::fs::write(root.join("src/app.js"), "x").unwrap();
        std::fs::write(root.join("scratch/notes.md"), "x").unwrap();
        std::os::unix::fs::symlink(root.join("README.md"), root.join("scratch/link.md")).unwrap();
        std::os::unix::fs::symlink(
            root.join("scratch/notes.md"),
            root.join("scratch/notes-link.md"),
        )
        .unwrap();
        std::os::unix::fs::symlink(root.join("src"), root.join("scratch/src-alias")).unwrap();
        std::os::unix::fs::symlink(
            links.base.path().join("real"),
            links.base.path().join("alias"),
        )
        .unwrap();
        links
    }

    fn root(&self) -> std::path::PathBuf {
        self.base.path().join("real/proj")
    }

    fn run(&self, tool: &str, tool_input: Value, glob: &str, root: &Path) -> Option<String> {
        let gate = Gate::new();
        let root_s = root.to_str().unwrap();
        let input = json!({ "cwd": root_s, "tool_name": tool, "tool_input": tool_input });
        let run = gate.edit(
            &input,
            &[
                ("GATEGUARD_EXEMPT_GLOBS", glob),
                ("CLAUDE_PROJECT_DIR", root_s),
            ],
        );
        assert_eq!(run.status, 0, "{}", run.stderr);
        let output = parse_output(&run.stdout)
            .unwrap_or_else(|| panic!("hook output must be JSON: {}", run.stdout));
        if !output["hookSpecificOutput"].is_object() {
            assert_eq!(
                output["tool_name"], tool,
                "a pass-through must echo the tool input"
            );
            return None;
        }
        output["hookSpecificOutput"]["permissionDecision"]
            .as_str()
            .map(str::to_string)
    }
}

fn edit_ab(file_path: &Path) -> Value {
    json!({ "file_path": file_path.to_str().unwrap(), "old_string": "a", "new_string": "b" })
}

/// A symlink in an exempt dir does not exempt a target outside the glob.
#[test]
fn a_symlink_in_an_exempt_dir_does_not_exempt_its_target_outside_the_glob() {
    let links = ExemptLinks::new();
    let root = links.root();
    let absolute = format!("{}/scratch/**", root.to_str().unwrap());
    for glob in ["scratch/**", absolute.as_str()] {
        assert_eq!(
            links
                .run("Edit", edit_ab(&root.join("scratch/link.md")), glob, &root)
                .as_deref(),
            Some("deny"),
            "{glob}"
        );
        assert_eq!(
            links.run("Edit", edit_ab(&root.join("scratch/notes.md")), glob, &root),
            None,
            "control: a plain exempt file still passes"
        );
    }
}

/// A symlink that stays inside the exempt dir keeps the exemption.
#[test]
fn a_symlink_that_stays_inside_the_exempt_dir_keeps_the_exemption() {
    let links = ExemptLinks::new();
    let root = links.root();
    assert_eq!(
        links.run(
            "Edit",
            edit_ab(&root.join("scratch/notes-link.md")),
            "scratch/**",
            &root
        ),
        None
    );
}

/// A new file through a symlinked directory in an exempt dir is not exempt.
#[test]
fn a_new_file_through_a_symlinked_directory_in_an_exempt_dir_is_not_exempt() {
    let links = ExemptLinks::new();
    let root = links.root();
    let created = root.join("scratch/src-alias/new_module.js");
    let input = json!({ "file_path": created.to_str().unwrap(), "content": "x" });
    assert_eq!(
        links.run("Write", input, "scratch/**", &root).as_deref(),
        Some("deny")
    );
}

/// MultiEdit gates a symlinked entry even when its path matches an exempt glob.
#[test]
fn multiedit_gates_a_symlinked_entry_even_when_its_path_matches_an_exempt_glob() {
    let links = ExemptLinks::new();
    let root = links.root();
    let input = json!({ "edits": [
        { "file_path": root.join("scratch/notes.md").to_str().unwrap() },
        { "file_path": root.join("scratch/link.md").to_str().unwrap() }
    ] });
    assert_eq!(
        links
            .run("MultiEdit", input, "scratch/**", &root)
            .as_deref(),
        Some("deny")
    );
}

/// A project reached through a symlinked parent keeps relative and absolute exemptions.
#[test]
fn a_project_reached_through_a_symlinked_parent_keeps_exemptions() {
    let links = ExemptLinks::new();
    let base = links.base.path().to_str().unwrap().to_string();
    let alias_root = links.base.path().join("alias/proj");
    let globs = [
        "scratch/**".to_string(),
        format!("{}/scratch/**", alias_root.to_str().unwrap()),
        format!("{base}/alias/*/scratch/**"),
        format!("{base}/alias/*/SCRATCH/**"),
    ];
    for glob in &globs {
        assert_eq!(
            links.run(
                "Edit",
                edit_ab(&alias_root.join("scratch/notes.md")),
                glob,
                &alias_root
            ),
            None,
            "{glob}"
        );
        assert_eq!(
            links
                .run(
                    "Edit",
                    edit_ab(&alias_root.join("scratch/link.md")),
                    glob,
                    &alias_root
                )
                .as_deref(),
            Some("deny"),
            "{glob}"
        );
    }
}

fn ps_input(tool_name: &str, command: &str) -> Value {
    json!({ "tool_name": tool_name, "tool_input": { "command": command } })
}

fn assert_ps_destructive(run: &Run, label: &str) {
    assert_eq!(run.status, 0, "{label} hook should exit 0");
    assert!(
        parse_output(&run.stdout).is_some(),
        "{label} should produce JSON output"
    );
    assert!(is_denied(run), "{label} should be denied");
    assert!(
        reason_of(run).contains("Destructive command detected"),
        "{label}: {}",
        reason_of(run)
    );
}

/// PowerShell tool-name casing is normalized before destructive classification.
#[test]
#[ignore = "needs task 10a"]
fn normalizes_powershell_tool_name_casing_before_destructive_classification() {
    for tool_name in ["PowerShell", "powershell", "POWERSHELL"] {
        let gate = Gate::new();
        let run = gate.powershell(&ps_input(tool_name, "Remove-Item -Force C:/tmp/demo"), &[]);
        assert_ps_destructive(&run, tool_name);
    }
}

/// The first routine PowerShell command is denied naming its hook id; the retry is allowed.
#[test]
fn denies_the_first_routine_powershell_command_and_allows_its_retry() {
    let gate = Gate::new();
    let input = ps_input("PowerShell", "Get-Date");
    let first = gate.powershell(&input, &[]);
    assert_eq!(first.status, 0, "first PowerShell hook should exit 0");
    assert!(
        parse_output(&first.stdout).is_some(),
        "first PowerShell attempt should produce JSON output"
    );
    assert!(
        is_denied(&first),
        "first routine PowerShell command should be denied"
    );
    assert!(
        reason_of(&first).contains("pre:powershell:gateguard-fact-force"),
        "recovery guidance should name the independently configurable PowerShell hook ID"
    );
    let retry = gate.powershell(&input, &[]);
    assert_eq!(retry.status, 0, "PowerShell retry should exit 0");
    let output = parse_output(&retry.stdout).expect("PowerShell retry should produce JSON output");
    if output["hookSpecificOutput"].is_object() {
        assert_ne!(
            output["hookSpecificOutput"]["permissionDecision"], "deny",
            "routine PowerShell retry should be allowed"
        );
    } else {
        assert_eq!(output["tool_name"], "PowerShell");
    }
}

/// Direct and nested destructive PowerShell commands are denied.
#[test]
#[ignore = "needs task 10a"]
fn denies_direct_and_nested_destructive_powershell_commands() {
    let encoded =
        "UgBlAG0AbwB2AGUALQBJAHQAZQBtACAALQBGAG8AcgBjAGUAIABDADoALwB0AG0AcAAvAGQAZQBtAG8A";
    let encoded_command = format!("pwsh -EncodedCommand:{encoded}");
    let commands: Vec<&str> = vec![
        "Remove-Item -Recurse C:/tmp/demo",
        "rp -Force HKCU:/Software/Demo -Name setting",
        "Clear-Disk -Number 2 -RemoveData -Confirm:$false",
        "pwsh -Command \"Remove-Item -Force C:/tmp/demo\"",
        "pwsh -Command:\"Remove-Item -Force C:/tmp/demo\"",
        &encoded_command,
        "$payload='Remove-Item -Force C:/tmp/demo'; pwsh -Command $payload",
        "$payload='Remove-Item -Force C:/tmp/demo'; pwsh -Command \"$payload\"",
        "$payload='Remove-Item -Force C:/tmp/demo'; pwsh -Command \"Write-Output ready; $payload\"",
        "$payload='Remove-Item'; pwsh -Command $payload -Force C:/tmp/demo",
        "$cmd='Remove-Item'; Set-Alias zap $cmd; zap -Force C:/tmp/demo",
        "$cmd='Remove-Item'; Set-Alias -Name zap $cmd; zap -Force C:/tmp/demo",
        "$cmd='Remove-Item'; Set-Alias -Scope Global -Name zap $cmd; zap -Force C:/tmp/demo",
        "$cmd='Remove-Item'; New-Alias -Description demo -Name zap $cmd; zap -Force C:/tmp/demo",
        "$cmd='Remove-Item'; sal -Option AllScope -Name zap $cmd; zap -Force C:/tmp/demo",
        "Set-Alias -Unknown demo -Name zap Write-Output; zap ok",
        "Set-Alias -Name zap Remove-Item; zap -Force C:/tmp/demo",
        "Set-Alias -Name zap $cmd; zap -Force C:/tmp/demo",
        "$cmd='Remove-Item'; Set-Alias -Value $cmd zap; zap -Force C:/tmp/demo",
        "$payload='Remove-Item -Force C:/tmp/demo'; $payload | pwsh -Command -",
        "$payload='Remove-Item -Force C:/tmp/demo'; Write-Output $payload | pwsh -Command -",
        "Set-Alias zap $cmd; zap -Force C:/tmp/demo; $cmd='Write-Output'",
        "$payload | pwsh -Command -; $payload='Write-Output ok'",
        "pwsh -Command \"Write-Output ready; $runtimePayload\"",
        "pwsh -Command $runtimePayload -Force C:/tmp/demo",
        "Write-Output \"$(Remove-Item -Force C:/tmp/demo)\"",
        "& { Remove-Item -Force C:/tmp/demo }",
        "if ($true) { Remove-Item -Force C:/tmp/demo }",
        "@(Remove-Item -Force C:/tmp/demo)",
        "cmd /c \"rd /s /q C:/tmp/demo\"",
        "Remove-Item `\n-Force C:/tmp/demo",
        "# (\nRemove-Item -Force C:/tmp/demo",
        "<# ignored <# #> Remove-Item -Force C:/tmp/demo",
        "function cleanup { Remove-Item -Force C:/tmp/demo }; if ($true) { cleanup }",
        "cmd /c pwsh -Command \"Remove-Item -Force C:/tmp/demo\"",
        "@\"\n\" # $(Remove-Item -Force C:/tmp/demo)\n\"@",
        "& \u{2018}Remove-Item\u{2019} -Force C:/tmp/demo",
        "Invoke-Expression $runtimeValue",
        "pwsh -Command \"$payload\"; $payload = \"Write-Output ok\"",
    ];
    for command in commands {
        let gate = Gate::new();
        let run = gate.powershell(&ps_input("PowerShell", command), &[]);
        assert_ps_destructive(&run, command);
    }
}

/// Benign PowerShell passes once the shared routine shell gate is satisfied.
#[test]
fn allows_benign_powershell_after_the_shared_routine_shell_gate_is_satisfied() {
    let gate = Gate::new();
    gate.write_state(&json!({ "checked": ["__bash_session__"], "last_active": now_ms() }));
    for command in ["Get-ChildItem C:/tmp", "Remove-Item C:/tmp/notes.txt"] {
        let run = gate.powershell(&ps_input("PowerShell", command), &[]);
        assert_eq!(run.status, 0, "{command} hook should exit 0");
        let output = parse_output(&run.stdout)
            .unwrap_or_else(|| panic!("{command} should produce JSON output"));
        if output["hookSpecificOutput"].is_object() {
            assert_ne!(
                output["hookSpecificOutput"]["permissionDecision"], "deny",
                "{command} should not receive a destructive denial"
            );
        } else {
            assert_eq!(output["tool_name"], "PowerShell");
        }
    }
}

/// A first-touch Edit denial names the file and warns about applied batch siblings (#3136).
#[test]
fn first_touch_edit_denial_warns_about_applied_batch_siblings() {
    let gate = Gate::new();
    let edit_a = json!({ "tool_name": "Edit", "tool_input": { "file_path": "/src/batch-target.js", "old_string": "a", "new_string": "b" } });
    let edit_b = json!({ "tool_name": "Edit", "tool_input": { "file_path": "/src/batch-target.js", "old_string": "c", "new_string": "d" } });
    let first = gate.edit(&edit_a, &[]);
    assert!(is_denied(&first), "first edit of the batch is gated");
    let reason = reason_of(&first);
    assert!(
        reason.contains("/src/batch-target.js"),
        "denial names the exact file"
    );
    assert!(
        reason.contains("parallel batch"),
        "denial warns that batch siblings may already have been applied"
    );
    assert!(
        reason.contains("Re-read"),
        "denial tells the agent to re-read the file"
    );
    let second = gate.edit(&edit_b, &[]);
    assert!(!is_denied(&second), "batch sibling is not re-gated");
}

/// The condensed Edit denial keeps the batch-sibling warning on one line (#3136).
#[test]
fn condensed_edit_denial_also_warns_about_applied_batch_siblings() {
    let gate = Gate::new();
    write_denials(&gate, json!(3), json!([]));
    let run = gate.edit(&bare_edit("/src/batch-condensed.js"), &[]);
    assert!(is_denied(&run));
    let reason = reason_of(&run);
    assert!(
        reason.contains("parallel batch"),
        "condensed denial keeps the batch-sibling warning"
    );
    assert!(
        !reason.contains('\n'),
        "condensed denial stays a single line"
    );
}

/// First-touch Write and MultiEdit denials warn about applied batch siblings (#3136).
#[test]
fn first_touch_write_and_multiedit_denials_warn_about_applied_batch_siblings() {
    let gate = Gate::new();
    let write = gate.edit(&write_input("/src/batch-new.js"), &[]);
    assert!(is_denied(&write));
    assert!(
        reason_of(&write).contains("parallel batch"),
        "Write denial carries the batch-sibling warning"
    );
    let multi = gate.edit(&multi_edit_input(&["/src/batch-multi.js"]), &[]);
    assert!(is_denied(&multi));
    assert!(
        reason_of(&multi).contains("parallel batch"),
        "MultiEdit denial carries the batch-sibling warning"
    );
}

const BATCH_TARGET: &str = "/proj-batch/src/table.js";

struct Batch {
    gate: Gate,
    seq: std::cell::Cell<usize>,
}

struct BatchOutcome {
    decision: Option<String>,
    reason: String,
}

fn user_text(text: &str) -> Value {
    json!({ "type": "user", "message": { "role": "user", "content": text } })
}

fn assistant_calls(message_id: &str, calls: &[(&str, &str, Value)]) -> Value {
    let content: Vec<Value> = calls
        .iter()
        .map(|(id, name, input)| json!({ "type": "tool_use", "id": id, "name": name, "input": input }))
        .collect();
    json!({ "type": "assistant", "message": { "id": message_id, "role": "assistant", "content": content } })
}

fn denied_results(ids: &[&str]) -> Value {
    let content: Vec<Value> = ids
        .iter()
        .map(|id| json!({ "type": "tool_result", "tool_use_id": id, "is_error": true, "content": "denied" }))
        .collect();
    json!({ "type": "user", "message": { "role": "user", "content": content } })
}

fn batch_edit(file_path: &str, old_string: &str) -> Value {
    json!({ "file_path": file_path, "old_string": old_string, "new_string": format!("{old_string}2") })
}

impl Batch {
    fn new() -> Batch {
        Batch {
            gate: Gate::new(),
            seq: std::cell::Cell::new(0),
        }
    }

    fn reset(&mut self) {
        self.gate = Gate::new();
    }

    fn transcript(&self, records: &[Value]) -> String {
        self.seq.set(self.seq.get() + 1);
        let file = self
            .gate
            .dir
            .path()
            .join(format!("batch-{}.jsonl", self.seq.get()));
        let body: String = records.iter().map(|r| format!("{r}\n")).collect();
        std::fs::write(&file, body).unwrap();
        file.to_str().unwrap().to_string()
    }

    fn run(
        &self,
        tool: &str,
        tool_input: &Value,
        transcript: &str,
        tool_use_id: &str,
    ) -> BatchOutcome {
        let mut payload =
            json!({ "tool_name": tool, "tool_input": tool_input, "cwd": "/proj-batch" });
        if !transcript.is_empty() {
            payload["transcript_path"] = json!(transcript);
        }
        if !tool_use_id.is_empty() {
            payload["tool_use_id"] = json!(tool_use_id);
        }
        let run = self.gate.edit(
            &payload,
            &[
                ("CLAUDE_PROJECT_DIR", "/proj-batch"),
                ("CLAUDE_TRANSCRIPT_PATH", ""),
            ],
        );
        BatchOutcome {
            decision: decision_of(&run),
            reason: reason_of(&run),
        }
    }

    fn denials(&self) -> Value {
        denial_count(&self.gate)
    }
}

fn denied(outcome: &BatchOutcome) -> bool {
    outcome.decision.as_deref() == Some("deny")
}

/// A same-batch sibling of a first-touch denial is denied; the retry passes (#3936).
#[test]
fn same_batch_sibling_of_a_first_touch_denial_is_denied_and_the_retry_passes() {
    let b = Batch::new();
    let batch = [
        ("toolu_tbl_a", "Edit", batch_edit(BATCH_TARGET, "head")),
        ("toolu_tbl_b", "Edit", batch_edit(BATCH_TARGET, "body")),
    ];
    let t = b.transcript(&[
        user_text("fix the table"),
        assistant_calls("msg_tbl_1", &batch),
    ]);
    let first = b.run("Edit", &batch[0].2, &t, "toolu_tbl_a");
    assert!(denied(&first), "first touch is denied");
    assert!(
        first.reason.contains(&format!(
            "Other edits to {BATCH_TARGET} from this batch are denied too"
        )),
        "locked note expected, got: {}",
        first.reason
    );
    assert!(
        first.reason.contains("may already have been applied"),
        "locked denial still requires re-reading earlier edits"
    );
    assert!(
        !first.reason.contains("file is unchanged"),
        "a lock cannot prove no earlier sibling applied"
    );
    let sibling = b.run("Edit", &batch[1].2, &t, "toolu_tbl_b");
    assert!(denied(&sibling), "same-batch sibling is denied");
    assert!(
        sibling
            .reason
            .contains("in this same batch was denied at first touch"),
        "{}",
        sibling.reason
    );
    assert!(
        sibling.reason.contains(BATCH_TARGET),
        "sibling denial names the file"
    );
    assert_eq!(
        b.denials(),
        json!(1),
        "a same-batch denial is not a new first-touch denial"
    );
    let retry = [
        ("toolu_tbl_c", "Edit", batch_edit(BATCH_TARGET, "head")),
        ("toolu_tbl_d", "Edit", batch_edit(BATCH_TARGET, "body")),
    ];
    let later = b.transcript(&[
        user_text("fix the table"),
        assistant_calls("msg_tbl_1", &batch),
        denied_results(&["toolu_tbl_a", "toolu_tbl_b"]),
        assistant_calls("msg_tbl_2", &retry),
    ]);
    assert!(
        !denied(&b.run("Edit", &retry[0].2, &later, "toolu_tbl_c")),
        "retry from a later message passes"
    );
    assert!(
        !denied(&b.run("Edit", &retry[1].2, &later, "toolu_tbl_d")),
        "resent sibling passes"
    );
    assert_eq!(b.denials(), json!(1), "still one denial");
}

/// One record per tool_use with a shared message id is one batch (#3936).
#[test]
fn one_record_per_tool_use_with_a_shared_message_id_is_one_batch() {
    let b = Batch::new();
    let a = ("toolu_split_a", "Edit", batch_edit(BATCH_TARGET, "x"));
    let c = ("toolu_split_b", "Edit", batch_edit(BATCH_TARGET, "y"));
    let t = b.transcript(&[
        user_text("go"),
        assistant_calls("msg_split", std::slice::from_ref(&a)),
        assistant_calls("msg_split", std::slice::from_ref(&c)),
    ]);
    assert!(denied(&b.run("Edit", &a.2, &t, a.0)));
    assert!(
        denied(&b.run("Edit", &c.2, &t, c.0)),
        "sibling in a separate record of the same message is denied"
    );
}

/// The batch lock is per file (#3936).
#[test]
fn the_lock_is_per_file() {
    let b = Batch::new();
    let other = "/proj-batch/src/other.js";
    let batch = [
        ("toolu_pf_a", "Edit", batch_edit(BATCH_TARGET, "x")),
        ("toolu_pf_b", "Edit", batch_edit(other, "y")),
    ];
    let t = b.transcript(&[user_text("go"), assistant_calls("msg_pf", &batch)]);
    assert!(denied(&b.run("Edit", &batch[0].2, &t, batch[0].0)));
    let second = b.run("Edit", &batch[1].2, &t, batch[1].0);
    assert!(
        denied(&second),
        "other file is gated on its own first touch"
    );
    assert!(
        !second.reason.contains("in this same batch was denied"),
        "not a same-batch denial"
    );
    assert_eq!(b.denials(), json!(2));
}

/// Without a located batch the #3136 behavior holds: siblings pass (#3936).
#[test]
fn no_located_batch_keeps_the_3136_behavior() {
    let mut b = Batch::new();
    let batch = [
        ("toolu_nl_a", "Edit", batch_edit(BATCH_TARGET, "x")),
        ("toolu_nl_b", "Edit", batch_edit(BATCH_TARGET, "y")),
    ];
    let t = b.transcript(&[user_text("go"), assistant_calls("msg_nl", &batch)]);
    let first = b.run("Edit", &batch[0].2, &t, "");
    assert!(denied(&first));
    assert!(
        first.reason.contains("may already have been applied"),
        "unlocked denial keeps the partial-application warning"
    );
    assert!(
        !denied(&b.run("Edit", &batch[1].2, &t, "")),
        "sibling without tool_use_id passes"
    );
    let locks = &b.gate.read_state()["batch_locks"];
    assert!(
        locks.is_null() || locks.as_object().is_some_and(|o| o.is_empty()),
        "nothing locked"
    );
    b.reset();
    let stale = b.transcript(&[user_text("go")]);
    assert!(denied(&b.run("Edit", &batch[0].2, &stale, "toolu_nl_a")));
    assert!(
        !denied(&b.run("Edit", &batch[1].2, &stale, "toolu_nl_b")),
        "unlocated sibling passes"
    );
}

/// MultiEdit and NotebookEdit siblings of a locked file are denied (#3936).
#[test]
fn multiedit_and_notebookedit_siblings_of_a_locked_file_are_denied() {
    let b = Batch::new();
    let notebook = "/proj-batch/nb/analysis.ipynb";
    let batch = [
        ("toolu_me_a", "Edit", batch_edit(BATCH_TARGET, "x")),
        (
            "toolu_me_b",
            "MultiEdit",
            json!({ "edits": [batch_edit(BATCH_TARGET, "y")] }),
        ),
        (
            "toolu_me_c",
            "NotebookEdit",
            json!({ "notebook_path": notebook, "new_source": "x" }),
        ),
        (
            "toolu_me_d",
            "NotebookEdit",
            json!({ "notebook_path": notebook, "new_source": "y" }),
        ),
    ];
    let t = b.transcript(&[user_text("go"), assistant_calls("msg_me", &batch)]);
    assert!(denied(&b.run("Edit", &batch[0].2, &t, batch[0].0)));
    let multi = b.run("MultiEdit", &batch[1].2, &t, batch[1].0);
    assert!(
        denied(&multi),
        "MultiEdit entry for the locked file is denied"
    );
    assert!(
        multi.reason.contains("in this same batch was denied"),
        "{}",
        multi.reason
    );
    assert!(
        denied(&b.run("NotebookEdit", &batch[2].2, &t, batch[2].0)),
        "notebook first touch"
    );
    assert!(
        denied(&b.run("NotebookEdit", &batch[3].2, &t, batch[3].0)),
        "notebook sibling denied"
    );
}

/// A sibling of a denied Write in the same batch is denied (#3936).
#[test]
fn a_write_sibling_of_a_denied_write_in_the_same_batch_is_denied() {
    let b = Batch::new();
    let created = "/proj-batch/src/new-module.js";
    let batch = [
        (
            "toolu_w_a",
            "Write",
            json!({ "file_path": created, "content": "a" }),
        ),
        ("toolu_w_b", "Edit", batch_edit(created, "a")),
    ];
    let t = b.transcript(&[user_text("go"), assistant_calls("msg_w", &batch)]);
    let first = b.run("Write", &batch[0].2, &t, batch[0].0);
    assert!(denied(&first));
    assert!(first.reason.contains("are denied too"), "{}", first.reason);
    assert!(denied(&b.run("Edit", &batch[1].2, &t, batch[1].0)));
}

/// The condensed denial carries the locked note on one line (#3936).
#[test]
fn condensed_denial_carries_the_locked_note_on_one_line() {
    let b = Batch::new();
    write_denials(&b.gate, json!(3), json!([]));
    let a = ("toolu_cd_a", "Edit", batch_edit(BATCH_TARGET, "x"));
    let t = b.transcript(&[
        user_text("go"),
        assistant_calls("msg_cd", std::slice::from_ref(&a)),
    ]);
    let out = b.run("Edit", &a.2, &t, a.0);
    assert!(denied(&out));
    assert!(out.reason.contains("are denied too"), "{}", out.reason);
    assert!(
        !out.reason.contains('\n'),
        "condensed denial stays a single line"
    );
}

/// Malformed batch_locks entries in the state file are ignored (#3936).
#[test]
fn malformed_batch_locks_in_the_state_file_are_ignored() {
    let b = Batch::new();
    let t = b.transcript(&[
        user_text("go"),
        assistant_calls(
            "msg_bad",
            &[("toolu_bad", "Edit", batch_edit(BATCH_TARGET, "x"))],
        ),
    ]);
    let bads = [
        json!({ "batch": 5, "at": 1 }),
        json!({ "batch": "", "at": 1 }),
        json!({ "batch": "msg_bad" }),
        json!("msg_bad"),
        Value::Null,
    ];
    for bad in bads {
        b.gate.write_state(&json!({
            "checked": [BATCH_TARGET],
            "last_active": now_ms(),
            "fact_force_denials": 1,
            "batch_locks": { BATCH_TARGET: bad }
        }));
        assert!(
            !denied(&b.run("Edit", &batch_edit(BATCH_TARGET, "x"), &t, "toolu_bad")),
            "ignored: {bad}"
        );
    }
    std::fs::create_dir_all(b.gate.state_dir()).unwrap();
    std::fs::write(
        b.gate.state_file(),
        format!(
            "{{\"checked\":[\"{BATCH_TARGET}\"],\"last_active\":{},\"fact_force_denials\":1,\"batch_locks\":{{\"__proto__\":{{\"batch\":\"msg_bad\",\"at\":1}}}}}}",
            now_ms()
        ),
    )
    .unwrap();
    assert!(
        !denied(&b.run("Edit", &batch_edit(BATCH_TARGET, "x"), &t, "toolu_bad")),
        "prototype key ignored"
    );
}

/// a.py, ./a.py and the absolute spelling share one checked key.
#[test]
fn relative_dot_and_absolute_spellings_share_one_checked_key() {
    let gate = Gate::new();
    let env = [("CLAUDE_PROJECT_DIR", "/proj-keys")];
    assert!(
        is_denied(&gate.edit(&edit_input("a.py"), &env)),
        "first touch of a.py is denied"
    );
    assert!(
        !is_denied(&gate.edit(&edit_input("./a.py"), &env)),
        "./a.py is the same file"
    );
    assert!(
        !is_denied(&gate.edit(&edit_input("/proj-keys/a.py"), &env)),
        "absolute spelling is the same file"
    );
    assert_eq!(denial_count(&gate), json!(1), "exactly one denial counted");
}

/// A raw key from an older state file still counts as checked.
#[test]
fn raw_key_from_an_older_state_file_still_counts_as_checked() {
    let gate = Gate::new();
    write_denials(&gate, json!(1), json!(["a.py"]));
    let run = gate.edit(&edit_input("a.py"), &[("CLAUDE_PROJECT_DIR", "/proj-keys")]);
    assert!(!is_denied(&run), "raw legacy key must not be re-denied");
    assert_eq!(denial_count(&gate), json!(1), "no new denial counted");
}

/// A Windows root folds separators and case into one key.
#[test]
fn windows_root_folds_separators_and_case_into_one_key() {
    let gate = Gate::new();
    let env = [("CLAUDE_PROJECT_DIR", "C:\\proj")];
    assert!(
        is_denied(&gate.edit(&write_input("src\\a.py"), &env)),
        "first touch is denied"
    );
    assert!(
        !is_denied(&gate.edit(&write_input("c:/proj/src/a.py"), &env)),
        "forward-slash lowercase spelling is the same file"
    );
    assert!(
        !is_denied(&gate.edit(&write_input("C:\\PROJ\\src\\A.py"), &env)),
        "case differs only on win32"
    );
    assert_eq!(denial_count(&gate), json!(1), "exactly one denial counted");
}

/// MultiEdit entries use the canonical key.
#[test]
fn multiedit_entries_use_the_canonical_key() {
    let gate = Gate::new();
    let env = [("CLAUDE_PROJECT_DIR", "/proj-keys")];
    assert!(is_denied(&gate.edit(&edit_input("b.py"), &env)));
    let multi = gate.edit(&multi_edit_input(&["./b.py"]), &env);
    assert!(
        !is_denied(&multi),
        "MultiEdit on ./b.py matches the checked b.py"
    );
    assert_eq!(denial_count(&gate), json!(1), "exactly one denial counted");
}

/// A relative target resolves against data.cwd before CLAUDE_PROJECT_DIR.
#[test]
fn relative_target_resolves_against_data_cwd_before_claude_project_dir() {
    let gate = Gate::new();
    let env = [("CLAUDE_PROJECT_DIR", "/proj-cwd")];
    let edit = |file_path: &str| {
        let mut input = edit_input(file_path);
        input["cwd"] = json!("/proj-cwd/sub");
        gate.edit(&input, &env)
    };
    assert!(
        is_denied(&edit("src/a.py")),
        "first touch of src/a.py (cwd sub) is denied"
    );
    assert!(
        !is_denied(&edit("/proj-cwd/sub/src/a.py")),
        "absolute spelling of the same file is checked"
    );
    assert!(
        is_denied(&edit("/proj-cwd/src/a.py")),
        "a different file under the project root is gated"
    );
    assert_eq!(
        denial_count(&gate),
        json!(2),
        "two distinct files, two denials"
    );
}

/// Without data.cwd a relative target resolves against CLAUDE_PROJECT_DIR.
#[test]
fn without_data_cwd_a_relative_target_resolves_against_claude_project_dir() {
    let gate = Gate::new();
    let env = [("CLAUDE_PROJECT_DIR", "/proj-cwd")];
    assert!(is_denied(&gate.edit(&edit_input("src/a.py"), &env)));
    assert!(
        !is_denied(&gate.edit(&edit_input("/proj-cwd/src/a.py"), &env)),
        "project-root fallback unchanged"
    );
}

fn class_denial_reason(gate: &Gate, tool: &str, file_path: &str, env: &[(&str, &str)]) -> String {
    let tool_input = if tool == "MultiEdit" {
        json!({ "edits": [{ "file_path": file_path, "old_string": "a", "new_string": "b" }] })
    } else {
        json!({ "file_path": file_path, "old_string": "a", "new_string": "b", "content": "x" })
    };
    let mut vars = vec![("CLAUDE_PROJECT_DIR", "/proj-classes")];
    vars.extend_from_slice(env);
    let run = gate.edit(
        &json!({ "tool_name": tool, "tool_input": tool_input }),
        &vars,
    );
    assert!(
        is_denied(&run),
        "{tool} {file_path} should be denied: {}",
        run.stdout
    );
    reason_of(&run)
}

fn assert_no_code_questions(reason: &str) {
    assert!(
        !reason.contains("call this new file"),
        "must not ask the code Write questions"
    );
    assert!(
        !reason.contains("import/require"),
        "must not ask the code Edit questions"
    );
    assert!(
        !reason.contains("public functions/classes"),
        "must not ask the code Edit questions"
    );
}

fn assert_frame(reason: &str, verb: &str, file: &str) {
    assert!(
        reason.starts_with("[Fact-Forcing Gate]\n\n"),
        "keeps the gate header"
    );
    assert!(
        reason.contains(&format!("Before {verb} {file}, present these facts:")),
        "header names {verb} {file}"
    );
    assert!(
        reason.contains(QUOTE_LINE),
        "ends with the verbatim-instruction line"
    );
    assert!(
        reason.contains(&format!(
            "If this call was sent in a parallel batch, other edits to {file}"
        )),
        "keeps batch-sibling warning"
    );
    assert!(reason.contains(RETRY_LINE), "keeps the closing retry line");
    assert!(
        reason.contains("GATEGUARD_EXEMPT_GLOBS"),
        "keeps the path-scoped recovery hint"
    );
}

/// A first-touch Write of docs/guide.md asks prose questions, not code questions.
#[test]
fn first_touch_write_of_docs_guide_md_asks_prose_questions() {
    let gate = Gate::new();
    let reason = class_denial_reason(&gate, "Write", "docs/guide.md", &[]);
    assert_frame(&reason, "creating", "docs/guide.md");
    assert!(
        reason.contains("supersedes or duplicates"),
        "asks what it supersedes"
    );
    assert!(
        reason.contains("linked or referenced from"),
        "asks where it is linked from"
    );
    assert!(
        reason.contains("why a new file rather than editing an existing one"),
        "asks why a new file"
    );
    assert!(
        reason.contains(&format!("4. {QUOTE_LINE}")),
        "quote is item 4"
    );
    assert_no_code_questions(&reason);
}

/// A first-touch Edit of docs/guide.md asks prose Edit questions.
#[test]
fn first_touch_edit_of_docs_guide_md_asks_prose_edit_questions() {
    let gate = Gate::new();
    let reason = class_denial_reason(&gate, "Edit", "docs/guide.md", &[]);
    assert_frame(&reason, "editing", "docs/guide.md");
    assert!(
        reason.contains("reference the section being changed"),
        "asks what references the section"
    );
    assert!(
        reason.contains("corrects or adds"),
        "asks what the change corrects or adds"
    );
    assert!(
        reason.contains(&format!("3. {QUOTE_LINE}")),
        "quote is item 3"
    );
    assert!(
        !reason.contains("supersedes"),
        "Write-only prose question absent"
    );
    assert_no_code_questions(&reason);
}

/// Skill, agent and CLAUDE.md files get instruction questions.
#[test]
fn instruction_files_get_instruction_questions() {
    let gate = Gate::new();
    for file in ["skills/x/SKILL.md", ".claude/agents/a.md", "CLAUDE.md"] {
        let reason = class_denial_reason(&gate, "Write", file, &[]);
        assert_frame(&reason, "creating", file);
        assert!(
            reason.contains("harness/loader"),
            "{file}: asks which harness reads it"
        );
        assert!(
            reason.contains("agent behaviour changes"),
            "{file}: asks what behaviour changes"
        );
        assert!(
            reason.contains("instruction, skill, or agent file already covers"),
            "{file}: asks for existing coverage"
        );
        assert!(
            reason.contains(&format!("4. {QUOTE_LINE}")),
            "{file}: quote is item 4"
        );
        assert_no_code_questions(&reason);
    }
}

fn code_line(text: &str) -> String {
    text.replace("{SEARCH}", SEARCH_HINT)
}

/// Code Write and Edit denials keep their text byte-identical.
#[test]
fn src_a_py_write_and_edit_keep_the_code_text_byte_identical() {
    let gate = Gate::new();
    let env = [("CLAUDE_PROJECT_DIR", "/proj-classes")];
    let write = gate.edit(
        &json!({ "tool_name": "Write", "tool_input": { "file_path": "src/a.py", "content": "import json\n" } }),
        &env,
    );
    assert!(is_denied(&write), "src/a.py should be denied");
    let expected_write = code_line(
        "[Fact-Forcing Gate]\n\nBefore creating src/a.py, present these facts:\n\n1. Name the file(s) and line(s) that will call this new file\n2. Confirm no existing file serves the same purpose {SEARCH}\n3. If this file reads/writes data files, show field names, structure, and date format (use redacted or synthetic values, not raw production data)\n4. Quote the user's current instruction verbatim\n\nIf this call was sent in a parallel batch, other edits to src/a.py from that batch may already have been applied. Re-read the file before building on them.\n\nPresent the facts, then retry the same operation.\n",
    );
    let reason = reason_of(&write);
    assert!(
        reason.starts_with(&expected_write),
        "code Write block unchanged: {reason}"
    );
    let edit = gate.edit(
        &json!({ "tool_name": "Edit", "tool_input": { "file_path": "src/b.py", "old_string": "def load(path):", "new_string": "def load_json(path):" } }),
        &env,
    );
    assert!(is_denied(&edit), "src/b.py should be denied");
    let expected_edit = code_line(
        "[Fact-Forcing Gate]\n\nBefore editing src/b.py, present these facts:\n\n1. List ALL files that import/require this file {SEARCH}\n2. List the public functions/classes affected by this change\n3. If this file reads/writes data files, show field names, structure, and date format (use redacted or synthetic values, not raw production data)\n4. Quote the user's current instruction verbatim\n\nIf this call was sent in a parallel batch, other edits to src/b.py from that batch may already have been applied. Re-read the file before building on them.\n\nPresent the facts, then retry the same operation.\n",
    );
    let reason = reason_of(&edit);
    assert!(
        reason.starts_with(&expected_edit),
        "code Edit block unchanged: {reason}"
    );
}

/// Test files get test questions.
#[test]
fn test_files_get_test_questions() {
    let gate = Gate::new();
    for file in ["src/a.test.ts", "tests/helpers.js"] {
        let reason = class_denial_reason(&gate, "Write", file, &[]);
        assert_frame(&reason, "creating", file);
        assert!(
            reason.contains("behaviour is under test"),
            "{file}: asks what is under test"
        );
        assert!(
            reason.contains("existing test file(s)"),
            "{file}: asks for existing test files"
        );
        assert!(
            reason.contains(&format!("3. {QUOTE_LINE}")),
            "{file}: quote is item 3"
        );
        assert_no_code_questions(&reason);
    }
}

/// Config files get config questions.
#[test]
fn config_files_get_config_questions() {
    let gate = Gate::new();
    for file in ["config/app.yaml", ".env.local"] {
        let reason = class_denial_reason(&gate, "Write", file, &[]);
        assert_frame(&reason, "creating", file);
        assert!(
            reason.contains("process/tool reads this file"),
            "{file}: asks what reads it"
        );
        assert!(
            reason.contains("effect of the change"),
            "{file}: asks for the effect"
        );
        assert!(
            reason.contains("no secrets or credentials"),
            "{file}: asks about secrets"
        );
        assert!(
            reason.contains(&format!("4. {QUOTE_LINE}")),
            "{file}: quote is item 4"
        );
        assert_no_code_questions(&reason);
    }
}

fn q(id: &str) -> String {
    match id {
        "importers" => format!("List ALL files that import/require this file {SEARCH_HINT}"),
        "publicApi" => "List the public functions/classes affected by this change".to_string(),
        "localCallers" => format!("List the call sites in this file or its module that rely on the changed behaviour {SEARCH_HINT}"),
        "callers" => "Name the file(s) and line(s) that will call this new file".to_string(),
        "noDuplicate" => format!("Confirm no existing file serves the same purpose {SEARCH_HINT}"),
        "dataSchema" => "If this file reads/writes data files, show field names, structure, and date format (use redacted or synthetic values, not raw production data)".to_string(),
        "external" => "Name what outside this repository decides the format, units, timezone or protocol semantics here (the consumer, the producer, or a stated convention), or state that the choice is unconstrained".to_string(),
        "quote" => QUOTE_LINE.to_string(),
        other => panic!("unknown question {other}"),
    }
}

fn qs(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| q(id)).collect()
}

const FULL_EDIT: &[&str] = &["importers", "publicApi", "dataSchema", "quote"];
const FULL_WRITE: &[&str] = &["callers", "noDuplicate", "dataSchema", "quote"];

fn profile_reason(tool: &str, tool_input: Value, env: &[(&str, &str)]) -> String {
    let gate = Gate::new();
    let mut vars = vec![("CLAUDE_PROJECT_DIR", "/proj-profile")];
    vars.extend_from_slice(env);
    let run = gate.edit(
        &json!({ "tool_name": tool, "tool_input": tool_input }),
        &vars,
    );
    assert!(
        is_denied(&run),
        "{tool} {tool_input} should be denied: {}",
        run.stdout
    );
    reason_of(&run)
}

fn listed_questions(reason: &str) -> Vec<String> {
    let re = regex::Regex::new(r"^\d+\. ").unwrap();
    reason
        .lines()
        .filter(|line| re.is_match(line))
        .map(|line| re.replace(line, "").into_owned())
        .collect()
}

fn edit_change(file_path: &str, old: &str, new: &str) -> Value {
    json!({ "file_path": file_path, "old_string": old, "new_string": new })
}

/// An Edit that changes an exported signature asks for importers and the affected public API.
#[test]
fn an_edit_that_changes_an_exported_signature_asks_for_importers_and_public_api() {
    let reason = profile_reason(
        "Edit",
        edit_change(
            "src/api.js",
            "export function load(a) {",
            "export function load(a, b) {",
        ),
        &[],
    );
    assert_eq!(
        listed_questions(&reason),
        qs(&["importers", "publicApi", "quote"])
    );
    assert_frame(&reason, "editing", "src/api.js");
}

/// An Edit of a function body asks for local call sites instead of importers.
#[test]
fn an_edit_of_a_function_body_asks_for_call_sites_instead_of_importers() {
    let reason = profile_reason(
        "Edit",
        edit_change("src/calc.js", "  return a + 1;", "  return a * 2;"),
        &[],
    );
    assert_eq!(listed_questions(&reason), qs(&["localCallers", "quote"]));
    assert_frame(&reason, "editing", "src/calc.js");
}

/// An Edit that handles data keeps the data-schema question.
#[test]
fn an_edit_that_handles_data_keeps_the_data_schema_question() {
    let reason = profile_reason(
        "Edit",
        edit_change("src/calc.py", "    x = 1", "    rows = json.load(fh)"),
        &[],
    );
    assert_eq!(
        listed_questions(&reason),
        qs(&["localCallers", "dataSchema", "quote"])
    );
}

/// GATEGUARD_EXTERNAL_CONTRACT_QUESTION truthy values add the external-contract question beside data-schema.
#[test]
fn external_contract_question_truthy_adds_the_question_beside_data_schema() {
    for value in ["1", "true", "ON"] {
        let env = [("GATEGUARD_EXTERNAL_CONTRACT_QUESTION", value)];
        let data = profile_reason(
            "Edit",
            edit_change("src/calc.py", "    x = 1", "    rows = json.load(fh)"),
            &env,
        );
        assert_eq!(
            listed_questions(&data),
            qs(&["localCallers", "dataSchema", "external", "quote"]),
            "{value}"
        );
        let unknown = profile_reason("Edit", edit_change("src/a.rb", "a", "b"), &env);
        assert_eq!(
            listed_questions(&unknown),
            qs(&["importers", "publicApi", "dataSchema", "external", "quote"]),
            "{value}"
        );
        let no_data = profile_reason(
            "Edit",
            edit_change("src/calc.js", "  return a + 1;", "  return a * 2;"),
            &env,
        );
        assert_eq!(
            listed_questions(&no_data),
            qs(&["localCallers", "quote"]),
            "no data, no external-contract"
        );
    }
}

/// GATEGUARD_EXTERNAL_CONTRACT_QUESTION falsy values keep the original four code questions.
#[test]
fn external_contract_question_falsy_keeps_the_original_four_code_questions() {
    for value in ["", "0", "false", "off"] {
        let reason = profile_reason(
            "Edit",
            edit_change("src/a.rb", "a", "b"),
            &[("GATEGUARD_EXTERNAL_CONTRACT_QUESTION", value)],
        );
        assert_eq!(listed_questions(&reason), qs(FULL_EDIT), "{value:?}");
    }
}

/// A Write of a new code file without data handling drops the data-schema question.
#[test]
fn a_write_of_a_new_code_file_without_data_handling_drops_the_data_schema_question() {
    let reason = profile_reason(
        "Write",
        json!({ "file_path": "src/new_mod.js", "content": "export const x = 1;\n" }),
        &[],
    );
    assert_eq!(
        listed_questions(&reason),
        qs(&["callers", "noDuplicate", "quote"])
    );
    let with_data = profile_reason(
        "Write",
        json!({ "file_path": "lib/new_io.js", "content": "const fs = require('fs');\n" }),
        &[],
    );
    assert_eq!(listed_questions(&with_data), qs(FULL_WRITE));
}

/// An unknown or over-bound change keeps the full code questions byte-identical.
#[test]
fn an_unknown_or_over_bound_change_keeps_the_full_code_questions_byte_identical() {
    let big = "x".repeat(70 * 1024);
    let cases = [
        ("Edit", edit_change("src/a.rb", "a", "b"), FULL_EDIT),
        ("Edit", edit_change("src/big.js", &big, "y"), FULL_EDIT),
        ("Edit", json!({ "file_path": "src/shape.js" }), FULL_EDIT),
        (
            "Edit",
            json!({ "file_path": "src/shape2.js", "old_string": 5, "new_string": "b" }),
            FULL_EDIT,
        ),
        (
            "Write",
            json!({ "file_path": "src/d.rb", "content": "x" }),
            FULL_WRITE,
        ),
        ("Write", json!({ "file_path": "src/e.js" }), FULL_WRITE),
    ];
    for (tool, input, expected) in cases {
        let file = input["file_path"].as_str().unwrap().to_string();
        let reason = profile_reason(tool, input, &[]);
        assert_eq!(listed_questions(&reason), qs(expected), "{file}");
        let verb = if tool == "Write" {
            "creating"
        } else {
            "editing"
        };
        let mut block =
            format!("[Fact-Forcing Gate]\n\nBefore {verb} {file}, present these facts:\n\n");
        for (i, line) in qs(expected).iter().enumerate() {
            block.push_str(&format!("{}. {line}\n", i + 1));
        }
        block.push('\n');
        assert!(reason.starts_with(&block), "{file}: block unchanged");
    }
}

/// Sensitive code targets always get the full code questions.
#[test]
fn sensitive_code_targets_always_get_the_full_code_questions() {
    let reason = profile_reason(
        "Edit",
        edit_change("src/auth/login.js", "  return a + 1;", "  return a * 2;"),
        &[],
    );
    assert_eq!(listed_questions(&reason), qs(FULL_EDIT));
    assert!(reason.contains("Sensitive target"), "sensitive note");
    let write = profile_reason(
        "Write",
        json!({ "file_path": "src/billing/new.js", "content": "export const x = 1;\n" }),
        &[],
    );
    assert_eq!(listed_questions(&write), qs(FULL_WRITE));
}

/// Config, instruction and test targets keep their class questions whatever the change.
#[test]
fn config_instruction_and_test_targets_keep_their_class_questions() {
    let config = listed_questions(&profile_reason(
        "Write",
        json!({ "file_path": "config/app.yaml", "content": "a: 1\n" }),
        &[],
    ));
    assert_eq!(
        config.len(),
        4,
        "config keeps three questions and the quote"
    );
    assert!(config[2].contains("no secrets or credentials"));
    let instruction = listed_questions(&profile_reason(
        "Edit",
        edit_change("CLAUDE.md", "a", "b"),
        &[],
    ));
    assert_eq!(
        instruction.len(),
        4,
        "instruction keeps three questions and the quote"
    );
    let test_file = listed_questions(&profile_reason(
        "Edit",
        edit_change("src/a.test.js", "  return 1;", "  return 2;"),
        &[],
    ));
    assert!(
        test_file[0].contains("behaviour is under test"),
        "test questions"
    );
    assert_eq!(test_file.len(), 3);
}

/// MultiEdit questions follow every entry for the denied file.
#[test]
fn multiedit_questions_follow_every_entry_for_the_denied_file() {
    let surface = profile_reason(
        "MultiEdit",
        json!({ "edits": [
            edit_change("src/m.js", "  return 1;", "  return 2;"),
            edit_change("src/m.js", "function f() {", "export function f() {")
        ] }),
        &[],
    );
    assert_eq!(
        listed_questions(&surface),
        qs(&["importers", "publicApi", "quote"])
    );
    let local = profile_reason(
        "MultiEdit",
        json!({ "edits": [
            edit_change("src/n.js", "  return 1;", "  return 2;"),
            edit_change("src/other.js", "export const y = 1;", "export const y = 2;")
        ] }),
        &[],
    );
    assert_eq!(
        listed_questions(&local),
        qs(&["localCallers", "quote"]),
        "entries for other files do not count"
    );
}

/// Shell, PowerShell and batch scripts ask the questions their change warrants.
#[test]
fn shell_scripts_ask_the_questions_their_change_warrants() {
    let surface = qs(&["importers", "publicApi", "quote"]);
    let cases: [(&str, &str, &str, Vec<String>); 6] = [
        (
            "scripts/q1.sh",
            "  echo \"a\"",
            "  echo \"b\"",
            qs(&["localCallers", "quote"]),
        ),
        (
            "scripts/q2.sh",
            "deploy() {",
            "deploy_all() {",
            surface.clone(),
        ),
        (
            "scripts/q3.sh",
            "export MODE=a",
            "export MODE=b",
            surface.clone(),
        ),
        (
            "scripts/q4.sh",
            "  run",
            "  curl -s \"$URL\" > out.json",
            qs(&["localCallers", "dataSchema", "quote"]),
        ),
        (
            "scripts/q5.ps1",
            "function Get-A {",
            "function Get-B {",
            surface.clone(),
        ),
        ("scripts/q6.bat", "echo a", "echo b", surface.clone()),
    ];
    for (file, old, new, expected) in cases {
        let reason = profile_reason("Edit", edit_change(file, old, new), &[]);
        assert_eq!(listed_questions(&reason), expected, "{file}");
    }
}

/// A one-line edit of a Python module constant asks for importers.
#[test]
fn a_one_line_edit_of_a_python_module_constant_asks_for_importers() {
    let reason = profile_reason(
        "Edit",
        edit_change(
            "tools/q7.py",
            "BASE = \"https://a.test/#home\"",
            "BASE = \"https://a.test/#admin\"",
        ),
        &[],
    );
    assert_eq!(
        listed_questions(&reason),
        qs(&["importers", "publicApi", "quote"])
    );
    let local = profile_reason(
        "Edit",
        edit_change("tools/q8.py", "result = compute(a)", "result = compute(b)"),
        &[],
    );
    assert_eq!(listed_questions(&local), qs(&["localCallers", "quote"]));
}

/// Condensed denials follow the change profile.
#[test]
fn condensed_denials_follow_the_change_profile() {
    let gate = Gate::new();
    let env = [
        ("CLAUDE_PROJECT_DIR", "/proj-profile"),
        ("GATEGUARD_FACT_FORCE_FULL_DENIALS", "0"),
    ];
    let run = |tool: &str, input: Value| {
        let run = gate.edit(&json!({ "tool_name": tool, "tool_input": input }), &env);
        assert!(is_denied(&run), "{}", run.stdout);
        reason_of(&run)
    };
    let local = run(
        "Edit",
        edit_change("src/c1.js", "  return 1;", "  return 2;"),
    );
    assert!(
        local.contains("the call sites in this file or its module that rely on the change"),
        "{local}"
    );
    assert!(
        !local.contains("importers/callers"),
        "no importer hint for a local change"
    );
    assert!(
        !local.contains("data schemas"),
        "no data hint for a change without data"
    );
    let created = run(
        "Write",
        json!({ "file_path": "src/c3.js", "content": "export const a = 1;\n" }),
    );
    assert!(
        created.contains("that no existing file serves the same purpose"),
        "{created}"
    );
    assert!(
        created.contains("(denial #")
            && created.contains("parallel batch")
            && created.contains("ECC_GATEGUARD=off"),
        "keeps ordinal and hints"
    );
    let data = run(
        "Edit",
        edit_change("src/c4.js", "  return 1;", "  return JSON.parse(raw);"),
    );
    assert!(
        data.contains("the data schemas it reads or writes"),
        "{data}"
    );
    let full = run("Edit", edit_change("src/c2.rb", "a", "b"));
    assert!(
        full.contains("briefly state importers/callers, affected API, data schemas if any"),
        "unknown profile keeps the hint"
    );
}

const TRIVIAL_NOTE: &str = "Comment or whitespace-only change to";

struct Trivial {
    gate: Gate,
    root: std::path::PathBuf,
}

struct TrivialOutcome {
    run: Run,
    decision: Option<String>,
    context: String,
    reason: String,
}

impl Trivial {
    fn new() -> Trivial {
        let gate = Gate::new();
        let root = gate.dir.path().join("trivial");
        std::fs::create_dir_all(&root).unwrap();
        Trivial { gate, root }
    }

    fn root(&self) -> &str {
        self.root.to_str().unwrap()
    }

    fn key(&self, rel: &str) -> String {
        format!("{}/{rel}", self.root())
    }

    fn clear(&self) {
        let _ = std::fs::remove_file(self.gate.state_file());
    }

    fn state(&self) -> Value {
        std::fs::read_to_string(self.gate.state_file())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_else(|| json!({}))
    }

    fn checked(&self) -> Vec<String> {
        self.state()["checked"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn count(&self, field: &str) -> i64 {
        self.state()[field].as_i64().unwrap_or(0)
    }

    fn write(&self, rel: &str, content: &str) {
        let file = self.root.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    }

    fn seed(&self, tool_input: &Value) {
        let entries: Vec<Value> = match tool_input["edits"].as_array() {
            Some(edits) => edits.clone(),
            None => vec![tool_input.clone()],
        };
        let mut by_file: Vec<(String, Vec<String>)> = Vec::new();
        for entry in entries {
            if !entry.is_object() {
                continue;
            }
            let rel = entry["file_path"]
                .as_str()
                .or_else(|| tool_input["file_path"].as_str());
            let (Some(rel), Some(old)) = (rel, entry["old_string"].as_str()) else {
                continue;
            };
            match by_file.iter_mut().find(|(name, _)| name == rel) {
                Some((_, parts)) => parts.push(old.to_string()),
                None => by_file.push((rel.to_string(), vec![old.to_string()])),
            }
        }
        for (rel, parts) in by_file {
            let file = self.root.join(&rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            if !file.exists() {
                std::fs::write(file, format!("{}\n", parts.join("\n"))).unwrap();
            }
        }
    }

    fn raw(&self, input: Value, env: &[(&str, &str)]) -> Run {
        let mut vars = vec![("CLAUDE_PROJECT_DIR", self.root())];
        vars.extend_from_slice(env);
        self.gate.edit(&input, &vars)
    }

    fn run_env(&self, tool: &str, tool_input: Value, env: &[(&str, &str)]) -> TrivialOutcome {
        self.seed(&tool_input);
        let run = self.raw(json!({ "tool_name": tool, "tool_input": tool_input }), env);
        let hso = parse_output(&run.stdout)
            .map(|out| out["hookSpecificOutput"].clone())
            .unwrap_or(Value::Null);
        let context = match &hso["additionalContext"] {
            Value::Array(items) => items
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| v.to_string())
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Value::String(text) => text.clone(),
            _ => String::new(),
        };
        TrivialOutcome {
            decision: hso["permissionDecision"].as_str().map(str::to_string),
            reason: hso["permissionDecisionReason"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            context,
            run,
        }
    }

    fn run(&self, tool: &str, tool_input: Value) -> TrivialOutcome {
        self.run_env(tool, tool_input, &[])
    }
}

impl TrivialOutcome {
    fn denied(&self) -> bool {
        self.decision.as_deref() == Some("deny")
    }
}

/// A comment-only Edit of an unchecked code file passes with a note and is not marked checked, and a later code change is still gated.
#[test]
fn a_comment_only_edit_passes_with_a_note_and_a_later_code_change_is_still_gated() {
    let t = Trivial::new();
    let out = t.run(
        "Edit",
        json!({ "file_path": "src/t1.js", "old_string": "// old note\nfoo();", "new_string": "// new note\nfoo();" }),
    );
    assert!(!out.denied(), "{}", out.run.stdout);
    assert!(
        out.context.contains(&format!("{TRIVIAL_NOTE} src/t1.js")),
        "{}",
        out.context
    );
    assert_eq!(out.run.status, 0);
    assert!(
        !t.checked().contains(&t.key("src/t1.js")),
        "not marked checked"
    );
    assert_eq!(t.state()["trivial_allows"], 1);
    assert_eq!(t.count("fact_force_denials"), 0, "denial count untouched");
    assert!(
        !out.run.stdout.contains("\"allow\""),
        "never an allow decision"
    );

    let later = t.run(
        "Edit",
        json!({ "file_path": "src/t1.js", "old_string": "foo();", "new_string": "bar();" }),
    );
    assert!(later.denied(), "{}", later.run.stdout);
    assert_eq!(t.state()["fact_force_denials"], 1);
    assert_eq!(t.state()["trivial_allows"], 1, "trivial counter kept");
}

/// Whitespace-only reindents and trivial test-file edits pass.
#[test]
fn whitespace_only_reindents_and_trivial_test_file_edits_pass() {
    let t = Trivial::new();
    let js = t.run(
        "Edit",
        json!({ "file_path": "src/t2.js", "old_string": "if (x) {\n  foo();\n}", "new_string": "if (x) {\n    foo();\n}" }),
    );
    assert!(js.context.contains(TRIVIAL_NOTE), "{}", js.run.stdout);
    let spec = t.run(
        "Edit",
        json!({ "file_path": "src/t2.test.js", "old_string": "it('a', () => {}); // old", "new_string": "it('a', () => {}); // new" }),
    );
    assert!(spec.context.contains(TRIVIAL_NOTE), "{}", spec.run.stdout);
    assert_eq!(t.state()["trivial_allows"], 2);
}

/// Comment-only edits of shell, PowerShell and batch scripts pass without marking them checked.
#[test]
fn comment_only_edits_of_shell_powershell_and_batch_scripts_pass() {
    let t = Trivial::new();
    let cases = [
        json!({ "file_path": "scripts/s1.sh", "old_string": "# build\n", "new_string": "# Build all targets.\n" }),
        json!({ "file_path": "scripts/s2.ps1", "old_string": "<# old #>\nGet-Item a", "new_string": "<# new #>\nGet-Item a" }),
        json!({ "file_path": "scripts/s3.cmd", "old_string": "REM old\necho a", "new_string": "REM new\necho a" }),
    ];
    for input in cases {
        let file = input["file_path"].as_str().unwrap().to_string();
        let out = t.run("Edit", input);
        assert!(!out.denied(), "{}", out.run.stdout);
        assert!(
            out.context.contains(&format!("{TRIVIAL_NOTE} {file}")),
            "{}",
            out.context
        );
        assert!(!t.checked().contains(&t.key(&file)), "not marked checked");
    }
    assert_eq!(t.state()["trivial_allows"], 3);
}

/// Trivial-looking edits are still denied where the pass does not apply.
#[test]
fn trivial_looking_edits_are_still_denied_where_the_pass_does_not_apply() {
    let t = Trivial::new();
    let big = format!("// {}", "x".repeat(70 * 1024));
    let edit = |file: &str, old: &str, new: &str| json!({ "file_path": file, "old_string": old, "new_string": new });
    let cases = [
        (
            "sensitive target",
            edit("src/auth/session.js", "// old\nfoo();", "// new\nfoo();"),
        ),
        (
            "comment plus code",
            edit("src/d1.js", "// old\nfoo(1);", "// new\nfoo(2);"),
        ),
        (
            "python indentation",
            edit("src/d2.py", "if x:\n    y()", "if x:\n        y()"),
        ),
        ("unknown extension", edit("src/d3.rb", "# old", "# new")),
        ("config target", edit("config/d4.yaml", "# old", "# new")),
        (
            "instruction target",
            edit("CLAUDE.md", "<!-- old -->", "<!-- new -->"),
        ),
        (
            "instruction code file",
            edit(".claude/hooks/d5.md", "// old", "// new"),
        ),
        (
            "template literal",
            edit("src/d6.js", "// old\n`;", "// new\n`;"),
        ),
        ("over the bound", edit("src/d7.js", &big, "// y")),
        (
            "missing new_string",
            json!({ "file_path": "src/d8.js", "old_string": "// old" }),
        ),
        (
            "sensitive shell script",
            edit("scripts/auth/rotate.sh", "# old\nrun", "# new\nrun"),
        ),
        (
            "workflow shell script",
            edit(".github/workflows/d9.sh", "# old", "# new"),
        ),
        (
            "shell heredoc",
            edit(
                "scripts/d10.sh",
                "cat <<EOF\n# old\nEOF",
                "cat <<EOF\n# new\nEOF",
            ),
        ),
        (
            "shell quoted hash",
            edit("scripts/d11.sh", "echo \"a # old\"", "echo \"a # new\""),
        ),
        (
            "shell shebang",
            edit("scripts/d12.sh", "#!/bin/bash", "#!/bin/sh"),
        ),
        (
            "powershell requires",
            edit(
                "scripts/d13.ps1",
                "#Requires -Version 5",
                "#Requires -Version 7",
            ),
        ),
        (
            "powershell here-string",
            edit("scripts/d14.ps1", "@\"\n# old\n\"@", "@\"\n# new\n\"@"),
        ),
    ];
    let mut failures = Vec::new();
    for (label, input) in cases {
        t.clear();
        let out = t.run("Edit", input);
        if !out.denied() {
            failures.push(format!("{label}: {}", out.run.stdout));
        } else if out.context.contains(TRIVIAL_NOTE) {
            failures.push(format!("{label}: no trivial note"));
        } else if t.count("trivial_allows") != 0 {
            failures.push(format!("{label}: no trivial count"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Comment-looking edits that change code in their file context are denied.
#[test]
fn comment_looking_edits_that_change_code_in_their_file_context_are_denied() {
    let t = Trivial::new();
    let cases = [
        (
            "macro continuation",
            "src/ctx/a.c",
            "#define A 1 \\\n// c\nint x;\n",
            json!({ "old_string": "// c\n", "new_string": "" }),
        ),
        (
            "joined next line",
            "src/ctx/b.js",
            "a();\n// c\nb();\n",
            json!({ "old_string": "// c\n", "new_string": "// c " }),
        ),
        (
            "template literal",
            "src/ctx/c.js",
            "const q = `\n  // hint\n  SELECT 1\n`;\n",
            json!({ "old_string": "  // hint", "new_string": "  // other" }),
        ),
        (
            "docstring",
            "src/ctx/d.py",
            "Q = \"\"\"\n# limit 10\nSELECT 1\n\"\"\"\n",
            json!({ "old_string": "# limit 10", "new_string": "# limit 99" }),
        ),
        (
            "heredoc body",
            "scripts/ctx/e.sh",
            "cat > colors.txt <<EOF\n#ff0000\n#00ff00\nEOF\n",
            json!({ "old_string": "#00ff00", "new_string": "#0000ff" }),
        ),
        (
            "inside a string",
            "src/ctx/f.js",
            "const s = \"abc // q\";\n",
            json!({ "old_string": "// q\"", "new_string": "// r\"" }),
        ),
        (
            "replace_all into a string",
            "src/ctx/g.js",
            "x = \"// a\"; // a\n",
            json!({ "old_string": "// a", "new_string": "// b", "replace_all": true }),
        ),
        (
            "type directive",
            "src/ctx/h.py",
            "x = f()  # type: ignore\n",
            json!({ "old_string": "# type: ignore", "new_string": "# ok" }),
        ),
        (
            "suppression marker",
            "src/ctx/i.py",
            "call(cmd, shell=True)  # nosec\n",
            json!({ "old_string": "# nosec", "new_string": "# reviewed" }),
        ),
        (
            "build constraint",
            "src/ctx/j.go",
            "//go:build linux\n\npackage j\n",
            json!({ "old_string": "//go:build linux", "new_string": "//go:build ignore" }),
        ),
        (
            "cgo preamble",
            "src/ctx/k.go",
            "package k\n\n// int add(int a) { return a; }\nimport \"C\"\n",
            json!({ "old_string": "return a;", "new_string": "return a + 1;" }),
        ),
    ];
    let mut failures = Vec::new();
    for (label, rel, content, mut input) in cases {
        t.clear();
        t.write(rel, content);
        input["file_path"] = json!(rel);
        let out = t.run("Edit", input);
        if !out.denied() {
            failures.push(format!("{label}: {}", out.run.stdout));
        } else if t.count("trivial_allows") != 0 {
            failures.push(format!("{label}: no trivial count"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The trivial pass needs a readable regular file under the size bound.
#[test]
fn the_trivial_pass_needs_a_readable_regular_file_under_the_size_bound() {
    let t = Trivial::new();
    let mut cases = vec![("missing file", "src/nf/missing.js")];
    t.write(
        "src/nf/big.js",
        &format!("// old\n{}", "x();\n".repeat(300 * 1024)),
    );
    cases.push(("file over 1 MiB", "src/nf/big.js"));
    std::fs::create_dir_all(t.root.join("src/nf/dir.js")).unwrap();
    cases.push(("directory", "src/nf/dir.js"));
    let fifo = std::process::Command::new("mkfifo")
        .arg(t.root.join("src/nf/pipe.js"))
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if fifo {
        cases.push(("named pipe", "src/nf/pipe.js"));
    }
    for (label, rel) in cases {
        t.clear();
        let started = std::time::Instant::now();
        let run = t.raw(
            json!({ "tool_name": "Edit", "tool_input": { "file_path": rel, "old_string": "// old", "new_string": "// new" } }),
            &[],
        );
        assert!(is_denied(&run), "{label}: {}", run.stdout);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "{label}: returned promptly"
        );
    }
}

/// A comment edit next to closed multi-line constructs still passes.
#[test]
fn a_comment_edit_next_to_closed_multi_line_constructs_still_passes() {
    let t = Trivial::new();
    let rel = "src/ctx/ok.js";
    t.write(
        rel,
        "const q = `a\n${b}\n`;\nconst r = /[/\"]+/g;\n\n// old\nfoo();\n",
    );
    let out = t.run(
        "Edit",
        json!({ "file_path": rel, "old_string": "// old", "new_string": "// new" }),
    );
    assert!(
        out.context.contains(&format!("{TRIVIAL_NOTE} {rel}")),
        "{}",
        out.run.stdout
    );
}

/// A Write is never a trivial edit.
#[test]
fn a_write_is_never_a_trivial_edit() {
    let t = Trivial::new();
    let out = t.run(
        "Write",
        json!({ "file_path": "src/w1.js", "content": "// only a comment\n" }),
    );
    assert!(out.denied(), "{}", out.run.stdout);
}

/// MultiEdit passes a file only when all of its entries are trivial.
#[test]
fn multiedit_passes_a_file_only_when_all_of_its_entries_are_trivial() {
    let t = Trivial::new();
    let all_trivial = t.run(
        "MultiEdit",
        json!({ "edits": [
            { "file_path": "src/m1.js", "old_string": "// a", "new_string": "// b" },
            { "file_path": "src/m1.js", "old_string": "foo(); // c", "new_string": "foo(); // d" }
        ] }),
    );
    assert!(!all_trivial.denied(), "{}", all_trivial.run.stdout);
    assert!(
        all_trivial
            .context
            .contains(&format!("{TRIVIAL_NOTE} src/m1.js")),
        "{}",
        all_trivial.context
    );
    assert_eq!(t.state()["trivial_allows"], 1, "one pass per file");
    t.clear();
    let mixed = t.run(
        "MultiEdit",
        json!({ "edits": [
            { "file_path": "src/m2.js", "old_string": "// a", "new_string": "// b" },
            { "file_path": "src/m2.js", "old_string": "foo(1);", "new_string": "foo(2);" }
        ] }),
    );
    assert!(mixed.denied(), "a non-trivial entry for the file denies it");
    t.clear();
    let two_files = t.run(
        "MultiEdit",
        json!({ "edits": [
            { "file_path": "src/m3.js", "old_string": "// a", "new_string": "// b" },
            { "file_path": "src/m4.js", "old_string": "foo(1);", "new_string": "foo(2);" }
        ] }),
    );
    assert!(two_files.denied());
    assert!(
        two_files.reason.contains("src/m4.js"),
        "the non-trivial file is the one denied"
    );
    assert!(
        !t.checked().contains(&t.key("src/m3.js")),
        "trivial file not marked checked"
    );
}

/// MultiEdit entries without their own path are gated as the call file_path.
#[test]
fn multiedit_entries_without_their_own_path_are_gated_as_the_call_file_path() {
    let t = Trivial::new();
    let sensitive = t.run(
        "MultiEdit",
        json!({ "file_path": ".env", "edits": [{ "old_string": "A=1", "new_string": "A=2" }] }),
    );
    assert!(sensitive.denied(), "{}", sensitive.run.stdout);
    assert!(sensitive.reason.contains(".env"), "{}", sensitive.reason);
    t.clear();
    let code = t.run(
        "MultiEdit",
        json!({ "file_path": "src/mt1.js", "edits": [{ "old_string": "f(1);", "new_string": "f(2);" }] }),
    );
    assert!(code.denied(), "{}", code.run.stdout);
    assert!(code.reason.contains("src/mt1.js"), "{}", code.reason);
    t.clear();
    let trivial = t.run(
        "MultiEdit",
        json!({ "file_path": "src/mt2.js", "edits": [{ "old_string": "f(); // a", "new_string": "f(); // b" }] }),
    );
    assert!(
        trivial
            .context
            .contains(&format!("{TRIVIAL_NOTE} src/mt2.js")),
        "{}",
        trivial.run.stdout
    );
    t.clear();
    let input = json!({ "file_path": "config/.env.local", "edits": [{ "old_string": "A=1", "new_string": "A=2" }] });
    t.seed(&input);
    let run = t.raw(
        json!({ "tool_name": "MultiEdit", "tool_input": input, "agent_id": "sub-1" }),
        &[],
    );
    assert!(is_denied(&run), "subagent: {}", run.stdout);
    t.clear();
    let odd = t.run(
        "MultiEdit",
        json!({ "file_path": "src/mt3.js", "edits": [null, 7, { "old_string": "g(1);", "new_string": "g(2);" }] }),
    );
    assert!(odd.denied(), "malformed entries: {}", odd.run.stdout);
}

/// The trivial pass comes before the denial cap and never consumes it.
#[test]
fn the_trivial_pass_comes_before_the_denial_cap_and_never_consumes_it() {
    let t = Trivial::new();
    let out = t.run_env(
        "Edit",
        json!({ "file_path": "src/cap1.js", "old_string": "// a", "new_string": "// b" }),
        &[("GATEGUARD_FACT_FORCE_MAX_DENIALS", "0")],
    );
    assert!(out.context.contains(TRIVIAL_NOTE), "{}", out.run.stdout);
    assert_eq!(t.count("cap_allows"), 0);
    assert_eq!(t.state()["trivial_allows"], 1);
}

/// trivial_allows merges by maximum with a concurrent state file.
#[test]
fn trivial_allows_merges_by_maximum_with_a_concurrent_state_file() {
    let t = Trivial::new();
    t.gate
        .write_state(&json!({ "checked": [], "last_active": now_ms(), "trivial_allows": 5 }));
    t.run(
        "Edit",
        json!({ "file_path": "src/merge1.js", "old_string": "// a", "new_string": "// b" }),
    );
    assert_eq!(t.state()["trivial_allows"], 6);
    t.gate
        .write_state(&json!({ "checked": [], "last_active": now_ms(), "trivial_allows": "junk" }));
    t.run(
        "Edit",
        json!({ "file_path": "src/merge2.js", "old_string": "// a", "new_string": "// b" }),
    );
    assert_eq!(
        t.state()["trivial_allows"],
        1,
        "malformed counter reads as zero"
    );
}

/// scripts/hooks/x.js is code, not instruction.
#[test]
fn scripts_hooks_js_is_code_not_instruction() {
    let gate = Gate::new();
    let reason = class_denial_reason(&gate, "Write", "scripts/hooks/x.js", &[]);
    assert!(
        reason.contains("call this new file"),
        "code Write questions"
    );
    assert!(
        !reason.contains("harness/loader"),
        "not instruction questions"
    );
}

/// MultiEdit on a .md entry uses the prose Edit variant.
#[test]
fn multiedit_on_a_md_entry_uses_the_prose_edit_variant() {
    let gate = Gate::new();
    let reason = class_denial_reason(&gate, "MultiEdit", "docs/multi.md", &[]);
    assert_frame(&reason, "editing", "docs/multi.md");
    assert!(
        reason.contains("reference the section being changed"),
        "prose Edit questions"
    );
    assert_no_code_questions(&reason);
}

/// Condensed denial for .md after the budget carries the prose hint and ordinal.
#[test]
fn condensed_denial_for_md_carries_the_prose_hint_and_ordinal() {
    let gate = Gate::new();
    let env = [("GATEGUARD_FACT_FORCE_FULL_DENIALS", "0")];
    let write = class_denial_reason(&gate, "Write", "docs/late.md", &env);
    assert!(!write.contains('\n'), "condensed denial is one line");
    assert!(
        write.contains("(denial #1 this session) First creation of docs/late.md: "),
        "keeps ordinal and target"
    );
    assert!(
        write.contains("briefly state what this supersedes, where it is linked from"),
        "prose Write hint"
    );
    assert!(!write.contains("importers/callers"), "no code hint");
    assert!(
        write.contains("parallel batch"),
        "keeps batch-sibling warning"
    );
    assert!(
        write.contains("GATEGUARD_EXEMPT_GLOBS") && write.contains("ECC_GATEGUARD=off"),
        "keeps exemption hint"
    );
    let edit = class_denial_reason(&gate, "Edit", "docs/late-edit.md", &env);
    assert!(
        edit.contains("(denial #2 this session) First edit of docs/late-edit.md: "),
        "ordinal advances"
    );
    assert!(
        edit.contains("what references the changed section"),
        "prose Edit hint"
    );
    let code = class_denial_reason(&gate, "Edit", "src/late.rb", &env);
    assert!(
        code.contains("briefly state importers/callers, affected API, data schemas if any"),
        "code hint unchanged"
    );
}

/// Class denials still sanitize the path.
#[test]
fn class_denials_still_sanitize_the_path() {
    let gate = Gate::new();
    let reason = class_denial_reason(&gate, "Write", "docs/hid\u{200b}den.md", &[]);
    assert!(!reason.contains('\u{200b}'), "zero-width space stripped");
    assert!(
        reason.contains("supersedes or duplicates"),
        "still prose questions"
    );
}
