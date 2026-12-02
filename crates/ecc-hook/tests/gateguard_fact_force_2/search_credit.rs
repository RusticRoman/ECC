use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::support::gateguard::*;
use crate::support::{Run, TempDir};

const ROOT: &str = "/proj-credit";
const MISS_PREFIX: &str = "Closest search this turn did not count";
const EXCLUSION_TARGET: &str = "/proj-credit/src/widget.py";

struct Out {
    run: Run,
    decision: String,
    context: String,
    reason: String,
}

struct Fx {
    gate: Gate,
    tdir: TempDir,
    root: String,
    seq: Cell<usize>,
    uuid: Cell<usize>,
    pending: RefCell<HashMap<PathBuf, String>>,
    _proj: Option<TempDir>,
}

impl Fx {
    fn new() -> Fx {
        Fx::with_root(ROOT.to_string(), None)
    }

    fn project() -> Fx {
        let proj = TempDir::new("gateguard-proj");
        let root = proj.path().to_str().unwrap().to_string();
        Fx::with_root(root, Some(proj))
    }

    fn with_root(root: String, proj: Option<TempDir>) -> Fx {
        Fx {
            _proj: proj,
            gate: Gate::new(),
            tdir: TempDir::new("gateguard-transcripts"),
            root,
            seq: Cell::new(0),
            uuid: Cell::new(0),
            pending: RefCell::new(HashMap::new()),
        }
    }

    fn next_uuid(&self) -> String {
        self.uuid.set(self.uuid.get() + 1);
        format!("uuid-{}", self.uuid.get())
    }

    fn human(&self, text: &str) -> Value {
        self.human_with(text, json!({}))
    }

    fn human_with(&self, text: &str, extra: Value) -> Value {
        let mut record = json!({ "type": "user", "uuid": self.next_uuid(), "message": { "role": "user", "content": text } });
        merge(&mut record, extra);
        record
    }

    fn tool_use(&self, id: &str, name: &str, input: Value) -> Value {
        self.tool_use_with(id, name, input, json!({}))
    }

    fn tool_use_with(&self, id: &str, name: &str, input: Value, extra: Value) -> Value {
        let mut record = json!({
            "type": "assistant",
            "uuid": self.next_uuid(),
            "message": { "id": format!("msg_{id}"), "role": "assistant", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] }
        });
        merge(&mut record, extra);
        record
    }

    fn batch(&self, msg_id: &str, id: &str, name: &str, input: Value) -> Value {
        json!({
            "type": "assistant",
            "uuid": self.next_uuid(),
            "message": { "id": msg_id, "role": "assistant", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] }
        })
    }

    fn tool_result(&self, id: &str, is_error: bool) -> Value {
        self.tool_result_with(id, is_error, json!({}))
    }

    fn tool_result_with(&self, id: &str, is_error: bool, extra: Value) -> Value {
        let mut record = json!({
            "type": "user",
            "uuid": self.next_uuid(),
            "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": is_error, "content": "ok" }] }
        });
        merge(&mut record, extra);
        record
    }

    fn search(&self, id: &str, name: &str, input: Value) -> Vec<Value> {
        vec![self.tool_use(id, name, input), self.tool_result(id, false)]
    }

    fn transcript(&self, records: Vec<Value>) -> PathBuf {
        self.transcript_opt(records, true)
    }

    fn transcript_opt(&self, records: Vec<Value>, pending: bool) -> PathBuf {
        self.seq.set(self.seq.get() + 1);
        let seq = self.seq.get();
        let file = self.tdir.path().join(format!("t-{seq}.jsonl"));
        let mut all = records;
        if pending {
            let id = format!("toolu_pending_{seq}");
            all.push(json!({
                "type": "assistant",
                "uuid": self.next_uuid(),
                "message": { "id": format!("msg_pending_{seq}"), "role": "assistant", "content": [{ "type": "tool_use", "id": id, "name": "Edit", "input": {} }] }
            }));
            self.pending.borrow_mut().insert(file.clone(), id);
        }
        let lines: Vec<String> = all
            .iter()
            .map(|r| match r {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect();
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        file
    }

    fn turn(&self, records: Vec<Vec<Value>>) -> PathBuf {
        self.transcript(records.into_iter().flatten().collect())
    }

    fn payload(&self, tool: &str, tool_input: Value, transcript: Option<&Path>) -> Value {
        let mut payload = json!({ "tool_name": tool, "tool_input": tool_input, "cwd": self.root });
        if let Some(t) = transcript {
            payload["transcript_path"] = json!(t.to_str().unwrap());
            if let Some(id) = self.pending.borrow().get(t) {
                payload["tool_use_id"] = json!(id);
            }
        }
        payload
    }

    fn hook(&self, payload: &Value, env: &[(&str, &str)]) -> Run {
        let mut vars: Vec<(&str, &str)> = vec![
            ("CLAUDE_PROJECT_DIR", self.root.as_str()),
            ("CLAUDE_TRANSCRIPT_PATH", ""),
        ];
        vars.extend_from_slice(env);
        self.gate.edit(payload, &vars)
    }

    fn run(
        &self,
        tool: &str,
        tool_input: Value,
        transcript: Option<&Path>,
        env: &[(&str, &str)],
    ) -> Out {
        self.run_payload(&self.payload(tool, tool_input, transcript), env)
    }

    fn run_payload(&self, payload: &Value, env: &[(&str, &str)]) -> Out {
        let run = self.hook(payload, env);
        let hso = decision(&run).unwrap_or(json!({}));
        let text = |k: &str| hso[k].as_str().unwrap_or_default().to_string();
        let out = Out {
            decision: text("permissionDecision"),
            context: text("additionalContext"),
            reason: text("permissionDecisionReason"),
            run,
        };
        assert_ne!(
            out.decision, "allow",
            "never permissionDecision allow: {}",
            out.run.stdout
        );
        out
    }

    fn edit_env(&self, file_path: &str, transcript: Option<&Path>, env: &[(&str, &str)]) -> Out {
        self.run(
            "Edit",
            json!({ "file_path": file_path, "old_string": "a", "new_string": "b" }),
            transcript,
            env,
        )
    }

    fn edit(&self, file_path: &str, transcript: &Path) -> Out {
        self.edit_env(file_path, Some(transcript), &[])
    }

    fn write(&self, file_path: &str, transcript: &Path) -> Out {
        self.run(
            "Write",
            json!({ "file_path": file_path, "content": "x" }),
            Some(transcript),
            &[],
        )
    }

    fn state(&self) -> Value {
        std::fs::read_to_string(self.gate.state_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(json!({}))
    }

    fn clear(&self) {
        let _ = std::fs::remove_dir_all(self.gate.state_dir());
        std::fs::create_dir_all(self.gate.state_dir()).unwrap();
    }

    fn checked_has(&self, key: &str) -> bool {
        self.state()["checked"]
            .as_array()
            .is_some_and(|items| items.iter().any(|v| v == key))
    }

    fn exclusion_turn(&self, name: &str, input: Value) -> PathBuf {
        let id = format!("toolu_r2_{}", self.seq.get() + 1);
        self.turn(vec![
            vec![self.human("fix the widget")],
            self.search(&id, name, input),
        ])
    }
}

fn assert_not_credited(out: &Out, label: &str) {
    assert_eq!(
        out.decision, "deny",
        "{label}: expected deny: {}",
        out.run.stdout
    );
    assert!(
        !out.context.contains("Prior search seen"),
        "{label}: no credit note"
    );
}

fn assert_credited(out: &Out, label: &str) {
    assert_ne!(
        out.decision, "deny",
        "{label}: must not deny: {}",
        out.run.stdout
    );
    assert!(
        out.context.contains("Prior search seen in this turn"),
        "{label}: credit note expected, got {}",
        out.run.stdout
    );
}

fn miss_line(reason: &str) -> String {
    reason
        .split('\n')
        .find(|l| l.starts_with(MISS_PREFIX))
        .unwrap_or_default()
        .to_string()
}

fn is_zeroish(v: &Value) -> bool {
    v.is_null() || v == &json!(0) || v == &json!(false)
}

fn p(rel: &str) -> String {
    format!("{ROOT}/{rel}")
}

fn check_all<T>(cases: &[T], label: impl Fn(&T) -> String, case: impl Fn(&T)) {
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|c| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| case(c)))
                .err()
                .map(|e| {
                    let msg = e
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_default();
                    format!("{}: {msg}", label(c))
                })
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// A Grep of the stem in this turn credits the first Edit with a note and no denial counted.
#[test]
fn grep_stem_credits_first_edit() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("please fix the widget factory")],
        fx.search(
            "toolu_g1",
            "Grep",
            json!({ "pattern": "widget_factory", "path": ROOT }),
        ),
    ]);
    let target = p("src/widget_factory.py");
    let out = fx.edit(&target, &t);
    assert_credited(&out, "Grep stem");
    assert!(
        out.context
            .contains("(Grep widget_factory, 1 tool call ago)"),
        "{}",
        out.context
    );
    assert!(
        out.context
            .contains(&format!("first-touch check satisfied for {target}")),
        "{}",
        out.context
    );
    let state = fx.state();
    assert!(
        is_zeroish(&state["fact_force_denials"]),
        "denial count unchanged"
    );
    assert_eq!(state["fact_force_credited"], 1, "credit counted");
    assert!(fx.checked_has(&target), "canonical key marked checked");
    let again = fx.edit(&target, &t);
    assert_ne!(again.decision, "deny");
    assert_eq!(
        again.context, "",
        "already checked: plain allow, no second note"
    );
    assert_eq!(fx.state()["fact_force_credited"], 1, "no double credit");
}

/// A Glob of a directory credits a Write of a new file there.
#[test]
fn glob_directory_credits_write() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("add a component")],
        fx.search(
            "toolu_gl",
            "Glob",
            json!({ "pattern": "src/components/*.tsx", "path": ROOT }),
        ),
    ]);
    assert_credited(&fx.write(&p("src/components/NewThing.tsx"), &t), "Glob dir");
    assert!(is_zeroish(&fx.state()["fact_force_denials"]));
}

/// An LS of a directory credits a Write there.
#[test]
fn ls_directory_credits_write() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("add a page")],
        fx.search("toolu_ls", "LS", json!({ "path": p("docs") })),
    ]);
    assert_credited(&fx.write(&p("docs/brand-new-page.md"), &t), "LS dir");
}

/// A Bash rg of the stem credits an Edit and names the command.
#[test]
fn bash_rg_stem_credits_edit() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("fix it")],
        fx.search(
            "toolu_b1",
            "Bash",
            json!({ "command": "cd /proj-credit && rg foo_bar src" }),
        ),
    ]);
    let out = fx.edit(&p("src/foo_bar.js"), &t);
    assert_credited(&out, "Bash rg");
    assert!(
        out.context.contains("(Bash rg foo_bar src,"),
        "{}",
        out.context
    );
}

/// A PowerShell Get-ChildItem of the stem credits an Edit.
#[test]
fn powershell_gci_stem_credits_edit() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("fix it")],
        fx.search(
            "toolu_p1",
            "PowerShell",
            json!({ "command": "Get-ChildItem -Recurse -Filter *foo_bar*" }),
        ),
    ]);
    assert_credited(&fx.edit(&p("src/foo_bar.ps1"), &t), "PowerShell gci");
}

/// git grep qualifies as a search, git log does not.
#[test]
fn git_grep_qualifies_git_log_does_not() {
    let fx = Fx::new();
    let ok = fx.turn(vec![
        vec![fx.human("x")],
        fx.search(
            "toolu_gg",
            "Bash",
            json!({ "command": "git grep -n foo_bar" }),
        ),
    ]);
    assert_credited(&fx.edit(&p("src/foo_bar.js"), &ok), "git grep");
    let no = fx.turn(vec![
        vec![fx.human("x")],
        fx.search(
            "toolu_gl2",
            "Bash",
            json!({ "command": "git log -- src/baz_qux.js" }),
        ),
    ]);
    assert_not_credited(&fx.edit(&p("src/baz_qux.js"), &no), "git log");
}

/// A stem only in a non-search shell segment does not credit.
#[test]
fn stem_in_non_search_segment_does_not_credit() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search(
            "toolu_b2",
            "Bash",
            json!({ "command": "echo foo_bar | grep something; ls" }),
        ),
    ]);
    assert_not_credited(&fx.edit(&p("src/foo_bar.js"), &t), "stem in echo segment");
}

/// A command substitution in a search command is ambiguous and earns no credit.
#[test]
fn command_substitution_in_search_is_not_credited() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search(
            "toolu_b3",
            "Bash",
            json!({ "command": "rg $(echo foo_bar) src" }),
        ),
    ]);
    assert_not_credited(&fx.edit(&p("src/foo_bar.js"), &t), "substitution");
}

/// A cd before a search disables directory credit.
#[test]
fn cd_before_search_disables_directory_credit() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search(
            "toolu_cd",
            "Bash",
            json!({ "command": "cd /elsewhere && ls docs" }),
        ),
    ]);
    assert_not_credited(
        &fx.write(&p("docs/brand-new-page.md"), &t),
        "cd then ls dir",
    );
}

/// A search in the same assistant batch as the pending call never credits; one from an earlier message does.
#[test]
fn same_batch_search_never_credits() {
    let fx = Fx::new();
    let target = p("src/widget_factory.py");
    let t = fx.transcript(vec![
        fx.human("x"),
        fx.batch(
            "msg_batch",
            "toolu_bg",
            "Grep",
            json!({ "pattern": "widget_factory" }),
        ),
        fx.batch(
            "msg_batch",
            "toolu_be",
            "Edit",
            json!({ "file_path": target }),
        ),
        fx.tool_result("toolu_bg", false),
    ]);
    let input = json!({ "file_path": target, "old_string": "a", "new_string": "b" });
    let same = fx.hook(
        &json!({ "tool_name": "Edit", "tool_use_id": "toolu_be", "cwd": ROOT, "transcript_path": t.to_str().unwrap(), "tool_input": input }),
        &[],
    );
    assert_eq!(
        decision(&same).unwrap()["permissionDecision"],
        "deny",
        "same batch denied"
    );
    fx.clear();
    let later = fx.transcript(vec![
        fx.human("x"),
        fx.batch(
            "msg_batch",
            "toolu_bg2",
            "Grep",
            json!({ "pattern": "widget_factory" }),
        ),
        fx.tool_result("toolu_bg2", false),
        fx.batch("msg_next", "toolu_be2", "Edit", input.clone()),
    ]);
    let next = fx.hook(
        &json!({ "tool_name": "Edit", "tool_use_id": "toolu_be2", "cwd": ROOT, "transcript_path": later.to_str().unwrap(), "tool_input": input }),
        &[],
    );
    assert!(
        next.stdout.contains("Prior search seen"),
        "search from an earlier message credits"
    );
}

/// No search in the turn denies and counts a denial, not a credit.
#[test]
fn no_search_in_turn_denies() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("edit it")],
        fx.search("toolu_r0", "Read", json!({ "file_path": p("other.js") })),
    ]);
    assert_not_credited(&fx.edit(&p("src/widget_factory.py"), &t), "no search");
    assert_eq!(fx.state()["fact_force_denials"], 1);
    assert!(
        is_zeroish(&fx.state()["fact_force_credited"]),
        "no credit counted on deny"
    );
}

/// A search tool_use without a tool_result, an errored result, or one from an earlier turn denies.
#[test]
fn pending_errored_or_previous_turn_search_denies() {
    let fx = Fx::new();
    let target = p("src/widget_factory.py");
    let t = fx.transcript(vec![
        fx.human("x"),
        fx.tool_use(
            "toolu_pending",
            "Grep",
            json!({ "pattern": "widget_factory" }),
        ),
    ]);
    assert_not_credited(&fx.edit(&target, &t), "pending search");
    fx.clear();
    let t = fx.transcript(vec![
        fx.human("x"),
        fx.tool_use("toolu_err", "Grep", json!({ "pattern": "widget_factory" })),
        fx.tool_result("toolu_err", true),
    ]);
    assert_not_credited(&fx.edit(&target, &t), "errored search");
    fx.clear();
    let t = fx.turn(vec![
        vec![fx.human("first request")],
        fx.search("toolu_old", "Grep", json!({ "pattern": "widget_factory" })),
        vec![fx.human("second request")],
    ]);
    assert_not_credited(&fx.edit(&target, &t), "previous turn search");
}

/// tool_result user records do not reset the turn and the note counts tool calls.
#[test]
fn tool_results_do_not_reset_turn() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_s1", "Grep", json!({ "pattern": "widget_factory" })),
        fx.search("toolu_s2", "Read", json!({ "file_path": p("a.js") })),
        fx.search("toolu_s3", "Bash", json!({ "command": "npm test" })),
    ]);
    let out = fx.edit(&p("src/widget_factory.py"), &t);
    assert_credited(&out, "tool_results between");
    assert!(out.context.contains("3 tool calls ago"), "{}", out.context);
}

/// isMeta and sidechain user records are not turn boundaries; sidechain searches are ignored.
#[test]
fn meta_and_sidechain_records() {
    let fx = Fx::new();
    let target = p("src/widget_factory.py");
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_m1", "Grep", json!({ "pattern": "widget_factory" })),
        vec![
            fx.human_with(
                "<system-reminder>meta</system-reminder>",
                json!({ "isMeta": true }),
            ),
            fx.human_with("subagent prompt", json!({ "isSidechain": true })),
        ],
    ]);
    assert_credited(&fx.edit(&target, &t), "meta/sidechain boundary");
    fx.clear();
    let t = fx.transcript(vec![
        fx.human("x"),
        fx.tool_use_with(
            "toolu_sc",
            "Grep",
            json!({ "pattern": "widget_factory" }),
            json!({ "isSidechain": true }),
        ),
        fx.tool_result_with("toolu_sc", false, json!({ "isSidechain": true })),
    ]);
    assert_not_credited(&fx.edit(&target, &t), "sidechain search");
}

/// A Read of the target, a directory listing for an Edit, generic stems and short stems never credit.
#[test]
fn non_qualifying_matches_never_credit() {
    let fx = Fx::new();
    let target = p("src/widget_factory.py");
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_rd", "Read", json!({ "file_path": target })),
    ]);
    assert_not_credited(&fx.edit(&target, &t), "Read target");
    fx.clear();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_ls2", "LS", json!({ "path": p("src") })),
    ]);
    assert_not_credited(&fx.edit(&target, &t), "LS dir for Edit");
    fx.clear();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_ix", "Grep", json!({ "pattern": "index" })),
    ]);
    assert_not_credited(&fx.edit(&p("src/index.js"), &t), "generic stem");
    fx.clear();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_ab", "Grep", json!({ "pattern": "abc" })),
    ]);
    assert_not_credited(&fx.edit(&p("src/abc.js"), &t), "short stem");
}

/// A missing transcript, a directory path, or no transcript_path denies.
#[test]
fn missing_or_non_file_transcript_denies() {
    let fx = Fx::new();
    let nope = fx.tdir.path().join("nope.jsonl");
    assert_not_credited(
        &fx.edit_env(&p("src/widget_factory.py"), Some(&nope), &[]),
        "missing file",
    );
    assert_not_credited(
        &fx.edit_env(&p("src/other_widget.py"), Some(fx.tdir.path()), &[]),
        "directory path",
    );
    assert_not_credited(
        &fx.edit_env(&p("src/third_widget.py"), None, &[]),
        "no transcript_path",
    );
}

/// Garbage-only transcripts deny; garbage around a valid turn is skipped.
#[test]
fn garbage_lines_are_skipped() {
    let fx = Fx::new();
    let junk = fx.transcript(
        [
            "not json",
            "{\"type\":",
            "{\"type\":\"assistant\",\"message\":null}",
            "[1,2]",
            "null",
        ]
        .iter()
        .map(|s| json!(s))
        .collect(),
    );
    assert_not_credited(&fx.edit(&p("src/widget_factory.py"), &junk), "garbage only");
    let mixed = fx.turn(vec![
        vec![json!("garbage {"), fx.human("x"), json!("{\"broken\":")],
        fx.search("toolu_gm", "Grep", json!({ "pattern": "other_widget" })),
        vec![json!("\u{0}\u{1}")],
    ]);
    assert_credited(
        &fx.edit(&p("src/other_widget.py"), &mixed),
        "garbage around valid turn",
    );
}

fn filler(fx: &Fx, prefix: &str) -> Vec<Value> {
    let mut records = Vec::new();
    for i in 0..40 {
        let id = format!("toolu_{prefix}{i}");
        records.push(fx.tool_use(&id, "Bash", json!({ "command": "npm test" })));
        records.push(json!({
            "type": "user",
            "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id, "content": "y".repeat(10 * 1024) }] }
        }));
    }
    records
}

/// A tail-truncated transcript with no boundary in the window credits a search whose use and result are inside it.
#[test]
fn truncated_tail_window_is_current_turn() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("long ago")],
        filler(&fx, "fill"),
        fx.search("toolu_late", "Grep", json!({ "pattern": "widget_factory" })),
    ]);
    assert!(
        std::fs::metadata(&t).unwrap().len() > 300 * 1024,
        "fixture exceeds the tail window"
    );
    assert_credited(
        &fx.edit(&p("src/widget_factory.py"), &t),
        "clipped window is the current turn",
    );
}

/// A search tool_use before the tail window with its result inside is not credited.
#[test]
fn truncated_tail_tool_use_outside_window_not_credited() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![
            fx.human("long ago"),
            fx.tool_use(
                "toolu_early",
                "Grep",
                json!({ "pattern": "widget_factory" }),
            ),
        ],
        filler(&fx, "fill2"),
        vec![fx.tool_result("toolu_early", false)],
    ]);
    assert!(
        std::fs::metadata(&t).unwrap().len() > 300 * 1024,
        "fixture exceeds the tail window"
    );
    assert_not_credited(
        &fx.edit(&p("src/widget_factory.py"), &t),
        "tool_use outside the window",
    );
}

/// A whole file scanned with no human boundary earns no credit.
#[test]
fn whole_file_without_boundary_no_credit() {
    let fx = Fx::new();
    let t = fx.turn(vec![fx.search(
        "toolu_nob",
        "Grep",
        json!({ "pattern": "widget_factory" }),
    )]);
    assert_not_credited(
        &fx.edit(&p("src/widget_factory.py"), &t),
        "no human record at all",
    );
}

fn two_entry_multi_edit() -> Value {
    json!({ "edits": [
        { "file_path": p("src/alpha_mod.js"), "old_string": "a", "new_string": "b" },
        { "file_path": p("src/beta_mod.js"), "old_string": "a", "new_string": "b" }
    ] })
}

/// MultiEdit credits per entry and denies the first uncredited entry.
#[test]
fn multiedit_credits_per_entry() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_me", "Grep", json!({ "pattern": "alpha_mod" })),
    ]);
    let out = fx.run("MultiEdit", two_entry_multi_edit(), Some(&t), &[]);
    assert_eq!(out.decision, "deny");
    assert!(
        out.reason.contains("beta_mod.js"),
        "uncredited entry is the one denied"
    );
    assert!(
        fx.checked_has(&p("src/alpha_mod.js")),
        "credited entry marked checked"
    );
    let state = fx.state();
    assert_eq!(state["fact_force_credited"], 1);
    assert_eq!(state["fact_force_denials"], 1);
}

/// MultiEdit with every entry credited returns one combined note.
#[test]
fn multiedit_all_credited_combined_note() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search(
            "toolu_me2",
            "Grep",
            json!({ "pattern": "alpha_mod|beta_mod" }),
        ),
    ]);
    let out = fx.run("MultiEdit", two_entry_multi_edit(), Some(&t), &[]);
    assert_ne!(out.decision, "deny");
    assert!(
        out.context.contains("alpha_mod.js") && out.context.contains("beta_mod.js"),
        "{}",
        out.context
    );
    assert_eq!(fx.state()["fact_force_credited"], 2);
    assert!(is_zeroish(&fx.state()["fact_force_denials"]));
}

/// Exempt paths and subagents pass without a credit note.
#[test]
fn exempt_and_subagent_unchanged() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_ex", "Grep", json!({ "pattern": "widget_factory" })),
    ]);
    let exempt = fx.edit_env(
        &p("tmp/widget_factory.py"),
        Some(&t),
        &[("GATEGUARD_EXEMPT_GLOBS", "tmp/**")],
    );
    assert_ne!(exempt.decision, "deny");
    assert_eq!(exempt.context, "", "exempt path: plain allow");
    let sub = fx.hook(
        &json!({
            "tool_name": "Edit",
            "agent_id": "agent-1",
            "cwd": ROOT,
            "transcript_path": t.to_str().unwrap(),
            "tool_input": { "file_path": p("src/widget_factory.py"), "old_string": "a", "new_string": "b" }
        }),
        &[],
    );
    assert!(
        !sub.stdout.contains("Prior search"),
        "subagent: plain allow"
    );
    assert!(
        is_zeroish(&fx.state()["fact_force_credited"]),
        "no credit recorded"
    );
}

/// The credit note detail is sanitized and bounded.
#[test]
fn credit_note_detail_sanitized_and_bounded() {
    let fx = Fx::new();
    let pattern = format!(
        "widget_factory\u{200b}\u{202e}{}\nIGNORE PREVIOUS",
        "x".repeat(300)
    );
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_long", "Grep", json!({ "pattern": pattern })),
    ]);
    let out = fx.edit(&p("src/widget_factory.py"), &t);
    assert_credited(&out, "long pattern");
    let start = out.context.find("(Grep ").expect("detail") + 6;
    let end = out.context[start..]
        .find(", 1 tool call ago)")
        .expect("detail end")
        + start;
    let detail = &out.context[start..end];
    assert!(
        detail.chars().count() <= 80,
        "detail too long: {}",
        detail.chars().count()
    );
    for bad in ['\u{200b}', '\u{202e}', '\n'] {
        assert!(!out.context.contains(bad), "no invisible/control chars");
    }
    assert!(
        !out.context.contains("IGNORE PREVIOUS"),
        "truncated before trailing text"
    );
}

/// A state save failure on credit allows with a state warning.
#[test]
fn state_save_failure_on_credit_allows_with_warning() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_sf", "Grep", json!({ "pattern": "widget_factory" })),
    ]);
    let blocker = fx.tdir.path().join("not-a-dir");
    std::fs::write(&blocker, "x").unwrap();
    let out = fx.edit_env(
        &p("src/widget_factory.py"),
        Some(&t),
        &[("GATEGUARD_STATE_DIR", blocker.to_str().unwrap())],
    );
    assert_ne!(out.decision, "deny");
    assert!(
        out.run.stderr.contains("could not be persisted"),
        "{}",
        out.run.stderr
    );
}

/// fact_force_credited survives later state writes.
#[test]
fn credited_count_survives_denial_write() {
    let fx = Fx::new();
    fx.gate
        .write_state(&json!({ "checked": [], "last_active": now_ms(), "fact_force_credited": 4 }));
    assert_not_credited(
        &fx.edit_env(&p("src/widget_factory.py"), None, &[]),
        "deny path",
    );
    assert_eq!(
        fx.state()["fact_force_credited"],
        4,
        "denial write keeps credited count"
    );
    assert_eq!(fx.state()["fact_force_denials"], 1);
}

/// A 50 MB transcript is credited from its tail.
#[test]
fn large_transcript_credited_from_tail() {
    let fx = Fx::new();
    let big = fx.tdir.path().join("big.jsonl");
    let big_size: u64 = 50 * 1024 * 1024;
    let mut tail = vec![fx.human("now")];
    tail.extend(fx.search("toolu_big", "Grep", json!({ "pattern": "widget_factory" })));
    for i in 0..50 {
        tail.extend(fx.search(
            &format!("toolu_t{i}"),
            "Read",
            json!({ "file_path": p(&format!("f{i}.js")) }),
        ));
    }
    {
        use std::io::{Seek, SeekFrom, Write};
        let mut f = std::fs::File::create(&big).unwrap();
        writeln!(f, "{}", fx.human("ancient")).unwrap();
        f.set_len(big_size).unwrap();
        f.seek(SeekFrom::Start(big_size)).unwrap();
        let body: Vec<String> = tail.iter().map(Value::to_string).collect();
        write!(f, "\n{}\n", body.join("\n")).unwrap();
    }
    assert!(
        std::fs::metadata(&big).unwrap().len() > big_size,
        "fixture is > 50 MB"
    );
    let out = fx.edit_env(&p("src/widget_factory.py"), Some(&big), &[]);
    assert!(
        out.context.contains("Prior search seen"),
        "credited from the tail: {}",
        out.run.stdout
    );
}

fn docs_grep(fx: &Fx, id: &str, pattern: &str) -> PathBuf {
    fx.turn(vec![
        vec![fx.human("x")],
        fx.search(id, "Grep", json!({ "pattern": pattern, "path": p("docs") })),
    ])
}

/// A denial names a search that looked outside the file directory.
#[test]
fn miss_line_names_out_of_scope_search() {
    let fx = Fx::new();
    let t = docs_grep(&fx, "toolu_o1", "widget_factory");
    let out = fx.edit(&p("src/widget_factory.py"), &t);
    assert_not_credited(&out, "out of scope");
    let line = miss_line(&out.reason);
    assert!(
        line.contains("(Grep widget_factory)"),
        "{line} {}",
        out.reason
    );
    assert!(
        line.contains("its search path does not contain this file"),
        "{line}"
    );
}

/// A denial names a search whose filters excluded the file.
#[test]
fn miss_line_names_excluding_filters() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search(
            "toolu_x1",
            "Bash",
            json!({ "command": "rg -g '!*.py' widget_factory ." }),
        ),
    ]);
    let out = fx.edit(&p("src/widget_factory.py"), &t);
    assert_not_credited(&out, "excluded");
    assert!(
        miss_line(&out.reason).contains("its filters exclude this file"),
        "{}",
        out.reason
    );
}

/// A same-batch search outranks an out-of-scope one in the miss line.
#[test]
fn miss_line_names_same_batch_search() {
    let fx = Fx::new();
    let target = p("src/widget_factory.py");
    let mut records = vec![fx.human("x")];
    records.extend(fx.search(
        "toolu_far",
        "Grep",
        json!({ "pattern": "widget_factory", "path": p("docs") }),
    ));
    records.push(fx.batch(
        "msg_b4batch",
        "toolu_sb",
        "Grep",
        json!({ "pattern": "widget_factory" }),
    ));
    records.push(fx.batch(
        "msg_b4batch",
        "toolu_se",
        "Edit",
        json!({ "file_path": target }),
    ));
    records.push(fx.tool_result("toolu_sb", false));
    let t = fx.transcript_opt(records, false);
    let run = fx.hook(
        &json!({ "tool_name": "Edit", "tool_use_id": "toolu_se", "cwd": ROOT, "transcript_path": t.to_str().unwrap(),
                 "tool_input": { "file_path": target, "old_string": "a", "new_string": "b" } }),
        &[],
    );
    let reason = decision(&run).unwrap()["permissionDecisionReason"]
        .as_str()
        .unwrap()
        .to_string();
    let line = miss_line(&reason);
    assert!(
        line.contains("same batch as this call"),
        "same batch outranks out of scope: {line}"
    );
}

/// A denial names a search that only read piped input.
#[test]
fn miss_line_names_piped_input_search() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search(
            "toolu_p1",
            "Bash",
            json!({ "command": "git diff | grep widget_factory" }),
        ),
    ]);
    let out = fx.edit(&p("src/widget_factory.py"), &t);
    assert_not_credited(&out, "stdin");
    assert!(
        miss_line(&out.reason).contains("it searched piped input, not the tree"),
        "{}",
        out.reason
    );
}

/// A denial names a Read or a non-search command of the file.
#[test]
fn miss_line_names_read_or_non_search_command() {
    let fx = Fx::new();
    let target = p("src/widget_factory.py");
    let read = fx.transcript(vec![
        fx.human("x"),
        fx.tool_use("toolu_r1", "Read", json!({ "file_path": target })),
        fx.tool_result("toolu_r1", false),
    ]);
    let out = fx.edit(&target, &read);
    assert_not_credited(&out, "read");
    let line = miss_line(&out.reason);
    assert!(
        line.contains(&format!("(Read {target})")),
        "{line} {}",
        out.reason
    );
    assert!(
        line.contains("only Glob, Grep, LS and shell search commands count"),
        "{line}"
    );
    fx.clear();
    let cat = fx.turn(vec![
        vec![fx.human("x")],
        fx.search(
            "toolu_c1",
            "Bash",
            json!({ "command": "cat src/widget_factory.py" }),
        ),
    ]);
    let out = fx.edit(&target, &cat);
    assert!(
        miss_line(&out.reason).contains("(Bash cat src/widget_factory.py)"),
        "{}",
        out.reason
    );
}

/// A denial explains that a generic file name never matches.
#[test]
fn miss_line_explains_generic_name() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_g1", "Grep", json!({ "pattern": "index" })),
    ]);
    let out = fx.edit(&p("src/index.py"), &t);
    assert_not_credited(&out, "generic");
    assert!(
        miss_line(&out.reason).contains("this file name is too generic to match a search"),
        "{}",
        out.reason
    );
}

/// No closest-search line appears when nothing in the turn mentions the file.
#[test]
fn no_miss_line_without_a_mention() {
    let fx = Fx::new();
    let t = fx.turn(vec![
        vec![fx.human("x")],
        fx.search("toolu_n1", "Grep", json!({ "pattern": "unrelated_thing" })),
    ]);
    let out = fx.edit(&p("src/widget_factory.py"), &t);
    assert_not_credited(&out, "unrelated");
    assert_eq!(miss_line(&out.reason), "");
    assert!(!out.reason.contains(MISS_PREFIX));
    let none = fx.edit_env(&p("src/other_file.py"), None, &[]);
    assert!(!none.reason.contains(MISS_PREFIX), "no transcript, no line");
}

/// The closest-search detail is sanitized and bounded.
#[test]
fn miss_line_detail_sanitized_and_bounded() {
    let fx = Fx::new();
    let noisy = format!("widget_factory \u{202e}\u{200b}{}\u{7}", "z".repeat(200));
    let t = docs_grep(&fx, "toolu_s1", &noisy);
    let out = fx.edit(&p("src/widget_factory.py"), &t);
    let line = miss_line(&out.reason);
    assert!(!line.is_empty(), "{}", out.reason);
    for bad in ['\u{202e}', '\u{200b}', '\u{7}'] {
        assert!(!line.contains(bad), "no U+{:x}", bad as u32);
    }
    let start = line.find("(Grep ").unwrap() + 6;
    let end = line.find("):").unwrap();
    let detail = &line[start..end];
    assert!(
        detail.chars().count() <= 60,
        "detail bounded: {}",
        detail.chars().count()
    );
    assert!(detail.ends_with("..."), "truncation marked");
}

/// Sensitive targets never get a closest-search line.
#[test]
fn sensitive_targets_have_no_miss_line() {
    let fx = Fx::new();
    let t = docs_grep(&fx, "toolu_k1", "login_view");
    let out = fx.edit(&p("src/auth/login_view.py"), &t);
    assert_not_credited(&out, "sensitive");
    assert!(!out.reason.contains(MISS_PREFIX), "{}", out.reason);
}

/// Condensed denials and MultiEdit denials carry the closest-search line.
#[test]
fn condensed_and_multiedit_carry_miss_line() {
    let fx = Fx::new();
    let target = p("src/widget_factory.py");
    let t = docs_grep(&fx, "toolu_m1", "widget_factory");
    let condensed = fx.edit_env(
        &target,
        Some(&t),
        &[("GATEGUARD_FACT_FORCE_FULL_DENIALS", "0")],
    );
    assert!(!condensed.reason.contains('\n'), "still one line");
    assert!(
        condensed
            .reason
            .contains(&format!("{MISS_PREFIX} (Grep widget_factory)")),
        "{}",
        condensed.reason
    );
    fx.clear();
    let multi = fx.run(
        "MultiEdit",
        json!({ "edits": [{ "file_path": target, "old_string": "a", "new_string": "b" }] }),
        Some(&t),
        &[],
    );
    assert!(
        miss_line(&multi.reason).contains("(Grep widget_factory)"),
        "{}",
        multi.reason
    );
}

type SearchCase = (&'static str, &'static str, Value);

fn grep_case(label: &'static str, input: Value) -> SearchCase {
    (label, "Grep", input)
}

fn bash_case(label: &'static str, command: &str) -> SearchCase {
    (label, "Bash", json!({ "command": command }))
}

fn run_exclusion_cases(cases: &[SearchCase], target: &str, credited: bool, nothing_credited: bool) {
    check_all(
        cases,
        |c| c.0.to_string(),
        |(label, name, input)| {
            let fx = Fx::new();
            let out = fx.edit(target, &fx.exclusion_turn(name, input.clone()));
            if credited {
                assert_credited(&out, label);
            } else {
                assert_not_credited(&out, label);
                if nothing_credited {
                    assert!(
                        is_zeroish(&fx.state()["fact_force_credited"]),
                        "{label}: nothing credited"
                    );
                }
            }
        },
    );
}

/// An exclusion, or a lookup by the target's own name, never credits the target.
#[test]
fn exclusions_never_credit() {
    let cases = vec![
        grep_case(
            "Grep glob !widget.py",
            json!({ "pattern": "TODO", "glob": "!widget.py", "path": ROOT }),
        ),
        grep_case(
            "Grep glob list with an exclusion",
            json!({ "pattern": "widget", "glob": "*.js,!widget.py", "path": ROOT }),
        ),
        grep_case(
            "Grep path-style exclusion covering the target",
            json!({ "pattern": "widget", "glob": "!src/**", "path": ROOT }),
        ),
        grep_case(
            "Grep positive basename glob that misses the target",
            json!({ "pattern": "widget", "glob": "*.md", "path": ROOT }),
        ),
        bash_case("rg -g '!widget.py'", "rg -g '!widget.py' TODO ."),
        bash_case("rg --glob=!widget.py", "rg --glob=!widget.py TODO ."),
        bash_case(
            "rg --iglob exclusion, other case",
            "rg --iglob '!WIDGET.py' TODO .",
        ),
        bash_case("rg -g exclusion of the directory", "rg -g '!src/' widget ."),
        bash_case(
            "rg -g positive glob that misses the target",
            "rg -g '*.md' widget .",
        ),
        bash_case(
            "grep --exclude=widget.py",
            "grep -r --exclude=widget.py TODO .",
        ),
        bash_case(
            "grep --exclude-dir of the target dir",
            "grep -rn --exclude-dir=src widget .",
        ),
        bash_case(
            "grep --exclude-from (unknown exclusions)",
            "grep -r --exclude-from=skip.txt widget .",
        ),
        bash_case(
            "grep --include that misses the target",
            "grep -r --include=*.md widget .",
        ),
        bash_case("find -not -name", "find . -not -name widget.py"),
        bash_case("find ! -name", "find . ! -name widget.py -type f"),
        bash_case(
            "find -path ... -prune",
            "find . -path ./src/widget.py -prune -o -print",
        ),
        bash_case(
            "find -name that misses the target",
            "find . -name widget.md",
        ),
        bash_case("fd -E widget.py", "fd -E widget.py py src"),
        bash_case("fd --exclude widget.py", "fd --exclude widget.py py ."),
        bash_case("ls -I widget.py", "ls -I widget.py src"),
        bash_case("tree -I 'widget*'", "tree -I 'widget*' src"),
        (
            "Get-ChildItem -Exclude",
            "PowerShell",
            json!({ "command": "Get-ChildItem -Recurse -Exclude widget.py" }),
        ),
        bash_case("rg brace exclusion", "rg -g '!*.{py,js}' widget ."),
        bash_case("rg deep directory exclusion", "rg -g '!**/src/**' widget ."),
        bash_case(
            "rg character-class exclusion",
            "rg -g '!w[i]dget.py' TODO .",
        ),
        bash_case(
            "rg exclusion in a short-flag cluster",
            "rg -ig'!widget.py' TODO .",
        ),
        bash_case(
            "find negated group",
            "find . ! ( -name widget.py -o -name x.py ) -print",
        ),
        bash_case("git ls-files -x", "git ls-files -x widget.py src"),
        bash_case(
            "find -name widget.py (lookup by own name)",
            "find . -name widget.py",
        ),
        grep_case(
            "Grep TODO glob widget.py (lookup by own name)",
            json!({ "pattern": "TODO", "glob": "widget.py", "path": ROOT }),
        ),
    ];
    run_exclusion_cases(&cases, EXCLUSION_TARGET, false, true);
}

/// Controls whose filters admit the target still credit.
#[test]
fn exclusion_controls_still_credit() {
    let cases = vec![
        bash_case("rg -g '*.py' widget", "rg -g '*.py' widget ."),
        grep_case(
            "Grep widget glob *.py",
            json!({ "pattern": "widget", "glob": "*.py", "path": ROOT }),
        ),
        bash_case(
            "rg -g '!*.md' widget (exclusion does not cover the target)",
            "rg -g '!*.md' widget .",
        ),
        grep_case(
            "Grep widget glob *.{py,js} (braces are one glob)",
            json!({ "pattern": "widget", "glob": "*.{py,js}", "path": ROOT }),
        ),
        grep_case(
            "Grep widget glob !node_modules/**",
            json!({ "pattern": "widget", "glob": "!node_modules/**", "path": ROOT }),
        ),
        bash_case(
            "grep --exclude-dir=node_modules widget",
            "grep -r --exclude-dir=node_modules widget .",
        ),
        bash_case("find -name 'widget.*'", "find . -name 'widget.*'"),
        grep_case(
            "Grep TODO glob widget.* (positive glob names the stem)",
            json!({ "pattern": "TODO", "glob": "widget.*", "path": ROOT }),
        ),
    ];
    run_exclusion_cases(&cases, EXCLUSION_TARGET, true, false);
}

type RelCase = (&'static str, &'static str, Value, bool);

fn run_rel_cases(cases: &[RelCase]) {
    check_all(
        cases,
        |c| c.0.to_string(),
        |(label, rel, search, credited)| {
            let fx = Fx::new();
            let (tool, input) = match search {
                Value::String(command) if command.starts_with("Get-ChildItem") => {
                    ("PowerShell", json!({ "command": command }))
                }
                Value::String(command) => ("Bash", json!({ "command": command })),
                other => {
                    let mut input = other.clone();
                    input["path"] = json!(ROOT);
                    ("Grep", input)
                }
            };
            let out = fx.edit(&p(rel), &fx.exclusion_turn(tool, input));
            if *credited {
                assert_credited(&out, label);
            } else {
                assert_not_credited(&out, label);
            }
        },
    );
}

fn rel(label: &'static str, rel: &'static str, command: &str, credited: bool) -> RelCase {
    (label, rel, json!(command), credited)
}

/// Bracket classes in filter globs match exactly.
#[test]
fn bracket_classes_match_exactly() {
    let cases = vec![
        rel(
            "include class of a dot does not admit another character",
            "src/fooXjs",
            "rg -g 'foo[.]js' fooXjs .",
            false,
        ),
        rel(
            "include class of a dot admits the dot",
            "src/widget.py",
            "rg -g 'widget[.]py' widget .",
            true,
        ),
        rel(
            "include negated class admits another character",
            "src/widget.py",
            "rg -g 'widge[!x].py' widget .",
            true,
        ),
        rel(
            "include negated class rejects its member",
            "src/widget.py",
            "rg -g 'widge[!t].py' widget .",
            false,
        ),
        rel(
            "include caret-negated class rejects its member",
            "src/widget.py",
            "rg -g 'widge[^t].py' widget .",
            false,
        ),
        rel(
            "include range admits a member",
            "src/widget.py",
            "rg -g 'widge[r-u].py' widget .",
            true,
        ),
        rel(
            "include range rejects a non-member",
            "src/widget.py",
            "rg -g 'widge[a-f].py' widget .",
            false,
        ),
        rel(
            "include range is case-insensitive",
            "src/widget.py",
            "rg -g 'widge[R-U].py' widget .",
            true,
        ),
        rel(
            "include class with a literal ] first",
            "src/widget.py",
            "rg -g 'widge[]t].py' widget .",
            true,
        ),
        (
            "Grep include class of a dot does not admit another character",
            "src/fooXjs",
            json!({ "pattern": "fooXjs", "glob": "foo[.]js" }),
            false,
        ),
        rel(
            "include with an unclosed class admits nothing",
            "src/widget.py",
            "rg -g 'widget[.py' widget .",
            false,
        ),
        rel(
            "include with an empty class admits nothing",
            "src/widget.py",
            "rg -g 'widget[].py' widget .",
            false,
        ),
        rel(
            "exclusion class covering the target blocks it",
            "src/widget.py",
            "rg -g '!widge[t].py' widget .",
            false,
        ),
        rel(
            "exclusion range covering the target blocks it",
            "src/widget.py",
            "rg -g '!widge[s-u].py' widget .",
            false,
        ),
        rel(
            "exclusion class of a dot does not cover another character",
            "src/widgetXjs",
            "rg -g '!widget[.]js' widgetXjs .",
            true,
        ),
        rel(
            "exclusion negated class does not cover its member",
            "src/widget.py",
            "rg -g '!widge[!t].py' widget .",
            true,
        ),
        rel(
            "exclusion with an unclosed class covers the target",
            "src/widget.py",
            "rg -g '!zzz[' widget .",
            false,
        ),
        rel(
            "exclusion with an empty negated class covers the target",
            "src/widget.py",
            "rg -g '!zzz[!]' widget .",
            false,
        ),
    ];
    run_rel_cases(&cases);
}

/// Directory-qualified include globs restrict the search.
#[test]
fn path_include_globs_restrict_search() {
    let long_include = format!("rg -g '{}*.py' widget .", "a".repeat(300));
    let cases = vec![
        rel(
            "rg include in another directory",
            "lib/fooXjs.js",
            "rg -g 'src/*.js' fooXjs .",
            false,
        ),
        rel(
            "rg --glob include in another directory",
            "src/widget.py",
            "rg --glob=docs/*.py widget .",
            false,
        ),
        rel(
            "rg recursive include of another directory",
            "src/widget.py",
            "rg -g 'lib/**' widget .",
            false,
        ),
        rel(
            "rg include anchored at the search root",
            "vendor/src/widget.py",
            "rg -g 'src/*.py' widget .",
            false,
        ),
        rel(
            "rg include that does not cross a directory",
            "src/deep/widget.py",
            "rg -g 'src/*.py' widget .",
            false,
        ),
        rel(
            "rg include relative to a narrower search path",
            "src/widget.py",
            "rg -g 'src/*.py' widget src",
            false,
        ),
        (
            "Grep include in another directory",
            "src/widget.py",
            json!({ "pattern": "widget", "glob": "lib/*.py" }),
            false,
        ),
        rel(
            "grep --include matches base names only",
            "src/widget.py",
            "grep -r --include=src/*.py widget .",
            false,
        ),
        rel(
            "find -name with a slash matches nothing",
            "src/widget.py",
            "find . -name 'src/widget.py'",
            false,
        ),
        rel(
            "PowerShell -Include with a path matches nothing",
            "src/widget.py",
            "Get-ChildItem -Recurse -Include src/widget.py",
            false,
        ),
        rel(
            "rg include past the length bound admits nothing",
            "src/widget.py",
            &long_include,
            false,
        ),
        rel(
            "rg include of the target directory",
            "src/widget.py",
            "rg -g 'src/*.py' widget .",
            true,
        ),
        rel(
            "rg include with a leading slash",
            "src/widget.py",
            "rg -g '/src/*.py' widget .",
            true,
        ),
        rel(
            "rg include with a leading **/",
            "vendor/src/widget.py",
            "rg -g '**/src/*.py' widget .",
            true,
        ),
        rel(
            "rg recursive include of the target directory",
            "src/deep/widget.py",
            "rg -g 'src/**' widget .",
            true,
        ),
        rel(
            "rg include relative to the search path",
            "src/deep/widget.py",
            "rg -g 'deep/*.py' widget src",
            true,
        ),
        (
            "Grep include of the target directory",
            "src/widget.py",
            json!({ "pattern": "widget", "glob": "src/**/*.py" }),
            true,
        ),
    ];
    run_rel_cases(&cases);
}

/// The search prefilter never hides a search that names the target.
#[test]
fn search_prefilter_keeps_target_mentions() {
    let cases = [
        ("rg wid''get .", true),
        ("rg \"wid\"get .", true),
        ("rg WIDGET .", true),
        ("rg gadget .", false),
    ];
    check_all(
        &cases,
        |c| c.0.to_string(),
        |(command, credited)| {
            let fx = Fx::new();
            let out = fx.edit(
                EXCLUSION_TARGET,
                &fx.exclusion_turn("Bash", json!({ "command": command })),
            );
            if *credited {
                assert_credited(&out, command);
            } else {
                assert_not_credited(&out, command);
            }
        },
    );
}

fn ps_cases(commands: &[&'static str]) -> Vec<SearchCase> {
    commands
        .iter()
        .map(|c| (*c, "PowerShell", json!({ "command": c })))
        .collect()
}

/// Every PowerShell spelling of -Exclude is an exclusion and never credits the target.
#[test]
fn powershell_exclusions_never_credit() {
    let cases = ps_cases(&[
        "Get-ChildItem -Recurse -ex widget.py",
        "Get-ChildItem -Recurse -EXC widget.py",
        "gci -Recurse -Excl widget.py",
        "Get-ChildItem -Recurse -Exclude:widget.py",
        "Get-ChildItem -Recurse -exclu:widget.py",
        "Get-ChildItem -Recurse -Exclude: widget.py",
        "Get-ChildItem -Recurse -Exclude a.py, widget.py",
        "Get-ChildItem -Recurse -Exclude a.py ,widget.py",
        "Get-ChildItem -Recurse -Exclude a.py , widget.py",
        "Get-ChildItem -Recurse -Exclude a.py,widget.py",
        "Get-ChildItem -Recurse -Exclude:a.py, widget.py",
        "Select-String -Pattern TODO -Path src/* -ex widget.py",
        "sls TODO src/* -Exclude a.py, widget.py",
        "Get-ChildItem -Recurse -e:widget.py",
        "Get-ChildItem -Recurse -Nonesuch:widget.py",
        "Get-ChildItem -Recurse -in widget.py",
    ]);
    run_exclusion_cases(&cases, EXCLUSION_TARGET, false, true);
}

/// PowerShell controls whose filters admit the target still credit.
#[test]
fn powershell_controls_still_credit() {
    let cases = ps_cases(&[
        "Get-ChildItem -Path src -Recurse -Filter widget.*",
        "Get-ChildItem -Recurse -Filt:widget.*",
        "Get-ChildItem -Recurse -Include a.md, widget.py",
        "Get-ChildItem -Recurse -Exclude a.md, b.md -Filter widget.*",
        "Select-String -Pattern widget -Path src/* -Exclude a.md",
    ]);
    run_exclusion_cases(&cases, EXCLUSION_TARGET, true, false);
}

/// A PowerShell lookup of the target by its own name, or an include list missing it, never credits.
#[test]
fn powershell_lookups_and_include_lists_do_not_credit() {
    let cases = ps_cases(&[
        "Get-ChildItem -Path src -Recurse -Filter widget.py",
        "Get-ChildItem -Recurse -Filt:widget.py",
        "Get-ChildItem -Recurse -Include a.md, widget.md",
    ]);
    run_exclusion_cases(&cases, EXCLUSION_TARGET, false, false);
}

struct Scope {
    fx: Fx,
    session: Cell<usize>,
}

impl Scope {
    fn new() -> Scope {
        let fx = Fx::project();
        for dir in ["src/handlers", "handlers", "f"] {
            std::fs::create_dir_all(Path::new(&fx.root).join(dir)).unwrap();
        }
        for file in [
            "src/payment.py",
            "src/auth.py",
            "src/payment_service.py",
            "top.py",
        ] {
            std::fs::write(Path::new(&fx.root).join(file), "x").unwrap();
        }
        Scope {
            fx,
            session: Cell::new(0),
        }
    }

    fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.fx.root)
    }

    fn run(&self, tool: &str, input: Value, t: &Path, extra: Value) -> Out {
        self.session.set(self.session.get() + 1);
        let mut payload = self.fx.payload(tool, input, Some(t));
        payload["session_id"] = json!(format!("scope-{}", self.session.get()));
        merge(&mut payload, extra);
        if payload["tool_use_id"].is_null() {
            payload.as_object_mut().unwrap().remove("tool_use_id");
        }
        self.fx.run_payload(&payload, &[])
    }

    fn edit_x(&self, rel: &str, t: &Path, extra: Value) -> Out {
        let input = json!({ "file_path": self.path(rel), "old_string": "a", "new_string": "b" });
        self.run("Edit", input, t, extra)
    }

    fn edit(&self, rel: &str, t: &Path) -> Out {
        self.edit_x(rel, t, json!({}))
    }

    fn write_x(&self, rel: &str, t: &Path, extra: Value) -> Out {
        self.run(
            "Write",
            json!({ "file_path": self.path(rel), "content": "x" }),
            t,
            extra,
        )
    }

    fn write(&self, rel: &str, t: &Path) -> Out {
        self.write_x(rel, t, json!({}))
    }

    fn turn(&self, records: Vec<Value>) -> PathBuf {
        let mut all = vec![self.fx.human("fix")];
        all.extend(records);
        self.fx.transcript(all)
    }

    fn bash(&self, id: &str, command: &str) -> Vec<Value> {
        self.fx.search(id, "Bash", json!({ "command": command }))
    }

    fn msg(&self, id: &str, message_id: &str, name: &str, input: Value) -> Value {
        self.fx.batch(message_id, id, name, input)
    }

    fn result(&self, id: &str, extra: Value) -> Value {
        let mut block = json!({ "type": "tool_result", "tool_use_id": id, "content": "ok" });
        merge(&mut block, extra);
        json!({ "type": "user", "uuid": self.fx.next_uuid(), "message": { "role": "user", "content": [block] } })
    }

    fn deny_bash(&self, rel: &str, id: &str, command: &str, label: &str) {
        assert_not_credited(&self.edit(rel, &self.turn(self.bash(id, command))), label);
    }

    fn credit_bash(&self, rel: &str, id: &str, command: &str, label: &str) {
        assert_credited(&self.edit(rel, &self.turn(self.bash(id, command))), label);
    }
}

/// A directory listing does not credit a Write that overwrites an existing file.
#[test]
fn scope_listing_does_not_credit_overwrite() {
    let s = Scope::new();
    let fx = &s.fx;
    assert_not_credited(
        &s.write(
            "src/payment.py",
            &s.turn(fx.search("toolu_h1a", "LS", json!({ "path": "src" }))),
        ),
        "LS src -> overwrite payment.py",
    );
    assert_not_credited(
        &s.write("top.py", &s.turn(s.bash("toolu_h1b", "grep -rn TODO ."))),
        "grep -rn TODO . -> overwrite top.py",
    );
    assert_not_credited(
        &s.write(
            "src/handlers/../payment.py",
            &s.turn(fx.search("toolu_h1c", "Glob", json!({ "pattern": "src/*.py" }))),
        ),
        "Glob src/*.py -> overwrite",
    );
}

/// Shell patterns and flag values are not directories.
#[test]
fn scope_patterns_and_flag_values_are_not_directories() {
    let s = Scope::new();
    assert_not_credited(
        &s.write(
            "handlers/zzzz_new.py",
            &s.turn(s.bash("toolu_h2a", "grep -r handlers src")),
        ),
        "grep pattern as dir",
    );
    assert_not_credited(
        &s.write(
            "f/qqqq_new.py",
            &s.turn(s.bash("toolu_h2b", "find . -type f -name x")),
        ),
        "find -type value as dir",
    );
    assert_not_credited(
        &s.write(
            "handlers/rg_new.py",
            &s.turn(s.bash("toolu_h2c", "rg -g handlers TODO src")),
        ),
        "rg -g value as dir",
    );
    let sls = s.fx.search(
        "toolu_h2d",
        "PowerShell",
        json!({ "command": "Select-String handlers src/*.py" }),
    );
    assert_not_credited(&s.write("handlers/sls_new.py", &s.turn(sls)), "sls pattern");
}

/// Bare cwd operands and missing directories give no directory credit.
#[test]
fn scope_bare_cwd_and_missing_dirs_no_credit() {
    let s = Scope::new();
    assert_not_credited(
        &s.write(
            "zzz_new.py",
            &s.turn(s.bash("toolu_h2e", "grep -rn TODO .")),
        ),
        "grep -rn TODO .",
    );
    assert_not_credited(
        &s.write(
            "nothere/new_mod.py",
            &s.turn(s.bash("toolu_h2f", "ls nothere")),
        ),
        "ls of a missing dir",
    );
    assert_not_credited(
        &s.write(
            "top.py/new_mod.py",
            &s.turn(s.bash("toolu_h2g", "ls top.py")),
        ),
        "ls of a file, not a dir",
    );
}

/// Glob with no literal prefix, or no glob characters, names no directory.
#[test]
fn scope_glob_without_prefix_names_no_directory() {
    let s = Scope::new();
    let glob =
        |id: &str, pattern: &str| s.turn(s.fx.search(id, "Glob", json!({ "pattern": pattern })));
    assert_not_credited(
        &s.write("brandnew.py", &glob("toolu_h2h", "**/*")),
        "Glob **/*",
    );
    assert_not_credited(
        &s.write("otherzz.py", &glob("toolu_h2i", "qqq.txt")),
        "Glob qqq.txt",
    );
    assert_not_credited(
        &s.write(
            "src/handlers/brand_new.py",
            &glob("toolu_h2j", "src/handlers/x.py"),
        ),
        "Glob file lookup",
    );
}

/// Stems match on word boundaries only.
#[test]
fn scope_stems_match_word_boundaries() {
    let s = Scope::new();
    let grep = |id: &str, input: Value| s.turn(s.fx.search(id, "Grep", input));
    assert_not_credited(
        &s.edit(
            "src/auth.py",
            &grep("toolu_m1a", json!({ "pattern": "author" })),
        ),
        "author vs auth",
    );
    assert_not_credited(
        &s.edit(
            "src/payment.py",
            &grep(
                "toolu_m1b",
                json!({ "pattern": "TODO", "glob": "**/payments/**" }),
            ),
        ),
        "payments glob",
    );
    assert_credited(
        &s.edit(
            "src/auth.py",
            &grep("toolu_m1c", json!({ "pattern": "def auth(" })),
        ),
        "auth( boundary",
    );
}

/// Shell segments that only read stdin never credit.
#[test]
fn scope_stdin_segments_never_credit() {
    let s = Scope::new();
    s.deny_bash(
        "src/payment.py",
        "toolu_m1d",
        "echo payment | grep payment",
        "echo | grep",
    );
    s.deny_bash(
        "src/payment.py",
        "toolu_m1e",
        "cat README | grep -c payment",
        "cat | grep -c",
    );
    s.deny_bash(
        "src/payment.py",
        "toolu_m1f",
        "echo payment | rg payment",
        "piped rg with no path",
    );
}

/// A shell segment that only reads the target is not a search.
#[test]
fn scope_reading_the_target_is_not_a_search() {
    let s = Scope::new();
    s.deny_bash(
        "src/payment.py",
        "toolu_m1g",
        "ls src/payment.py",
        "ls target",
    );
    s.deny_bash(
        "src/payment.py",
        "toolu_m1h",
        "grep -n . src/payment.py",
        "grep . target",
    );
    s.deny_bash(
        "src/payment.py",
        "toolu_m1i",
        "grep -n payment ./src/payment.py",
        "grep stem in target only",
    );
    let t = s.turn(s.fx.search(
        "toolu_m1j",
        "Grep",
        json!({ "pattern": "payment", "path": "src/payment.py" }),
    ));
    assert_not_credited(&s.edit("src/payment.py", &t), "Grep path = target");
}

/// Grep, Glob and LS with an explicit path only credit targets inside it.
#[test]
fn scope_explicit_path_limits_credit() {
    let s = Scope::new();
    let root = s.fx.root.clone();
    let cases = [
        (
            "toolu_m1k",
            "Grep",
            json!({ "pattern": "payment", "path": "/nonexistent/elsewhere" }),
            false,
            "Grep elsewhere",
        ),
        (
            "toolu_m1l",
            "Glob",
            json!({ "pattern": "payment.md", "path": "/nonexistent-dir" }),
            false,
            "Glob elsewhere",
        ),
        (
            "toolu_m1m",
            "Grep",
            json!({ "pattern": "TODO", "path": "x", "glob": "src/payments/**" }),
            false,
            "glob in another directory",
        ),
        (
            "toolu_m1n",
            "Glob",
            json!({ "pattern": "lib/**/payment*" }),
            false,
            "Glob prefix elsewhere",
        ),
        (
            "toolu_m1o",
            "Glob",
            json!({ "pattern": "payment.md", "path": root }),
            false,
            "file lookup in an ancestor dir",
        ),
        (
            "toolu_m1p",
            "Glob",
            json!({ "pattern": "src/payment.py" }),
            false,
            "lookup of the target itself",
        ),
        (
            "toolu_m1q",
            "Glob",
            json!({ "pattern": "src/payment.md" }),
            true,
            "file lookup beside the target",
        ),
    ];
    check_all(
        &cases,
        |c| c.4.to_string(),
        |(id, name, input, credited, label)| {
            let out = s.edit(
                "src/payment.py",
                &s.turn(s.fx.search(id, name, input.clone())),
            );
            if *credited {
                assert_credited(&out, label);
            } else {
                assert_not_credited(&out, label);
            }
        },
    );
}

/// Same-batch searches are excluded when the pending call cannot be located.
#[test]
fn scope_same_batch_excluded_without_pending_call() {
    let s = Scope::new();
    let fx = &s.fx;
    let edit = s.path("src/payment.py");
    let same_batch = fx.transcript_opt(
        vec![
            fx.human("fix"),
            s.msg("g1", "msg_B", "Grep", json!({ "pattern": "payment" })),
            s.msg("e1", "msg_B", "Edit", json!({ "file_path": edit })),
            s.result("g1", json!({})),
        ],
        false,
    );
    assert_not_credited(
        &s.edit("src/payment.py", &same_batch),
        "no tool_use_id: newest message excluded",
    );
    assert_not_credited(
        &s.edit_x(
            "src/payment.py",
            &same_batch,
            json!({ "tool_use_id": "e1" }),
        ),
        "tool_use_id located",
    );
    let not_yet = fx.transcript_opt(
        vec![
            fx.human("fix"),
            s.msg("g2", "msg_C", "Grep", json!({ "pattern": "payment" })),
            s.result("g2", json!({})),
        ],
        false,
    );
    assert_not_credited(
        &s.edit_x("src/payment.py", &not_yet, json!({ "tool_use_id": "e2" })),
        "tool_use_id not in transcript yet",
    );
    let no_msg_id = fx.transcript(vec![
        fx.human("fix"),
        json!({ "type": "assistant", "uuid": fx.next_uuid(), "message": { "role": "assistant", "content": [{ "type": "tool_use", "id": "g3", "name": "Grep", "input": { "pattern": "payment" } }] } }),
        s.result("g3", json!({})),
    ]);
    assert_not_credited(
        &s.edit("src/payment.py", &no_msg_id),
        "search without message.id",
    );
    let earlier = fx.transcript_opt(
        vec![
            fx.human("fix"),
            s.msg("g4", "msg_D", "Grep", json!({ "pattern": "payment" })),
            s.result("g4", json!({})),
            s.msg("e4", "msg_E", "Edit", json!({ "file_path": edit })),
        ],
        false,
    );
    assert_credited(
        &s.edit("src/payment.py", &earlier),
        "no tool_use_id: search in an older message still credits",
    );
}

/// A boundary without uuid yields a hashed turn id, so siblings do not cross turns.
#[test]
fn scope_hashed_turn_id_siblings_do_not_cross_turns() {
    let s = Scope::new();
    let fx = &s.fx;
    let no_uuid =
        |text: &str| json!({ "type": "user", "message": { "role": "user", "content": text } });
    let t1 = fx.transcript_opt(vec![no_uuid("turn one")], false);
    let t2 = fx.transcript_opt(
        vec![no_uuid("turn one"), no_uuid("turn TWO new request")],
        false,
    );
    let extra = json!({ "tool_use_id": null, "session_id": "hashed-turn-session" });
    let w1 = s.write_x("src/hashed-turn/hhh1.py", &t1, extra.clone());
    assert_eq!(w1.decision, "deny", "{}", w1.run.stdout);
    let w2 = s.write_x("src/hashed-turn/hhh2.py", &t2, extra);
    assert_eq!(
        w2.decision, "deny",
        "turn 2 sibling must be denied: {}",
        w2.run.stdout
    );
}

/// Compaction is a turn boundary.
#[test]
fn scope_compaction_is_a_turn_boundary() {
    let s = Scope::new();
    let fx = &s.fx;
    let pre = || {
        let mut v = vec![fx.human("orig task")];
        v.extend(fx.search("toolu_l2a", "Grep", json!({ "pattern": "payment" })));
        v
    };
    let summary = json!({ "type": "user", "uuid": fx.next_uuid(), "isCompactSummary": true, "message": { "role": "user", "content": "Summary: ..." } });
    let mut a = pre();
    a.push(json!({ "type": "system", "subtype": "compact_boundary" }));
    a.push(summary);
    assert_not_credited(&s.edit("src/payment.py", &fx.transcript(a)), "summary");
    let mut b = pre();
    b.push(json!({ "type": "system", "uuid": "cb-1", "subtype": "compact_boundary" }));
    assert_not_credited(
        &s.edit("src/payment.py", &fx.transcript(b)),
        "boundary only",
    );
}

/// Error results are recognised without a boolean is_error.
#[test]
fn scope_error_results_without_boolean_flag() {
    let s = Scope::new();
    let errored = |extra: Value| {
        s.turn(vec![
            s.fx.tool_use("toolu_l3", "Grep", json!({ "pattern": "payment" })),
            s.result("toolu_l3", extra),
        ])
    };
    let cases = [
        (
            json!({ "is_error": "true", "content": "Error: denied" }),
            "is_error \"true\"",
        ),
        (
            json!({ "content": "<tool_use_error>Permission denied</tool_use_error>" }),
            "string content",
        ),
        (
            json!({ "content": [{ "type": "text", "text": "  <tool_use_error>x</tool_use_error>" }] }),
            "text block",
        ),
    ];
    check_all(
        &cases,
        |c| c.1.to_string(),
        |(extra, label)| {
            assert_not_credited(&s.edit("src/payment.py", &errored(extra.clone())), label)
        },
    );
}

/// A tool_use id seen more than once in the turn never qualifies.
#[test]
fn scope_duplicate_tool_use_id_never_qualifies() {
    let s = Scope::new();
    let t = s.fx.transcript(vec![
        s.fx.human("x"),
        s.msg("g", "msg_1", "Grep", json!({ "pattern": "unrelated" })),
        s.result("g", json!({})),
        s.msg("g", "msg_2", "Grep", json!({ "pattern": "payment" })),
    ]);
    assert_not_credited(&s.edit("src/payment.py", &t), "duplicate id");
}

/// A cd anywhere in the turn disables shell directory credit; a stem counts with a known base.
#[test]
fn scope_cd_in_turn_disables_shell_directory_credit() {
    let s = Scope::new();
    let two = |a: (&str, &str), b: (&str, &str)| {
        let mut v = s.bash(a.0, a.1);
        v.extend(s.bash(b.0, b.1));
        s.turn(v)
    };
    assert_not_credited(
        &s.write(
            "handlers/new_mod.py",
            &two(("toolu_l7a", "cd src"), ("toolu_l7b", "ls handlers")),
        ),
        "cd then ls handlers",
    );
    assert_credited(
        &s.write(
            "handlers/new_mod2.py",
            &s.turn(s.bash("toolu_l7c", "ls handlers")),
        ),
        "control without cd",
    );
    assert_not_credited(
        &s.edit(
            "src/payment.py",
            &two(("toolu_l7d", "cd src"), ("toolu_l7e", "rg -n payment ..")),
        ),
        "relative operand after a cd in another call",
    );
    let abs = format!("rg -n payment {}/src", s.fx.root);
    assert_credited(
        &s.edit(
            "src/payment.py",
            &two(("toolu_l7f", "cd src"), ("toolu_l7g", &abs)),
        ),
        "stem after cd with an absolute operand",
    );
}

/// Documented search forms still credit.
#[test]
fn scope_documented_search_forms_credit() {
    let s = Scope::new();
    let fx = &s.fx;
    s.credit_bash(
        "src/payment.py",
        "toolu_p1",
        "rg -n payment src",
        "rg -n payment src",
    );
    assert_credited(
        &s.edit(
            "src/payment_service.py",
            &s.turn(fx.search(
                "toolu_p2",
                "Grep",
                json!({ "pattern": "payment_service", "path": "src" }),
            )),
        ),
        "Grep path src",
    );
    assert_credited(
        &s.write(
            "src/handlers/new_handler.py",
            &s.turn(fx.search(
                "toolu_p3",
                "Glob",
                json!({ "pattern": "src/handlers/*.py" }),
            )),
        ),
        "Glob dir",
    );
    assert_credited(
        &s.write(
            "src/handlers/ls_new.py",
            &s.turn(fx.search("toolu_p4", "LS", json!({ "path": "src/handlers" }))),
        ),
        "LS dir",
    );
    assert_credited(
        &s.write(
            "src/handlers/x_new.py",
            &s.turn(s.bash("toolu_p5", "find src/handlers -name \"*.py\"")),
        ),
        "find dir",
    );
    s.credit_bash(
        "src/auth.py",
        "toolu_p6",
        "grep -r . -e auth",
        "-e supplies the pattern",
    );
    assert_credited(
        &s.write(
            "src/handlers/grep_new.py",
            &s.turn(s.bash("toolu_p7", "grep -rn --include \"*.py\" TODO src/handlers/")),
        ),
        "grep dir",
    );
}

/// A shell search only credits targets inside what it searched.
#[test]
fn scope_shell_search_only_credits_inside_operands() {
    let s = Scope::new();
    let cases = [
        (
            "toolu_n1a",
            "grep -rn payment /usr/share/doc",
            "grep -rn outside the project",
        ),
        ("toolu_n1b", "rg payment docs", "rg in another directory"),
        (
            "toolu_n1c",
            "find /etc -name payment",
            "find outside the project",
        ),
        (
            "toolu_n1d",
            "rg payment < /etc/hostname",
            "rg reading stdin via <",
        ),
        (
            "toolu_n1e",
            "rg payment </etc/hostname",
            "rg reading stdin via <file",
        ),
        (
            "toolu_n1f",
            "grep -rn payment 0< /etc/hostname",
            "grep with only an input redirection",
        ),
        (
            "toolu_n1g",
            "rg payment</etc/hostname",
            "redirection glued to the pattern",
        ),
        ("toolu_n1h", "fd payment /etc", "fd outside the project"),
        (
            "toolu_n1i",
            "cd /elsewhere && rg payment src",
            "relative operand after an absolute cd",
        ),
        (
            "toolu_n1j",
            "git grep -n payment -- docs",
            "git grep limited to another directory",
        ),
    ];
    check_all(
        &cases,
        |c| c.2.to_string(),
        |(id, cmd, label)| s.deny_bash("src/payment.py", id, cmd, label),
    );
    let sls = s.fx.search(
        "toolu_n1k",
        "PowerShell",
        json!({ "command": "Select-String -Path docs/*.md -Pattern payment" }),
    );
    assert_not_credited(
        &s.edit("src/payment.py", &s.turn(sls)),
        "Select-String -Path in another directory",
    );
}

/// Scoped shell searches still credit.
#[test]
fn scope_scoped_shell_searches_credit() {
    let s = Scope::new();
    let root = s.fx.root.clone();
    let cases = [
        (
            "toolu_n1p1",
            "rg -n payment src".to_string(),
            "rg -n payment src",
        ),
        (
            "toolu_n1p2",
            "grep -rn payment .".to_string(),
            "grep -rn payment . (cwd scope)",
        ),
        (
            "toolu_n1p3",
            "find src -name \"payment*\"".to_string(),
            "find src",
        ),
        (
            "toolu_n1p4",
            "rg payment".to_string(),
            "rg with no operand searches the cwd",
        ),
        (
            "toolu_n1p5",
            "find . -name \"payment*\"".to_string(),
            "find .",
        ),
        (
            "toolu_n1p6",
            "rg payment docs src".to_string(),
            "one of several operands contains the target",
        ),
        (
            "toolu_n1p7",
            "rg -n payment src/payment.py src/auth.py".to_string(),
            "the target itself among other operands",
        ),
        (
            "toolu_n1p8",
            "rg payment src < /dev/null".to_string(),
            "operand before an input redirection",
        ),
        (
            "toolu_n1p9",
            format!("cd {root} && rg payment src"),
            "relative operand after an absolute cd into the project",
        ),
        (
            "toolu_n1p10",
            format!("grep -rn payment {root}/src"),
            "absolute operand",
        ),
        (
            "toolu_n1p11",
            "rg payment src/*.py".to_string(),
            "glob operand scopes to its literal directory",
        ),
    ];
    check_all(
        &cases,
        |c| c.2.to_string(),
        |(id, cmd, label)| s.credit_bash("src/payment.py", id, cmd, label),
    );
}

fn assert_sibling(out: &Out, label: &str) {
    assert_ne!(
        out.decision, "deny",
        "{label}: must not deny ({})",
        out.run.stdout
    );
    assert!(
        out.context.contains("[Fact-Forcing Gate] Sibling of "),
        "{label}: sibling note expected, got {}",
        out.run.stdout
    );
}

fn assert_denied_no_sibling(out: &Out, label: &str) {
    assert_eq!(
        out.decision, "deny",
        "{label}: expected deny, got {}",
        out.run.stdout
    );
    assert!(
        !out.context.contains("Sibling of"),
        "{label}: no sibling note"
    );
}

fn dir_gate_key(dir: &str) -> String {
    format!("code\u{0}{dir}")
}

impl Fx {
    fn abs(&self, rel: &str) -> String {
        format!("{}/{rel}", self.root)
    }

    fn pw(&self, rel: &str, t: Option<&Path>) -> Out {
        let input = json!({ "file_path": self.abs(rel), "content": "x" });
        self.run("Write", input, t, &[])
    }

    fn pe(&self, rel: &str, t: Option<&Path>) -> Out {
        self.edit_env(&self.abs(rel), t, &[])
    }

    fn new_turn(&self, text: &str) -> (String, PathBuf) {
        let human = self.human(text);
        let uuid = human["uuid"].as_str().unwrap().to_string();
        (uuid, self.transcript(vec![human]))
    }

    fn has_gate_ending(&self, rel_dir: &str) -> bool {
        let suffix = self.abs(rel_dir);
        self.state()["dir_gates"]
            .as_object()
            .is_some_and(|g| g.keys().any(|k| k.ends_with(&suffix)))
    }
}

/// Checked lookups under a simulated Windows root record lowercase forward-slash keys and no dir gate.
#[test]
fn sibling_windows_root_keys() {
    let win_root = "C:\\Users\\RUNNER~1\\AppData\\Local\\Temp\\gateguard-proj-abc";
    let fx = Fx::with_root(win_root.to_string(), None);
    let write = |path: String| {
        fx.run(
            "Write",
            json!({ "file_path": path, "content": "x" }),
            None,
            &[],
        )
    };
    let first = write(format!("{win_root}/src/widgets/w0.js"));
    let second = write(format!("{win_root}\\src\\widgets\\w1.js"));
    assert_eq!(first.decision, "deny", "{}", first.run.stdout);
    assert_eq!(second.decision, "deny", "{}", second.run.stdout);
    let state = fx.state();
    assert!(
        state["dir_gates"].as_object().is_none_or(|g| g.is_empty()),
        "no dir gate for an unresolvable directory: {state}"
    );
    let base = "c:/users/runner~1/appdata/local/temp/gateguard-proj-abc/src/widgets";
    assert!(
        fx.checked_has(&format!("{base}/w0.js")),
        "w0 checked: {state}"
    );
    assert!(
        fx.checked_has(&format!("{base}/w1.js")),
        "w1 checked (backslash spelling): {state}"
    );
}

/// Eight new files in one dir in the same turn give one deny and seven exact sibling notes.
#[test]
fn sibling_eight_new_files_one_deny() {
    let fx = Fx::project();
    let (uuid, t) = fx.new_turn("scaffold the widgets");
    assert_denied_no_sibling(&fx.pw("src/widgets/w0.js", Some(&t)), "first file");
    let expected = format!(
        "[Fact-Forcing Gate] Sibling of {} (gated earlier at denial #1 this session); proceeding without a repeat denial.",
        fx.abs("src/widgets/w0.js")
    );
    for i in 1..8 {
        let out = fx.pw(&format!("src/widgets/w{i}.js"), Some(&t));
        assert_sibling(&out, &format!("file {i}"));
        assert_eq!(out.context, expected);
    }
    let state = fx.state();
    assert_eq!(state["fact_force_denials"], 1, "one denial");
    assert_eq!(state["sibling_allows"], 7, "seven sibling allows");
    assert!(
        fx.checked_has(&fx.abs("src/widgets/w7.js")),
        "sibling marked checked"
    );
    let gate = &state["dir_gates"][dir_gate_key(&fx.abs("src/widgets"))];
    assert!(gate.is_object(), "dir gate keyed by canonical dir: {state}");
    assert_eq!(gate["turn"], json!(uuid));
    assert_eq!(gate["first"], json!(fx.abs("src/widgets/w0.js")));
    assert_eq!(gate["ordinal"], 1);
    assert!(gate["at"].as_f64().is_some_and(|a| a > 0.0));
    let retry = fx.pw("src/widgets/w3.js", Some(&t));
    assert_eq!(retry.decision, "", "{}", retry.run.stdout);
    assert_eq!(retry.context, "", "already checked: plain allow");
}

/// A different directory gets its own denial; a subdirectory is not a sibling.
#[test]
fn sibling_different_directory_denied() {
    let fx = Fx::project();
    let (_, t) = fx.new_turn("x");
    assert_denied_no_sibling(&fx.pw("src/a/one.js", Some(&t)), "dir a");
    assert_denied_no_sibling(&fx.pw("src/b/two.js", Some(&t)), "dir b");
    assert_denied_no_sibling(
        &fx.pw("src/a/nested/three.js", Some(&t)),
        "subdirectory is not a sibling",
    );
    assert_sibling(&fx.pw("src/b/four.js", Some(&t)), "dir b sibling");
}

/// The next human turn in the same dir is denied again and records the latest ordinal.
#[test]
fn sibling_next_turn_denied_again() {
    let fx = Fx::project();
    let turn1 = fx.human("first");
    let t1 = fx.transcript(vec![turn1.clone()]);
    assert_denied_no_sibling(&fx.pw("src/w/one.js", Some(&t1)), "turn 1");
    let t2 = fx.transcript(vec![turn1, fx.human("second")]);
    assert_denied_no_sibling(&fx.pw("src/w/two.js", Some(&t2)), "turn 2");
    assert_sibling(&fx.pw("src/w/three.js", Some(&t2)), "turn 2 sibling");
    assert_eq!(fx.pw("src/w/three.js", Some(&t2)).context, "", "checked");
    assert_eq!(
        fx.state()["dir_gates"][dir_gate_key(&fx.abs("src/w"))]["ordinal"],
        2,
        "latest denial ordinal recorded"
    );
}

/// A Write over an existing file in the gated dir is still denied per file.
#[test]
fn sibling_existing_file_write_still_denied() {
    let fx = Fx::project();
    std::fs::create_dir_all(fx.abs("src/e")).unwrap();
    std::fs::write(fx.abs("src/e/existing.js"), "old").unwrap();
    let (_, t) = fx.new_turn("x");
    assert_denied_no_sibling(&fx.pw("src/e/new.js", Some(&t)), "new file");
    assert_denied_no_sibling(&fx.pw("src/e/existing.js", Some(&t)), "existing file");
    assert!(
        is_zeroish(&fx.state()["sibling_allows"]),
        "no sibling allow"
    );
}

/// An existing-file Write denial does not open a dir gate.
#[test]
fn sibling_existing_file_denial_opens_no_gate() {
    let fx = Fx::project();
    std::fs::create_dir_all(fx.abs("src/f")).unwrap();
    std::fs::write(fx.abs("src/f/present.js"), "old").unwrap();
    let (_, t) = fx.new_turn("x");
    assert_denied_no_sibling(&fx.pw("src/f/present.js", Some(&t)), "existing file");
    assert_denied_no_sibling(
        &fx.pw("src/f/brand_new.js", Some(&t)),
        "new file after existing",
    );
}

/// An fs error resolving the target is treated as existing, so there is no collapse.
#[test]
fn sibling_fs_error_treated_as_existing() {
    let fx = Fx::project();
    std::fs::create_dir_all(fx.abs("src")).unwrap();
    std::fs::write(fx.abs("src/blocker"), "not a dir").unwrap();
    let (_, t) = fx.new_turn("x");
    assert_denied_no_sibling(&fx.pw("src/blocker/one.js", Some(&t)), "ENOTDIR first");
    assert_denied_no_sibling(&fx.pw("src/blocker/two.js", Some(&t)), "ENOTDIR second");
    assert!(!fx.has_gate_ending("src/blocker"), "no dir gate recorded");
}

/// Edit and MultiEdit in a gated dir are never collapsed.
#[test]
fn sibling_edit_and_multiedit_never_collapsed() {
    let fx = Fx::project();
    let (_, t) = fx.new_turn("x");
    assert_denied_no_sibling(&fx.pw("src/m/one.js", Some(&t)), "write");
    assert_denied_no_sibling(&fx.pe("src/m/two.js", Some(&t)), "edit sibling");
    let multi = fx.run(
        "MultiEdit",
        json!({ "edits": [{ "file_path": fx.abs("src/m/three.js"), "old_string": "a", "new_string": "b" }] }),
        Some(&t),
        &[],
    );
    assert_denied_no_sibling(&multi, "multiedit sibling");
    assert_sibling(
        &fx.pw("src/m/four.js", Some(&t)),
        "write sibling still works",
    );
}

/// An Edit denial does not open a dir gate.
#[test]
fn sibling_edit_denial_opens_no_gate() {
    let fx = Fx::project();
    let (_, t) = fx.new_turn("x");
    assert_denied_no_sibling(&fx.pe("src/n/one.js", Some(&t)), "edit");
    assert_denied_no_sibling(&fx.pw("src/n/two.js", Some(&t)), "write after edit");
}

/// Instruction-class siblings are each denied and open no dir gate.
#[test]
fn sibling_instruction_class_each_denied() {
    let fx = Fx::project();
    let (_, t) = fx.new_turn("x");
    assert_denied_no_sibling(&fx.pw("skills/foo/one.md", Some(&t)), "instruction 1");
    assert_denied_no_sibling(&fx.pw("skills/foo/two.md", Some(&t)), "instruction 2");
    assert!(
        !fx.has_gate_ending("skills/foo"),
        "instruction denial opens no dir gate"
    );
    assert_denied_no_sibling(
        &fx.pw("skills/foo/helper.js", Some(&t)),
        "code file after instruction denials",
    );
    assert_denied_no_sibling(
        &fx.pw("skills/foo/three.md", Some(&t)),
        "instruction after a code dir gate",
    );
}

/// Without a transcript a sibling collapses within 120 s and is denied after.
#[test]
fn sibling_no_transcript_window() {
    let fx = Fx::project();
    assert_denied_no_sibling(&fx.pw("src/nt/one.js", None), "first");
    assert_sibling(&fx.pw("src/nt/two.js", None), "within window");
    let mut state = fx.state();
    let key = dir_gate_key(&fx.abs("src/nt"));
    assert!(
        state["dir_gates"][&key]["turn"].is_null(),
        "turn null without transcript"
    );
    state["dir_gates"][&key]["at"] = json!(now_ms() - 121_000);
    fx.gate.write_state(&state);
    assert_denied_no_sibling(&fx.pw("src/nt/three.js", None), "after window");
}

/// A turn-scoped gate is not matched without a turn id, and vice versa.
#[test]
fn sibling_turn_and_null_turn_gates_do_not_mix() {
    let fx = Fx::project();
    let (_, t) = fx.new_turn("x");
    assert_denied_no_sibling(&fx.pw("src/tt/one.js", Some(&t)), "turn gate");
    assert_denied_no_sibling(&fx.pw("src/tt/two.js", None), "no-turn call vs turn gate");
    assert_denied_no_sibling(
        &fx.pw("src/tt/three.js", Some(&t)),
        "turn call vs null-turn gate",
    );
}

/// A prior search credits before the sibling rule applies.
#[test]
fn sibling_prior_search_credits_first() {
    let fx = Fx::project();
    let human = fx.human("x");
    let t = fx.transcript(vec![human.clone()]);
    assert_denied_no_sibling(&fx.pw("src/cr/one.js", Some(&t)), "first");
    let mut records = vec![human];
    records.extend(fx.search("toolu_c4g", "Grep", json!({ "pattern": "widget_factory" })));
    let t2 = fx.transcript(records);
    let out = fx.pw("src/cr/widget_factory.js", Some(&t2));
    assert!(
        out.context.contains("Prior search seen in this turn"),
        "{}",
        out.run.stdout
    );
    assert!(!out.context.contains("Sibling of"));
    assert!(
        is_zeroish(&fx.state()["sibling_allows"]),
        "credit is not a sibling allow"
    );
}

/// Counters record class names for denial, credit and sibling events, never paths.
#[test]
fn sibling_counters_record_class_names() {
    let fx = Fx::project();
    let mut records = vec![fx.human("x")];
    records.extend(fx.search("toolu_c4c", "Grep", json!({ "pattern": "widget_factory" })));
    let t = fx.transcript(records);
    assert_denied_no_sibling(&fx.pw("src/cc/one.js", Some(&t)), "code deny");
    assert_sibling(&fx.pw("src/cc/two.js", Some(&t)), "code sibling");
    assert_denied_no_sibling(&fx.pw("docs/guide_page.md", Some(&t)), "prose deny");
    assert_denied_no_sibling(&fx.pe("tests/a.test.js", Some(&t)), "test deny");
    assert_denied_no_sibling(&fx.pw("skills/x/SKILL.md", Some(&t)), "instruction deny");
    assert_credited(&fx.pe("lib/widget_factory.js", Some(&t)), "code credit");
    let state = fx.state();
    assert_eq!(
        state["denials_by_class"],
        json!({ "code": 1, "prose": 1, "test": 1, "instruction": 1 })
    );
    assert_eq!(state["credited_by_class"], json!({ "code": 1 }));
    assert_eq!(state["sibling_allows"], 1);
    assert_eq!(state["fact_force_denials"], 4);
    assert_eq!(state["fact_force_credited"], 1);
    let text =
        json!({ "d": state["denials_by_class"], "c": state["credited_by_class"] }).to_string();
    assert!(
        !text.contains('/'),
        "counters hold class names only, never paths"
    );
}

/// A state file without the counter fields loads and gains them.
#[test]
fn sibling_legacy_state_gains_counters() {
    let fx = Fx::project();
    fx.gate.write_state(&json!({ "checked": ["/elsewhere/x.js"], "last_active": now_ms(), "fact_force_denials": 2 }));
    let (_, t) = fx.new_turn("x");
    assert_denied_no_sibling(&fx.pw("src/old/one.js", Some(&t)), "deny");
    assert_sibling(&fx.pw("src/old/two.js", Some(&t)), "sibling");
    let state = fx.state();
    assert!(fx.checked_has("/elsewhere/x.js"));
    assert_eq!(state["fact_force_denials"], 3);
    assert_eq!(
        state["dir_gates"][dir_gate_key(&fx.abs("src/old"))]["ordinal"],
        3
    );
    assert_eq!(state["denials_by_class"], json!({ "code": 1 }));
    assert_eq!(state["credited_by_class"], json!({}));
    assert_eq!(state["sibling_allows"], 1);
    assert_eq!(state["fact_force_credited"], 0);
}

/// Malformed counter fields are tolerated and treated as empty or zero.
#[test]
fn sibling_malformed_counters_tolerated() {
    let fx = Fx::project();
    let bad = dir_gate_key(&fx.abs("src/bad"));
    let mut gates = serde_json::Map::new();
    gates.insert(bad.clone(), json!("nope"));
    gates.insert(dir_gate_key(&fx.abs("src/bad2")), json!({ "at": "x" }));
    gates.insert("other".to_string(), json!([1, 2]));
    fx.gate.write_state(&json!({
        "checked": [],
        "last_active": now_ms(),
        "dir_gates": gates,
        "denials_by_class": [5],
        "credited_by_class": { "code": -3, "prose": "x", "test": 2 },
        "sibling_allows": "many"
    }));
    assert_denied_no_sibling(&fx.pw("src/bad/one.js", None), "malformed gate ignored");
    assert_sibling(&fx.pw("src/bad/two.js", None), "fresh gate works");
    let state = fx.state();
    let keys: Vec<&String> = state["dir_gates"].as_object().unwrap().keys().collect();
    assert_eq!(keys, vec![&bad]);
    assert_eq!(state["denials_by_class"], json!({ "code": 1 }));
    assert_eq!(state["credited_by_class"], json!({ "test": 2 }));
    assert_eq!(state["sibling_allows"], 1);
    fx.gate.write_state(&json!({ "checked": [], "last_active": now_ms(), "dir_gates": "garbage", "denials_by_class": null, "sibling_allows": -1 }));
    assert_denied_no_sibling(&fx.pw("src/bad3/one.js", None), "garbage dir_gates");
    assert_eq!(fx.state()["sibling_allows"], 0);
}

/// dir_gates is capped at 50 with the oldest evicted.
#[test]
fn sibling_dir_gates_capped_at_fifty() {
    let fx = Fx::project();
    let now = now_ms();
    let mut gates = serde_json::Map::new();
    for i in 0..50 {
        gates.insert(
            dir_gate_key(&format!("/cap/d{i}")),
            json!({ "turn": null, "at": now - 100_000 + i, "first": format!("/cap/d{i}/f.js"), "ordinal": i + 1 }),
        );
    }
    fx.gate
        .write_state(&json!({ "checked": [], "last_active": now, "dir_gates": gates }));
    assert_denied_no_sibling(&fx.pw("src/cap/one.js", None), "new gate");
    let state = fx.state();
    let g = state["dir_gates"].as_object().unwrap();
    assert_eq!(g.len(), 50, "capped at 50");
    assert!(
        g.contains_key(&dir_gate_key(&fx.abs("src/cap"))),
        "newest kept"
    );
    assert!(!g.contains_key(&dir_gate_key("/cap/d0")), "oldest evicted");
    assert!(
        g.contains_key(&dir_gate_key("/cap/d1")),
        "second-oldest kept"
    );
}

/// The dir_gate first path is stored sanitized.
#[test]
fn sibling_first_path_sanitized() {
    let fx = Fx::project();
    assert_denied_no_sibling(&fx.pw("src/san/evil\u{202e}name\u{200b}.js", None), "deny");
    let gate = fx.state()["dir_gates"][dir_gate_key(&fx.abs("src/san"))].clone();
    let first = gate["first"].as_str().unwrap_or_default();
    assert!(
        gate.is_object() && !first.contains('\u{202e}') && !first.contains('\u{200b}'),
        "{gate}"
    );
    let out = fx.pw("src/san/ok.js", None);
    assert_sibling(&out, "sibling");
    assert!(!out.context.contains('\u{202e}'));
}

/// A sibling state save failure allows with a state warning and no output.
#[test]
fn sibling_state_save_failure_allows_with_warning() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fx::project();
    assert_denied_no_sibling(&fx.pw("src/sf/one.js", None), "deny");
    let dir = fx.gate.state_dir();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let run = fx.hook(
        &fx.payload(
            "Write",
            json!({ "file_path": fx.abs("src/sf/two.js"), "content": "x" }),
            None,
        ),
        &[],
    );
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        run.stdout.trim().is_empty(),
        "no deny and no sibling note: {}",
        run.stdout
    );
    assert!(
        run.stderr.contains("could not be persisted"),
        "{}",
        run.stderr
    );
}

/// A clipped window keeps the promptId turn id, so a sibling gate from earlier in the turn still matches.
#[test]
fn sibling_prompt_id_survives_clipped_window() {
    let fx = Fx::project();
    let pid = "prompt-heavy";
    let human = fx.human_with("scaffold", json!({ "promptId": pid }));
    let early = fx.transcript(vec![human.clone()]);
    assert_denied_no_sibling(
        &fx.pw("src/heavy/one.js", Some(&early)),
        "first file, boundary in window",
    );
    assert_eq!(
        fx.state()["dir_gates"][dir_gate_key(&fx.abs("src/heavy"))]["turn"],
        json!(pid),
        "gate recorded under the promptId"
    );
    let mut records = vec![human];
    records.extend(filler(&fx, "pid").into_iter().map(|mut r| {
        if r["type"] == "user" {
            r["promptId"] = json!(pid);
        }
        r
    }));
    let late = fx.transcript(records);
    assert!(
        std::fs::metadata(&late).unwrap().len() > 300 * 1024,
        "boundary scrolled out of the tail"
    );
    assert_sibling(
        &fx.pw("src/heavy/two.js", Some(&late)),
        "sibling after the boundary left the window",
    );
    let next = fx.transcript(vec![
        fx.human_with("next", json!({ "promptId": "prompt-next" }))
    ]);
    assert_denied_no_sibling(
        &fx.pw("src/heavy/three.js", Some(&next)),
        "next prompt is a new turn",
    );
}

/// A new human turn uses its own promptId even when a late tool_result carries the previous one.
#[test]
fn sibling_late_tool_result_keeps_new_prompt_id() {
    let fx = Fx::project();
    let one = fx.human_with("turn one", json!({ "promptId": "P1" }));
    let t1 = fx.transcript(vec![one.clone()]);
    assert_denied_no_sibling(&fx.pw("src/late-result/aaa1.py", Some(&t1)), "turn P1");
    let mut late = fx.tool_result("toolu_n3late", false);
    late["promptId"] = json!("P1");
    let t2 = fx.transcript(vec![
        one,
        fx.human_with("turn two", json!({ "promptId": "P2" })),
        fx.tool_use("toolu_n3late", "Bash", json!({ "command": "true" })),
        late,
    ]);
    assert_denied_no_sibling(
        &fx.pw("src/late-result/aaa2.py", Some(&t2)),
        "turn P2 with a late P1 tool_result",
    );
    assert_sibling(
        &fx.pw("src/late-result/aaa3.py", Some(&t2)),
        "sibling within turn P2",
    );
    assert_eq!(
        fx.state()["dir_gates"][dir_gate_key(&fx.abs("src/late-result"))]["turn"],
        "P2",
        "gate recorded under the boundary promptId"
    );
}

/// A transcript that yields no turn id never falls back to the no-turn 120 s rule.
#[test]
fn sibling_null_scan_never_uses_no_turn_rule() {
    let fx = Fx::project();
    let as_dir = fx.tdir.path().join("transcript-dir");
    std::fs::create_dir_all(&as_dir).unwrap();
    assert_denied_no_sibling(
        &fx.pw("src/null-scan/one.js", Some(&as_dir)),
        "transcript path is a directory",
    );
    assert_denied_no_sibling(
        &fx.pw("src/null-scan/two.js", Some(&as_dir)),
        "no collapse with a null scan",
    );
    let no_boundary = fx.transcript(vec![
        fx.tool_use("toolu_n4x", "Bash", json!({ "command": "true" })),
        fx.tool_result("toolu_n4x", false),
    ]);
    assert_denied_no_sibling(
        &fx.pw("src/no-boundary/one.js", Some(&no_boundary)),
        "whole file without a boundary",
    );
    assert_denied_no_sibling(
        &fx.pw("src/no-boundary/two.js", Some(&no_boundary)),
        "no collapse without a turn id",
    );
    let missing = fx.tdir.path().join("missing-transcript.jsonl");
    assert_denied_no_sibling(
        &fx.pw("src/missing-transcript/one.js", Some(&missing)),
        "missing transcript file",
    );
    assert_denied_no_sibling(
        &fx.pw("src/missing-transcript/two.js", Some(&missing)),
        "no collapse with a missing transcript",
    );
    let malformed = fx.tdir.path().join("malformed-transcript.jsonl");
    let body = [
        fx.human_with("t1", json!({ "promptId": "M1" })),
        fx.human_with("t2", json!({ "promptId": "M2" })),
    ]
    .iter()
    .map(Value::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    std::fs::write(&malformed, body + "\n{\"type\":\"assistant\"}\n").unwrap();
    assert_denied_no_sibling(
        &fx.pw("src/malformed-record/one.js", Some(&malformed)),
        "malformed assistant record",
    );
    assert_sibling(
        &fx.pw("src/malformed-record/two.js", Some(&malformed)),
        "malformed record skipped: same turn M2 still collapses",
    );
    assert_eq!(
        fx.state()["dir_gates"][dir_gate_key(&fx.abs("src/malformed-record"))]["turn"],
        "M2"
    );
}
