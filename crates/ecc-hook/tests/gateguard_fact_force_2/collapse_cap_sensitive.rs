use std::cell::Cell;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::support::gateguard::*;
use crate::support::Run;

const SENS_LINE: &str =
    "Sensitive target: prior-search credit, sibling collapse, and the denial cap do not apply.";
const LINKED_LINE: &str =
    "Hard-linked target: prior-search credit, sibling collapse, and the denial cap do not apply.";
const CAP_ENV: &str = "GATEGUARD_FACT_FORCE_MAX_DENIALS";
const CREDIT_NOTE: &str = "Prior search seen in this turn";
const SIBLING_NOTE: &str = "[Fact-Forcing Gate] Sibling of ";
const HOUR: i64 = 60 * 60 * 1000;
const FULL_CODE_QUESTIONS: &[&str] = &[
    "List ALL files that import/require this file",
    "List the public functions/classes affected by this change",
    "If this file reads/writes data files",
    "Quote the user's current instruction verbatim",
];
const SENS_TARGETS: &[&str] = &[
    ".env",
    ".env.local",
    "config/.env.production",
    "certs/server.pem",
    "certs/server.key",
    "certs/client.p12",
    "certs/client.pfx",
    "keys/id_rsa",
    "keys/id_rsa.pub",
    "keys/id_ed25519",
    "keys/id_ecdsa",
    "keys/id_dsa",
    ".netrc",
    "home/.pgpass",
    "config/credentials.json",
    "config/secrets.yaml",
    "src/auth/login_flow.py",
    "src/authn/token_check.py",
    "src/authz/policy_rules.py",
    "src/security/hardening.py",
    "src/secrets/vault_client.py",
    "src/payment/charge_card.py",
    "src/payments/refund_flow.py",
    "src/billing/invoice_maker.py",
    "db/migrations/0001_initial.py",
    ".github/workflows/release.yml",
    "SRC/Auth/Upper_Case.py",
];

struct Out {
    run: Run,
    decision: Option<String>,
    context: String,
    reason: String,
}

fn out_of(run: Run) -> Out {
    let hso = parse_output(&run.stdout)
        .map(|v| v["hookSpecificOutput"].clone())
        .unwrap_or(Value::Null);
    let decision = hso["permissionDecision"].as_str().map(str::to_string);
    assert_ne!(
        decision.as_deref(),
        Some("allow"),
        "no output carries permissionDecision allow: {}",
        run.stdout
    );
    Out {
        context: hso["additionalContext"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        reason: hso["permissionDecisionReason"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        decision,
        run,
    }
}

struct Tx {
    path: String,
    pending: Option<String>,
}

struct Proj {
    gate: Gate,
    root: PathBuf,
    seq: Cell<u32>,
}

impl Proj {
    fn new() -> Proj {
        Proj::at(&["proj"])
    }

    fn at(parts: &[&str]) -> Proj {
        let gate = Gate::new();
        let mut root = gate.dir.path().to_path_buf();
        for part in parts {
            root = root.join(part);
        }
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(gate.dir.path().join("tx")).unwrap();
        Proj {
            gate,
            root,
            seq: Cell::new(0),
        }
    }

    fn abs(&self, rel: &str) -> String {
        format!("{}/{rel}", self.root.display())
    }

    fn root_str(&self) -> String {
        self.root.display().to_string()
    }

    fn next(&self) -> u32 {
        self.seq.set(self.seq.get() + 1);
        self.seq.get()
    }

    fn human(&self, text: &str) -> Value {
        json!({ "type": "user", "uuid": format!("uuid-{}", self.next()), "message": { "role": "user", "content": text } })
    }

    fn search(&self, id: &str, name: &str, input: Value) -> Vec<Value> {
        vec![
            json!({
                "type": "assistant",
                "uuid": format!("uuid-{}", self.next()),
                "message": { "id": format!("msg_{id}"), "role": "assistant", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] }
            }),
            json!({
                "type": "user",
                "uuid": format!("uuid-{}", self.next()),
                "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": false, "content": "ok" }] }
            }),
        ]
    }

    fn transcript(&self, records: Vec<Value>) -> Tx {
        let n = self.next();
        let file = self.gate.dir.path().join("tx").join(format!("t-{n}.jsonl"));
        let id = format!("toolu_pending_{n}");
        let mut all = records;
        all.push(json!({
            "type": "assistant",
            "uuid": format!("uuid-{}", self.next()),
            "message": { "id": format!("msg_pending_{n}"), "role": "assistant", "content": [{ "type": "tool_use", "id": id, "name": "Edit", "input": {} }] }
        }));
        let lines: Vec<String> = all.iter().map(Value::to_string).collect();
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        Tx {
            path: file.display().to_string(),
            pending: Some(id),
        }
    }

    fn turn(&self, text: &str) -> Tx {
        let human = self.human(text);
        self.transcript(vec![human])
    }

    fn run(&self, tool: &str, input: Value, tx: Option<&Tx>, env: &[(&str, &str)]) -> Out {
        let mut payload = json!({ "tool_name": tool, "tool_input": input, "cwd": self.root_str() });
        if let Some(tx) = tx {
            payload["transcript_path"] = json!(tx.path);
            if let Some(id) = &tx.pending {
                payload["tool_use_id"] = json!(id);
            }
        }
        let root = self.root_str();
        let mut vars: Vec<(&str, &str)> = vec![
            ("CLAUDE_PROJECT_DIR", &root),
            ("CLAUDE_TRANSCRIPT_PATH", ""),
        ];
        vars.extend_from_slice(env);
        out_of(self.gate.edit(&payload, &vars))
    }

    fn write(&self, rel: &str, tx: Option<&Tx>) -> Out {
        self.write_env(rel, tx, &[])
    }

    fn write_env(&self, rel: &str, tx: Option<&Tx>, env: &[(&str, &str)]) -> Out {
        self.run(
            "Write",
            json!({ "file_path": self.abs(rel), "content": "x" }),
            tx,
            env,
        )
    }

    fn edit(&self, rel: &str, tx: Option<&Tx>) -> Out {
        self.edit_env(rel, tx, &[])
    }

    fn edit_env(&self, rel: &str, tx: Option<&Tx>, env: &[(&str, &str)]) -> Out {
        self.run(
            "Edit",
            json!({ "file_path": self.abs(rel), "old_string": "a", "new_string": "b" }),
            tx,
            env,
        )
    }

    fn multi(
        &self,
        rels: &[&str],
        old: &str,
        new: &str,
        tx: Option<&Tx>,
        env: &[(&str, &str)],
    ) -> Out {
        let edits: Vec<Value> = rels
            .iter()
            .map(|r| json!({ "file_path": self.abs(r), "old_string": old, "new_string": new }))
            .collect();
        self.run("MultiEdit", json!({ "edits": edits }), tx, env)
    }

    fn state(&self) -> Value {
        std::fs::read_to_string(self.gate.state_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({}))
    }

    fn clear(&self) {
        let _ = std::fs::remove_dir_all(self.gate.state_dir());
        std::fs::create_dir_all(self.gate.state_dir()).unwrap();
    }

    fn gate_key(&self, cls: &str, rel_dir: &str) -> String {
        format!("{cls}\u{0}{}", self.abs(rel_dir))
    }

    fn gate_keys(&self) -> Vec<String> {
        self.state()["dir_gates"]
            .as_object()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }

    fn mkdir(&self, rel: &str) {
        std::fs::create_dir_all(self.abs(rel)).unwrap();
    }

    fn file(&self, rel: &str, content: &str) {
        let path = PathBuf::from(self.abs(rel));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn symlink(&self, target: &str, link: &str) {
        std::os::unix::fs::symlink(self.abs(target), self.abs(link)).unwrap();
    }
}

fn assert_class_denied(out: &Out, label: &str) {
    assert_eq!(
        out.decision.as_deref(),
        Some("deny"),
        "{label}: expected deny, got {}",
        out.run.stdout
    );
    assert!(
        !out.context.contains("Sibling of"),
        "{label}: no sibling note"
    );
}

fn assert_sibling(out: &Out, label: &str) {
    assert_ne!(
        out.decision.as_deref(),
        Some("deny"),
        "{label}: must not deny ({})",
        out.run.stdout
    );
    assert!(
        out.context.contains(SIBLING_NOTE),
        "{label}: sibling note expected, got {}",
        out.run.stdout
    );
}

fn assert_credited(out: &Out, label: &str) {
    assert_ne!(
        out.decision.as_deref(),
        Some("deny"),
        "{label}: must not deny"
    );
    assert!(
        out.context.contains(CREDIT_NOTE),
        "{label}: credit note expected, got {}",
        out.run.stdout
    );
}

fn assert_sens_denied(out: &Out, label: &str) {
    assert_eq!(
        out.decision.as_deref(),
        Some("deny"),
        "{label}: expected deny, got {}",
        out.run.stdout
    );
    assert!(out.context.is_empty(), "{label}: no credit/sibling note");
    assert!(
        out.reason.contains(SENS_LINE),
        "{label}: sensitive line expected: {}",
        out.reason
    );
}

fn assert_linked_denied(out: &Out, label: &str) {
    assert_eq!(
        out.decision.as_deref(),
        Some("deny"),
        "{label}: expected deny, got {}",
        out.run.stdout
    );
    assert!(
        out.context.is_empty(),
        "{label}: no credit, trivial or sibling note"
    );
    assert!(
        out.reason.contains(LINKED_LINE),
        "{label}: hard-link line expected: {}",
        out.reason
    );
    assert!(
        !out.reason.contains(SENS_LINE),
        "{label}: no sensitive wording"
    );
}

fn assert_pass_through(out: &Out, tool: &str, label: &str) {
    let output = parse_output(&out.run.stdout).unwrap_or_else(|| panic!("{label}: valid JSON"));
    assert!(
        output["hookSpecificOutput"].is_null(),
        "{label}: pass-through expected, got {}",
        out.run.stdout
    );
    assert_eq!(
        output["tool_name"], tool,
        "{label}: pass-through preserves input"
    );
}

fn class_proj() -> Proj {
    Proj::at(&["tests", "proj"])
}

/// A code denial does not collapse other classes in the same directory.
#[test]
fn a_code_denial_does_not_collapse_other_classes_in_the_same_dir() {
    let p = class_proj();
    let t = p.turn("scaffold it");
    assert_class_denied(&p.write("src/newmod.py", Some(&t)), "code first");
    assert_class_denied(
        &p.write("src/.env.production", Some(&t)),
        "config sibling of code",
    );
    assert_class_denied(
        &p.write("src/newmod.test.py", Some(&t)),
        "test sibling of code",
    );
    assert_class_denied(&p.write("src/README.md", Some(&t)), "prose sibling of code");
    assert_class_denied(
        &p.write("src/settings.yaml", Some(&t)),
        "config sibling of code",
    );
    assert_class_denied(&p.write("src/.env.local", Some(&t)), ".env sibling of code");
    assert_sibling(
        &p.write("src/other.py", Some(&t)),
        "code sibling of code still collapses",
    );
    assert_sibling(
        &p.write("src/other.test.py", Some(&t)),
        "test sibling of test collapses",
    );
    assert_sibling(
        &p.write("src/CHANGES.md", Some(&t)),
        "prose sibling of prose collapses",
    );
}

/// Harness, instruction and config paths never collapse.
#[test]
fn harness_instruction_and_config_paths_never_collapse() {
    let p = class_proj();
    let t = p.turn("scaffold it");
    let t = Some(&t);
    assert_class_denied(&p.write(".github/notes.md", t), ".github prose");
    assert_class_denied(
        &p.write(".github/more.md", t),
        ".github prose never collapses",
    );
    let instruction = p.write(".github/copilot-instructions.md", t);
    assert_class_denied(&instruction, "copilot-instructions");
    assert!(
        instruction.reason.contains("harness/loader"),
        "copilot-instructions.md is instruction class"
    );
    for (rel, label) in [
        ("READMEX.md", "root prose"),
        ("AGENT.md", "AGENT.md"),
        (".cursorrules", ".cursorrules"),
        (".windsurfrules", ".windsurfrules"),
        (".mcp.json", ".mcp.json"),
    ] {
        assert_class_denied(&p.write(rel, t), label);
    }
    assert_sibling(
        &p.write("NOTES.md", t),
        "ordinary prose sibling at root still collapses",
    );
    for (rel, label) in [
        (".claude/hooks/a.sh", ".claude/hooks"),
        (".claude/hooks/evil.sh", ".claude/hooks sibling"),
        (".husky/pre-commit", ".husky"),
        (".husky/pre-push", ".husky sibling"),
        ("config/app.yaml", "config"),
        ("config/db.yaml", "config sibling"),
        ("lib/.hidden.js", "dotfile"),
        ("lib/.other.js", "dotfile sibling"),
    ] {
        assert_class_denied(&p.write(rel, t), label);
    }
    for key in p.gate_keys() {
        let bad = [".github", ".claude", ".husky"]
            .iter()
            .any(|s| key.contains(s))
            || key.starts_with("config")
            || key.starts_with("instruction");
        assert!(!bad, "no gate recorded for {key:?}");
    }
}

/// Classification uses the project-relative path, past an ancestor tests/ dir and inside worktrees.
#[test]
fn classification_uses_the_project_relative_path() {
    let p = class_proj();
    let t = p.turn("scaffold it");
    let t = Some(&t);
    let code = p.write("src/a.py", t);
    assert_class_denied(&code, "code");
    assert!(
        code.reason
            .contains("Name the file(s) and line(s) that will call this new file"),
        "code questions"
    );
    let state = p.state();
    assert_eq!(
        state["denials_by_class"],
        json!({ "code": 1 }),
        "counter uses the same class as the questions"
    );
    assert!(
        state["dir_gates"][p.gate_key("code", "src")].is_object(),
        "gate key uses the same class: {:?}",
        p.gate_keys()
    );
    assert!(
        p.edit("lib/b.py", t)
            .reason
            .contains("List the call sites in this file or its module"),
        "Edit code questions"
    );
    p.file(
        ".claude/worktrees/feat-x/.git",
        "gitdir: ../../../.git/worktrees/feat-x\n",
    );
    let wt = p.write(".claude/worktrees/feat-x/docs/guide.md", t);
    assert_class_denied(&wt, "worktree prose");
    assert!(
        wt.reason.contains("supersedes or duplicates"),
        "worktree .md is prose: {}",
        wt.reason
    );
    assert_sibling(
        &p.write(".claude/worktrees/feat-x/docs/guide2.md", t),
        "worktree prose sibling",
    );
    let hook = p.write(".claude/worktrees/feat-x/.claude/hooks/x.md", t);
    assert_class_denied(&hook, "worktree harness");
    assert!(
        hook.reason.contains("which harness loads this file"),
        "worktree .claude/hooks/*.md is instruction: {}",
        hook.reason
    );
    assert_class_denied(
        &p.write(".claude/worktrees/feat-x/.claude/hooks/y.md", t),
        "worktree harness sibling",
    );
}

/// The sibling note wording is exact and the gate key is class-prefixed.
#[test]
fn sibling_note_wording_and_class_prefixed_gate_key() {
    let p = class_proj();
    let t = p.turn("scaffold it");
    assert_class_denied(&p.write("src/w/one.js", Some(&t)), "first");
    let out = p.write("src/w/two.js", Some(&t));
    assert_sibling(&out, "sibling");
    assert_eq!(
        out.context,
        format!(
            "[Fact-Forcing Gate] Sibling of {} (gated earlier at denial #1 this session); proceeding without a repeat denial.",
            p.abs("src/w/one.js")
        )
    );
    assert_eq!(p.gate_keys(), vec![p.gate_key("code", "src/w")]);
}

/// A future `at` or a zero ordinal is never honored.
#[test]
fn a_future_at_or_a_zero_ordinal_is_never_honored() {
    let p = class_proj();
    let now = now_ms();
    let gate = |at: i64, ordinal: i64, turn: Value| json!({ "turn": turn, "at": at, "first": "/forged.js", "ordinal": ordinal });
    let mut gates = serde_json::Map::new();
    gates.insert(
        p.gate_key("code", "src/fut"),
        gate(now + HOUR, 1, Value::Null),
    );
    gates.insert(
        p.gate_key("code", "src/zero"),
        gate(now - 1000, 0, Value::Null),
    );
    gates.insert(
        p.gate_key("code", "src/ok"),
        gate(now - 1000, 1, Value::Null),
    );
    p.gate
        .write_state(&json!({ "checked": [], "last_active": now, "dir_gates": gates }));
    assert_class_denied(&p.write("src/fut/a.js", None), "future at (no turn)");
    assert_class_denied(&p.write("src/zero/a.js", None), "ordinal 0");
    assert_sibling(
        &p.write("src/ok/a.js", None),
        "control: valid gate still matches",
    );
    let human = p.human("x");
    let uuid = human["uuid"].clone();
    let t = p.transcript(vec![human]);
    let mut gates = serde_json::Map::new();
    gates.insert(p.gate_key("code", "src/futt"), gate(now + HOUR, 1, uuid));
    p.gate
        .write_state(&json!({ "checked": [], "last_active": now, "dir_gates": gates }));
    assert_class_denied(&p.write("src/futt/a.js", Some(&t)), "future at (same turn)");
}

/// Old-shape dir_gates keys without a class prefix are ignored and dropped.
#[test]
fn old_shape_dir_gates_keys_are_ignored_and_dropped() {
    let p = class_proj();
    let now = now_ms();
    let mut gates = serde_json::Map::new();
    gates.insert(
        p.abs("src/legacy"),
        json!({ "turn": null, "at": now - 1000, "first": "forged", "ordinal": 1 }),
    );
    p.gate
        .write_state(&json!({ "checked": [], "last_active": now, "dir_gates": gates }));
    assert_class_denied(&p.write("src/legacy/a.js", None), "old-shape gate ignored");
    assert_eq!(
        p.gate_keys(),
        vec![p.gate_key("code", "src/legacy")],
        "old-shape key dropped, new key recorded"
    );
    let mut gates = serde_json::Map::new();
    gates.insert(
        format!("bogus\u{0}{}", p.abs("src/b")),
        json!({ "turn": null, "at": now - 1000, "first": "x", "ordinal": 1 }),
    );
    p.gate
        .write_state(&json!({ "checked": [], "last_active": now, "dir_gates": gates }));
    assert_class_denied(&p.write("src/b/a.js", None), "unknown class prefix ignored");
}

/// Prototype keys in state are rejected and never pollute.
#[test]
fn prototype_keys_in_state_are_rejected_and_never_pollute() {
    let p = class_proj();
    let now = now_ms();
    let legacy = p.gate_key("code", "src/pp");
    let raw = format!(
        "{{\"checked\":[],\"last_active\":{now},\"dir_gates\":{{\"__proto__\":{{\"turn\":null,\"at\":1,\"first\":\"x\",\"ordinal\":1}},\"constructor\":{{\"turn\":null,\"at\":{a},\"first\":\"x\",\"ordinal\":1}},\"prototype\":{{\"turn\":null,\"at\":{a},\"first\":\"x\",\"ordinal\":1}},{legacy}:{{\"turn\":null,\"at\":{a},\"first\":\"forged\",\"ordinal\":\"NaN\"}}}},\"denials_by_class\":{{\"__proto__\":{{\"polluted\":1}},\"constructor\":5,\"prototype\":4,\"code\":7}},\"credited_by_class\":{{\"constructor\":2}},\"sibling_allows\":0}}",
        a = now - 1000,
        legacy = Value::String(legacy),
    );
    std::fs::write(p.gate.state_file(), raw).unwrap();
    assert_class_denied(
        &p.write("src/pp/a.js", None),
        "NaN ordinal gate not honored",
    );
    let state = p.state();
    for field in ["dir_gates", "denials_by_class", "credited_by_class"] {
        for bad in ["__proto__", "constructor", "prototype"] {
            assert!(state[field].get(bad).is_none(), "{field} drops {bad}");
        }
    }
    assert_eq!(
        state["denials_by_class"]["code"], 8,
        "code counter incremented from 7"
    );
    assert_eq!(state["credited_by_class"], json!({}));
}

/// Second writes into dot-directories are denied and open no dir gate.
#[test]
fn second_writes_into_dot_directories_are_denied() {
    let p = class_proj();
    let t = p.turn("scaffold it");
    for (a, b) in [
        (".devcontainer/a.sh", ".devcontainer/post-create.sh"),
        (".githooks/a", ".githooks/pre-commit"),
        (".kiro/steering/a.md", ".kiro/steering/b.md"),
        (".clinerules/a.md", ".clinerules/b.md"),
        (".idea/a.xml", ".idea/run.xml"),
        (".continue/prompts/a.prompt", ".continue/prompts/b.prompt"),
    ] {
        assert_class_denied(&p.write(a, Some(&t)), &format!("{a} first"));
        assert_class_denied(&p.write(b, Some(&t)), &format!("{b} second"));
    }
    assert!(
        p.gate_keys().is_empty(),
        "no dir gate recorded for any dot-directory"
    );
}

/// A symlinked directory is screened and keyed by its real location.
#[test]
fn a_symlinked_directory_is_screened_and_keyed_by_its_real_location() {
    let p = class_proj();
    let t = p.turn("scaffold it");
    let t = Some(&t);
    p.mkdir(".claude/hooks");
    p.mkdir("src/realdir");
    p.symlink(".claude/hooks", "src/tools");
    p.symlink("src/realdir", "src/aliasdir");
    assert_class_denied(
        &p.write("src/tools/a.sh", t),
        "first write through the symlink",
    );
    assert_class_denied(
        &p.write("src/tools/evil.sh", t),
        "second write lands in .claude/hooks",
    );
    assert_class_denied(&p.write("src/realdir/one.js", t), "real dir first");
    assert_sibling(
        &p.write("src/aliasdir/two.js", t),
        "alias of the same real dir shares its gate",
    );
    assert_eq!(
        p.gate_keys(),
        vec![p.gate_key("code", "src/realdir")],
        "gate keyed by the real directory"
    );
}

/// A .claude/worktrees/<name>/ prefix without a .git is not stripped.
#[test]
fn a_worktrees_prefix_without_a_git_file_is_not_stripped() {
    let p = class_proj();
    let t = p.turn("scaffold it");
    let t = Some(&t);
    p.mkdir(".claude/worktrees/fake/src");
    assert_class_denied(
        &p.write(".claude/worktrees/fake/src/a.py", t),
        "fake worktree first",
    );
    assert_class_denied(
        &p.write(".claude/worktrees/fake/src/b.py", t),
        "fake worktree sibling",
    );
    assert_class_denied(
        &p.write(".claude/worktrees/fake/a.sh", t),
        "fake worktree root first",
    );
    assert_class_denied(
        &p.write(".claude/worktrees/fake/statusline.sh", t),
        "fake worktree root sibling",
    );
    let md = p.write(".claude/worktrees/fake/docs/g.md", t);
    assert_class_denied(&md, "fake worktree .md");
    assert!(
        md.reason.contains("which harness loads this file") || md.reason.contains("harness/loader"),
        "stays instruction: {}",
        md.reason
    );
}

fn cap_warning(value: &str) -> String {
    format!(
        "[Fact-Forcing Gate] ignoring malformed {CAP_ENV}={value}; the denial cap is not active."
    )
}

fn cap_lines(run: &Run) -> Vec<String> {
    run.stderr
        .lines()
        .filter(|l| l.contains(CAP_ENV))
        .map(str::to_string)
        .collect()
}

fn cap_edit(p: &Proj, rel: &str, cap: Option<&str>) -> Out {
    let env: Vec<(&str, &str)> = cap.map(|c| vec![(CAP_ENV, c)]).unwrap_or_default();
    p.run("Edit", json!({ "file_path": p.abs(rel) }), None, &env)
}

/// A malformed cap warns once with the sanitized value and leaves the gate uncapped.
#[test]
fn malformed_cap_warns_once_and_leaves_the_gate_uncapped() {
    for malformed in [
        "3.9",
        "+3",
        "abc",
        "-1",
        "3oops",
        "0x3",
        " 3 oops",
        "99999999999999999999",
    ] {
        let p = Proj::new();
        p.gate.write_state(
            &json!({ "checked": [], "last_active": now_ms(), "fact_force_denials": 9 }),
        );
        let first = cap_edit(&p, "src/cap-malformed-a.py", Some(malformed));
        let second = cap_edit(&p, "src/cap-malformed-b.py", Some(malformed));
        assert_eq!(
            first.decision.as_deref(),
            Some("deny"),
            "{malformed}: uncapped: first denied"
        );
        assert_eq!(
            second.decision.as_deref(),
            Some("deny"),
            "{malformed}: uncapped: second denied"
        );
        assert_eq!(
            cap_lines(&first.run),
            vec![cap_warning(malformed.trim())],
            "exactly one warning with the sanitized value"
        );
        assert!(
            p.state()["cap_allows"].as_i64().unwrap_or(0) == 0,
            "{malformed}: no cap allow recorded"
        );
    }
}

/// A different malformed cap warns again; valid, empty and unset values never warn.
#[test]
fn malformed_caps_warn_and_valid_empty_unset_values_never_warn() {
    let p = Proj::new();
    assert_eq!(
        cap_lines(&cap_edit(&p, "src/cap-warn-1.py", Some("abc")).run),
        vec![cap_warning("abc")]
    );
    assert_eq!(
        cap_lines(&cap_edit(&p, "src/cap-warn-2.py", Some("xyz")).run),
        vec![cap_warning("xyz")]
    );
    assert!(cap_lines(&cap_edit(&p, "src/cap-warn-4.py", Some("50")).run).is_empty());
    assert!(cap_lines(&cap_edit(&p, "src/cap-warn-5.py", Some("")).run).is_empty());
    assert!(cap_lines(&cap_edit(&p, "src/cap-warn-6.py", None).run).is_empty());
}

/// The cap warning value is sanitized and bounded.
#[test]
fn the_warning_value_is_sanitized_and_bounded() {
    let p = Proj::new();
    let value = format!("3\u{202e}\u{200b}{}x", "9".repeat(200));
    let lines = cap_lines(&cap_edit(&p, "src/cap-warn-sanitize.py", Some(&value)).run);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        !lines[0].contains('\u{202e}') && !lines[0].contains('\u{200b}'),
        "no invisible characters"
    );
    assert!(
        lines[0].chars().count() < 200,
        "bounded: {}",
        lines[0].chars().count()
    );
}

/// A malformed cap warns on stderr from the spawned hook and stdout still denies.
#[test]
fn a_malformed_cap_warns_from_the_spawned_hook_and_stdout_still_denies() {
    let p = Proj::new();
    let out = cap_edit(&p, "src/cap-spawn.py", Some("abc"));
    assert_eq!(out.decision.as_deref(), Some("deny"));
    assert!(
        out.run.stderr.contains(&cap_warning("abc")),
        "{}",
        out.run.stderr
    );
}

/// Surrounding whitespace in the cap is trimmed without a warning.
#[test]
fn surrounding_whitespace_is_trimmed() {
    let p = Proj::new();
    p.gate
        .write_state(&json!({ "checked": [], "last_active": now_ms(), "fact_force_denials": 2 }));
    let out = cap_edit(&p, "src/cap-trim.py", Some(" 2 "));
    assert_pass_through(&out, "Edit", "trimmed cap");
    assert!(!out.run.stderr.contains(CAP_ENV), "{}", out.run.stderr);
}

/// A cap pass marks the target checked, counts cap_allows and never counts a denial.
#[test]
fn a_cap_pass_marks_checked_counts_cap_allows_never_a_denial() {
    let p = Proj::new();
    p.gate
        .write_state(&json!({ "checked": [], "last_active": now_ms(), "fact_force_denials": 2 }));
    let a = p.abs("src/cap-counted-a.py");
    assert_pass_through(
        &cap_edit(&p, "src/cap-counted-a.py", Some("2")),
        "Edit",
        "first past cap",
    );
    let state = p.state();
    assert_eq!(state["cap_allows"], 1, "cap_allows counted");
    assert_eq!(state["fact_force_denials"], 2, "denials unchanged");
    assert!(
        state["checked"].as_array().unwrap().contains(&json!(a)),
        "cap-passed target marked checked"
    );
    assert_pass_through(
        &cap_edit(&p, "src/cap-counted-a.py", Some("2")),
        "Edit",
        "retry",
    );
    assert_eq!(
        p.state()["cap_allows"],
        1,
        "a retry of a checked target is not recounted"
    );
    assert_pass_through(
        &p.write_env("src/cap-counted-b.py", None, &[(CAP_ENV, "2")]),
        "Write",
        "second",
    );
    let state = p.state();
    assert_eq!(state["cap_allows"], 2);
    assert_eq!(state["fact_force_denials"], 2);
}

/// cap_allows loads from old or malformed state and survives later writes.
#[test]
fn cap_allows_loads_from_old_or_malformed_state_and_survives_later_writes() {
    let p = Proj::new();
    p.gate.write_state(&json!({ "checked": [], "last_active": now_ms(), "fact_force_denials": 1, "cap_allows": "garbage" }));
    cap_edit(&p, "src/cap-old-a.py", Some("1"));
    assert_eq!(
        p.state()["cap_allows"],
        1,
        "malformed counter treated as zero"
    );
    let mut state = p.state();
    state["cap_allows"] = json!(7);
    p.gate.write_state(&state);
    cap_edit(&p, "src/cap-old-b.py", Some("1"));
    assert_eq!(p.state()["cap_allows"], 8, "increments the persisted count");
    cap_edit(&p, "src/cap-old-c.py", None);
    assert_eq!(
        p.state()["cap_allows"],
        8,
        "kept across an unrelated state write"
    );
}

/// Cap 0 passes the first new path without a denial.
#[test]
fn cap_0_passes_the_first_new_path_without_a_denial() {
    let p = Proj::new();
    assert_pass_through(&cap_edit(&p, "src/cap-zero.py", Some("0")), "Edit", "cap 0");
    let state = p.state();
    assert!(
        state["fact_force_denials"].as_i64().unwrap_or(0) == 0,
        "no denial counted"
    );
    assert_eq!(state["cap_allows"], 1);
}

/// Credit and sibling allows run before the cap and do not consume it.
#[test]
fn credit_and_sibling_allows_run_before_the_cap_and_do_not_consume_it() {
    let p = Proj::new();
    let root = p.root_str();
    let mut records = vec![p.human("build the gadget and fix the widget factory")];
    records.extend(p.search(
        "toolu_cap_g1",
        "Grep",
        json!({ "pattern": "widget_factory", "path": root }),
    ));
    records.extend(p.search(
        "toolu_cap_g2",
        "Grep",
        json!({ "pattern": "gadget_maker", "path": root }),
    ));
    let t = p.transcript(records);
    let cap = [(CAP_ENV, "1")];
    let credited = p.edit_env("src/widget_factory.py", Some(&t), &cap);
    assert!(
        credited.context.contains(CREDIT_NOTE),
        "{}",
        credited.run.stdout
    );
    assert!(
        p.state()["fact_force_denials"].as_i64().unwrap_or(0) == 0,
        "credit consumes no denial"
    );
    let first = p.write_env("src/capgen/g0.js", Some(&t), &cap);
    assert_eq!(
        first.decision.as_deref(),
        Some("deny"),
        "the one denial the cap allows"
    );
    let sibling = p.write_env("src/capgen/g1.js", Some(&t), &cap);
    assert!(
        sibling.context.contains(SIBLING_NOTE),
        "sibling note, not a cap pass: {}",
        sibling.run.stdout
    );
    let after = p.edit_env("src/gadget_maker.py", Some(&t), &cap);
    assert!(
        after.context.contains(CREDIT_NOTE),
        "credit still wins once the cap is reached"
    );
    let state = p.state();
    assert_eq!(state["fact_force_denials"], 1);
    assert_eq!(state["sibling_allows"], 1);
    assert_eq!(state["fact_force_credited"], 2);
    assert!(
        state["cap_allows"].as_i64().unwrap_or(0) == 0,
        "no cap pass yet"
    );
    let capped = p.edit_env("src/unrelated_module.py", Some(&t), &cap);
    assert_pass_through(&capped, "Edit", "uncredited target past the cap");
    let state = p.state();
    assert_eq!(state["cap_allows"], 1);
    assert_eq!(state["fact_force_denials"], 1);
}

/// MultiEdit past the cap passes every entry and counts each.
#[test]
fn multiedit_past_the_cap_passes_every_entry_and_counts_each() {
    let p = Proj::new();
    p.gate
        .write_state(&json!({ "checked": [], "last_active": now_ms(), "fact_force_denials": 1 }));
    let files = [
        "src/cap-multi-a.py",
        "src/cap-multi-b.py",
        "src/cap-multi-c.py",
    ];
    let out = p.multi(&files, "a", "b", None, &[(CAP_ENV, "1")]);
    assert_pass_through(&out, "MultiEdit", "MultiEdit past cap");
    let state = p.state();
    assert_eq!(state["cap_allows"], 3);
    assert_eq!(state["fact_force_denials"], 1);
    for f in files {
        assert!(
            state["checked"]
                .as_array()
                .unwrap()
                .contains(&json!(p.abs(f))),
            "{f} checked"
        );
    }
}

/// Destructive and routine Bash stay gated once the cap is reached.
#[test]
fn destructive_and_routine_bash_stay_gated_once_the_cap_is_reached() {
    let p = Proj::new();
    p.gate
        .write_state(&json!({ "checked": [], "last_active": now_ms(), "fact_force_denials": 5 }));
    let root = p.root_str();
    let env = [
        ("CLAUDE_PROJECT_DIR", root.as_str()),
        ("CLAUDE_TRANSCRIPT_PATH", ""),
        (CAP_ENV, "0"),
    ];
    let destructive = out_of(p.gate.bash_cmd("rm -rf build", &env));
    assert_eq!(
        destructive.decision.as_deref(),
        Some("deny"),
        "destructive gate unchanged"
    );
    let routine = out_of(p.gate.bash_cmd("npm test", &env));
    assert_eq!(
        routine.decision.as_deref(),
        Some("deny"),
        "routine gate unchanged"
    );
    assert!(
        p.state()["cap_allows"].as_i64().unwrap_or(0) == 0,
        "Bash never counts a cap pass"
    );
}

fn sens_dir(p: &Proj, rel: &str) -> String {
    let abs = p.abs(rel);
    Path::new(&abs).parent().unwrap().display().to_string()
}

fn sens_stem(rel: &str) -> String {
    let base = rel.rsplit('/').next().unwrap();
    match base.rfind('.') {
        Some(0) | None => base.to_string(),
        Some(i) => base[..i].to_string(),
    }
}

/// Each sensitive target is denied on first Write despite a qualifying search, and the control is credited.
#[test]
fn each_sensitive_target_is_denied_on_first_write_despite_a_qualifying_search() {
    let p = Proj::new();
    for (n, rel) in SENS_TARGETS.iter().enumerate() {
        p.clear();
        let mut records = vec![p.human("update it")];
        records.extend(p.search(
            &format!("toolu_sens_ls_{n}"),
            "LS",
            json!({ "path": sens_dir(&p, rel) }),
        ));
        records.extend(p.search(
            &format!("toolu_sens_gr_{n}"),
            "Grep",
            json!({ "pattern": sens_stem(rel), "path": p.root_str() }),
        ));
        records.extend(p.search(
            &format!("toolu_sens_ctl_{n}"),
            "LS",
            json!({ "path": p.abs("src/plain") }),
        ));
        let t = p.transcript(records);
        assert_sens_denied(&p.write(rel, Some(&t)), &format!("Write {rel}"));
        let control = p.write(&format!("src/plain/ctl_{n}.py"), Some(&t));
        assert!(
            control.context.contains(CREDIT_NOTE),
            "control credited for {rel}: {}",
            control.run.stdout
        );
        let state = p.state();
        assert_eq!(state["fact_force_denials"], 1, "{rel}: the denial counts");
        assert_eq!(
            state["fact_force_credited"], 1,
            "{rel}: only the control was credited"
        );
    }
}

/// Sensitive Edit and MultiEdit targets are denied despite a stem search.
#[test]
fn sensitive_edit_and_multiedit_targets_are_denied_despite_a_stem_search() {
    let p = Proj::new();
    let mut records = vec![p.human("fix the billing")];
    records.extend(p.search(
        "toolu_sens_e1",
        "Grep",
        json!({ "pattern": "invoice_maker|login_flow|plain_helper", "path": p.root_str() }),
    ));
    let t = p.transcript(records);
    assert_sens_denied(&p.edit("src/billing/invoice_maker.py", Some(&t)), "Edit");
    let multi = p.multi(
        &["src/plain/plain_helper.py", "src/auth/login_flow.py"],
        "a",
        "b",
        Some(&t),
        &[],
    );
    assert_sens_denied(&multi, "MultiEdit sensitive entry");
    let state = p.state();
    assert_eq!(
        state["fact_force_credited"], 1,
        "the ordinary entry was credited"
    );
    assert_eq!(state["fact_force_denials"], 2);
}

/// A sensitive new file never joins a same-dir sibling gate.
#[test]
fn a_sensitive_new_file_never_joins_a_same_dir_sibling_gate() {
    let p = Proj::new();
    let t = p.turn("scaffold keys");
    assert_class_denied(&p.write("src/keys/loader.py", Some(&t)), "ordinary first");
    for rel in [
        "src/keys/server.key",
        "src/keys/server.pem",
        "src/keys/credentials.py",
        "src/keys/secrets.py",
        "src/keys/id_rsa_test_fixture.py",
    ] {
        assert_sens_denied(&p.write(rel, Some(&t)), rel);
    }
    assert_sibling(
        &p.write("src/keys/other.py", Some(&t)),
        "ordinary sibling still collapses",
    );
    assert_eq!(p.state()["sibling_allows"], 1);
}

/// A sensitive denial opens no sibling gate and sensitive dirs never collapse.
#[test]
fn a_sensitive_denial_opens_no_sibling_gate() {
    let p = Proj::new();
    let t = p.turn("scaffold auth");
    assert_sens_denied(&p.write("src/vault/api.key", Some(&t)), "sensitive first");
    assert_class_denied(
        &p.write("src/vault/client.py", Some(&t)),
        "ordinary after sensitive",
    );
    assert_sens_denied(&p.write("src/auth/a.py", Some(&t)), "auth first");
    assert_sens_denied(&p.write("src/auth/b.py", Some(&t)), "auth second");
    let gates = p.gate_keys();
    assert!(
        !gates.iter().any(|k| k.ends_with(&p.abs("src/auth"))),
        "no auth gate: {gates:?}"
    );
    assert_eq!(
        gates,
        vec![p.gate_key("code", "src/vault")],
        "only the ordinary denial opened a gate"
    );
}

/// Sensitive targets are denied after the denial cap is reached and still count.
#[test]
fn sensitive_targets_are_denied_after_the_denial_cap_is_reached() {
    let p = Proj::new();
    p.gate
        .write_state(&json!({ "checked": [], "last_active": now_ms(), "fact_force_denials": 5 }));
    let env = [(CAP_ENV, "1")];
    for (n, rel) in SENS_TARGETS.iter().enumerate() {
        let (tool, out) = if n % 2 == 1 {
            ("Edit", p.edit_env(rel, None, &env))
        } else {
            ("Write", p.write_env(rel, None, &env))
        };
        assert_sens_denied(&out, &format!("{tool} {rel} past cap"));
    }
    let multi = p.multi(
        &["src/plain/capped.py", "src/payments/capped.py"],
        "a",
        "b",
        None,
        &env,
    );
    assert_sens_denied(&multi, "MultiEdit sensitive entry past cap");
    let control = p.edit_env("src/plain/also_capped.py", None, &env);
    assert!(
        parse_output(&control.run.stdout).unwrap()["hookSpecificOutput"].is_null(),
        "ordinary target passes the cap"
    );
    let state = p.state();
    assert_eq!(
        state["fact_force_denials"],
        5 + SENS_TARGETS.len() + 1,
        "every sensitive denial counts"
    );
    assert_eq!(state["cap_allows"], 2);
}

/// The sensitive line also appears in condensed denials; ordinary denials are unchanged.
#[test]
fn the_sensitive_line_also_appears_in_condensed_denials() {
    let p = Proj::new();
    p.gate
        .write_state(&json!({ "checked": [], "last_active": now_ms(), "fact_force_denials": 9 }));
    let condensed = p.edit("src/auth/condensed.py", None);
    assert_sens_denied(&condensed, "condensed");
    assert!(
        condensed.reason.contains("(denial #10 this session)"),
        "{}",
        condensed.reason
    );
    p.clear();
    let full = p.edit("src/auth/full.py", None);
    assert_sens_denied(&full, "full");
    assert!(
        full.reason.contains(&format!(
            "{SENS_LINE}\n\nPresent the facts, then retry the same operation."
        )),
        "{}",
        full.reason
    );
    p.clear();
    let ordinary = p.edit("src/author.py", None);
    assert_eq!(ordinary.decision.as_deref(), Some("deny"));
    assert!(
        !ordinary.reason.contains("Sensitive target"),
        "segment-exact: author.py is ordinary"
    );
    for rel in ["docs/authoring.md", "lib/paymentutils.py"] {
        p.clear();
        let mut records = vec![p.human("go")];
        records.extend(p.search(
            &format!("toolu_ord_{}", rel.len()),
            "LS",
            json!({ "path": sens_dir(&p, rel) }),
        ));
        let t = p.transcript(records);
        let out = p.write(rel, Some(&t));
        assert!(
            out.context.contains(CREDIT_NOTE),
            "{rel} is ordinary and credited: {}",
            out.run.stdout
        );
    }
}

fn alias_proj() -> Proj {
    let p = Proj::new();
    p.file("symlinked/src/auth/login_flow.py", "x");
    p.file("symlinked/src/plain/plain_login.py", "x");
    p.symlink("symlinked/src/auth", "symlinked/src/tools");
    p
}

/// An Edit through a symlink into auth/ is denied despite a crediting search; the direct control is credited.
#[test]
fn an_edit_through_a_symlink_into_auth_is_denied_despite_a_crediting_search() {
    let p = alias_proj();
    let mut records = vec![p.human("fix login")];
    records.extend(p.search(
        "toolu_r1_g1",
        "Grep",
        json!({ "pattern": "login_flow|plain_login|new_login", "path": p.root_str() }),
    ));
    let t = p.transcript(records);
    assert_sens_denied(
        &p.edit("symlinked/src/tools/login_flow.py", Some(&t)),
        "Edit via the alias",
    );
    assert_sens_denied(
        &p.write("symlinked/src/tools/new_login.py", Some(&t)),
        "Write via the alias",
    );
    assert_credited(
        &p.edit("symlinked/src/plain/plain_login.py", Some(&t)),
        "direct non-sensitive path",
    );
    let state = p.state();
    assert_eq!(state["fact_force_credited"], 1);
    assert_eq!(state["fact_force_denials"], 2);
}

/// A new file through a symlink into auth/ never joins a same-turn sibling gate.
#[test]
fn a_new_file_through_a_symlink_into_auth_never_joins_a_sibling_gate() {
    let p = alias_proj();
    let human = p.human("scaffold handlers");
    let gate =
        json!({ "turn": human["uuid"], "at": now_ms() - 1000, "first": "seeded.py", "ordinal": 1 });
    let t = p.transcript(vec![human]);
    let mut gates = serde_json::Map::new();
    for dir in [
        "symlinked/src/auth",
        "symlinked/src/tools",
        "symlinked/src/plain",
    ] {
        gates.insert(p.gate_key("code", dir), gate.clone());
    }
    p.gate.write_state(&json!({ "checked": [], "last_active": now_ms(), "fact_force_denials": 1, "dir_gates": gates }));
    assert_sens_denied(
        &p.write("symlinked/src/tools/new_handler.py", Some(&t)),
        "sibling via alias",
    );
    assert_sibling(
        &p.write("symlinked/src/plain/new_handler.py", Some(&t)),
        "control sibling",
    );
}

/// An Edit through a symlink into auth/ is denied past the denial cap; the control passes.
#[test]
fn an_edit_through_a_symlink_into_auth_is_denied_past_the_denial_cap() {
    let p = alias_proj();
    let env = [(CAP_ENV, "0")];
    assert_sens_denied(
        &p.edit_env("symlinked/src/tools/login_flow.py", None, &env),
        "alias past cap 0",
    );
    let control = p.edit_env("symlinked/src/plain/plain_login.py", None, &env);
    assert!(
        parse_output(&control.run.stdout).unwrap()["hookSpecificOutput"].is_null(),
        "control passes the cap: {}",
        control.run.stdout
    );
}

fn ro_bash(gate: &Gate, command: &str, extra: Value, env: &[(&str, &str)]) -> Out {
    let mut input = bash_input(command);
    merge(&mut input, extra);
    out_of(gate.bash(&input, env))
}

fn ro_ps(gate: &Gate, command: &str) -> Out {
    out_of(gate.powershell(
        &json!({ "tool_name": "PowerShell", "tool_input": { "command": command } }),
        &[],
    ))
}

fn ro(gate: &Gate, command: &str) -> Out {
    ro_bash(gate, command, json!({}), &[])
}

/// A read-only first Bash command passes without using the routine gate.
#[test]
fn a_read_only_first_bash_command_passes_without_using_the_routine_gate() {
    let g = Gate::new();
    let first = ro(&g, "ls -la src");
    assert_eq!(first.decision, None, "{}", first.run.stdout);
    assert!(
        !first.run.stdout.contains("permissionDecision"),
        "{}",
        first.run.stdout
    );
    let state = g.read_state();
    assert_eq!(state["routine_readonly_passes"], 1);
    assert!(
        !g.checked().contains(&"__bash_session__".to_string()),
        "routine gate must stay unchecked"
    );
    let second = ro(&g, "git status --short | head");
    assert_eq!(second.decision, None, "{}", second.run.stdout);
    assert_eq!(g.read_state()["routine_readonly_passes"], 2);
    let routine = ro(&g, "npm test");
    assert_eq!(routine.decision.as_deref(), Some("deny"));
    assert!(routine.reason.contains("current user request"));
    assert_eq!(
        ro(&g, "npm test").decision,
        None,
        "retry after the routine gate passes"
    );
}

/// Read-only commands after the routine gate is checked are not counted.
#[test]
fn read_only_commands_after_the_routine_gate_is_checked_are_not_counted() {
    let g = Gate::new();
    g.write_state(&json!({ "checked": ["__bash_session__"], "last_active": now_ms() }));
    assert_eq!(ro(&g, "ls").decision, None);
    assert!(
        g.read_state()["routine_readonly_passes"]
            .as_i64()
            .unwrap_or(0)
            == 0,
        "no read-only pass counted once the gate is checked"
    );
}

/// A read-only first PowerShell command passes and the next cmdlet is still gated.
#[test]
fn a_read_only_first_powershell_command_passes_and_the_next_cmdlet_is_still_gated() {
    let g = Gate::new();
    assert_eq!(
        ro_ps(&g, "Get-ChildItem -Recurse -Filter *.js").decision,
        None
    );
    let routine = ro_ps(&g, "Get-Date");
    assert_eq!(routine.decision.as_deref(), Some("deny"));
    assert!(routine
        .reason
        .contains("Before the first PowerShell command"));
}

/// Commands that write, substitute or run unknown programs still draw the routine gate.
#[test]
fn commands_that_write_substitute_or_run_unknown_programs_still_draw_the_routine_gate() {
    for command in [
        "ls > out.txt",
        "ls | tee out.txt",
        "cat $(pwd)/a",
        "find . -exec ls {} +",
        "find . -name x -delete",
        "git log | xargs echo",
        "FOO=1 ls",
        "sed -i s/a/b/ f",
        "git commit -m x",
    ] {
        let g = Gate::new();
        let out = ro(&g, command);
        assert_eq!(
            out.decision.as_deref(),
            Some("deny"),
            "{command}: {}",
            out.run.stdout
        );
        assert!(
            out.reason.contains("current user request"),
            "{command}: routine gate expected"
        );
        assert!(
            g.read_state()["routine_readonly_passes"]
                .as_i64()
                .unwrap_or(0)
                == 0,
            "{command}: no read-only pass"
        );
    }
    for command in [
        "Get-ChildItem | Out-File a.txt",
        "Get-Content a | Set-Content b",
        "pwsh -Command Get-ChildItem",
        "Get-Content $env:X",
    ] {
        let g = Gate::new();
        assert_eq!(
            ro_ps(&g, command).decision.as_deref(),
            Some("deny"),
            "{command}"
        );
    }
}

/// Destructive Bash commands are gated before the read-only check.
#[test]
fn destructive_commands_are_gated_before_the_read_only_check() {
    for command in [
        "find . -name x -exec rm {} +",
        "rm -rf build",
        "git branch -D old",
    ] {
        let g = Gate::new();
        let out = ro(&g, command);
        assert_eq!(out.decision.as_deref(), Some("deny"), "{command}");
        assert!(
            out.reason.contains("Destructive command detected"),
            "{command}: destructive gate expected"
        );
    }
}

/// A destructive PowerShell command is gated before the read-only check.
#[test]
#[ignore = "needs task 10a"]
fn destructive_powershell_is_gated_before_the_read_only_check() {
    let g = Gate::new();
    let ps = ro_ps(&g, "Remove-Item -Recurse -Force C:/tmp/demo");
    assert_eq!(ps.decision.as_deref(), Some("deny"));
    assert!(ps.reason.contains("Destructive command detected"));
}

/// A read-only first command in a subagent passes and other commands stay gated.
#[test]
fn a_read_only_first_command_in_a_subagent_passes_and_other_commands_stay_gated() {
    let g = Gate::new();
    assert_eq!(
        ro_bash(&g, "pwd", json!({ "agent_id": "agent-ro" }), &[]).decision,
        None
    );
    let routine = ro_bash(&g, "npm test", json!({ "agent_id": "agent-ro" }), &[]);
    assert_eq!(routine.decision.as_deref(), Some("deny"));
    assert!(routine.reason.contains("current user request"));
}

const IDLE_NO_IDS: &[(&str, &str)] = &[
    ("CLAUDE_SESSION_ID", ""),
    ("ECC_SESSION_ID", ""),
    ("CLAUDE_TRANSCRIPT_PATH", ""),
];

fn idle_seed(g: &Gate, name: &str, age_ms: i64) -> PathBuf {
    let file = g.state_dir().join(name);
    std::fs::write(
        &file,
        json!({ "checked": ["__bash_session__"], "last_active": now_ms() - age_ms }).to_string(),
    )
    .unwrap();
    file
}

/// State keyed by a session id survives two idle hours.
#[test]
fn state_keyed_by_a_session_id_survives_two_idle_hours() {
    let g = Gate::new();
    g.write_state(&json!({ "checked": ["__bash_session__"], "last_active": now_ms() - 2 * HOUR }));
    assert_eq!(ro(&g, "npm test").decision, None);
}

/// State keyed by a session id expires after eight idle hours.
#[test]
fn state_keyed_by_a_session_id_expires_after_eight_idle_hours() {
    let g = Gate::new();
    g.write_state(
        &json!({ "checked": ["__bash_session__"], "last_active": now_ms() - 8 * HOUR - 60 * 1000 }),
    );
    assert_eq!(ro(&g, "npm test").decision.as_deref(), Some("deny"));
}

/// State keyed by a transcript path survives two idle hours.
#[test]
fn state_keyed_by_a_transcript_path_survives_two_idle_hours() {
    let g = Gate::new();
    let transcript = g
        .state_dir()
        .join("idle-session.jsonl")
        .display()
        .to_string();
    let extra = json!({ "transcript_path": transcript });
    ro_bash(&g, "npm test", extra.clone(), IDLE_NO_IDS);
    let files = state_json_files(&g);
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].starts_with("state-tx-"), "{}", files[0]);
    let path = g.state_dir().join(&files[0]);
    let mut state: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    state["last_active"] = json!(now_ms() - 2 * HOUR);
    std::fs::write(&path, state.to_string()).unwrap();
    assert_eq!(ro_bash(&g, "npm test", extra, IDLE_NO_IDS).decision, None);
}

/// State keyed by the project fallback still expires after 30 idle minutes.
#[test]
fn state_keyed_by_the_project_fallback_still_expires_after_30_idle_minutes() {
    let g = Gate::new();
    let project = g.state_dir().join("idle-project").display().to_string();
    let mut env = IDLE_NO_IDS.to_vec();
    env.push(("CLAUDE_PROJECT_DIR", &project));
    ro_bash(&g, "npm test", json!({}), &env);
    let files = state_json_files(&g);
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].starts_with("state-proj-"), "{}", files[0]);
    idle_seed(&g, &files[0], 31 * 60 * 1000);
    assert_eq!(
        ro_bash(&g, "npm test", json!({}), &env).decision.as_deref(),
        Some("deny")
    );
}

/// Load-time pruning keeps session files for the long window and project files for the short one.
#[test]
fn load_pruning_keeps_session_files_for_the_long_window_and_project_files_for_the_short_one() {
    let g = Gate::new();
    let recent_session = idle_seed(&g, "state-recent-session.json", 0);
    let old_session = idle_seed(&g, "state-old-session.json", 0);
    let recent_tx = idle_seed(&g, &format!("state-tx-{}.json", "a".repeat(24)), 0);
    let old_proj = idle_seed(&g, &format!("state-proj-{}.json", "b".repeat(24)), 0);
    let old_tmp = g.state_dir().join("state-recent-session.json.tmp.1.abcd");
    std::fs::write(&old_tmp, "{}").unwrap();
    set_mtime_ago(&recent_session, 2 * HOUR as u64);
    set_mtime_ago(&recent_tx, 2 * HOUR as u64);
    set_mtime_ago(&old_session, 17 * HOUR as u64);
    set_mtime_ago(&old_proj, 61 * 60 * 1000);
    set_mtime_ago(&old_tmp, 61 * 60 * 1000);
    g.edit(
        &json!({ "tool_name": "Read", "tool_input": { "file_path": "/src/app.js" } }),
        &[],
    );
    assert!(
        recent_session.exists(),
        "session file inside the long window is kept"
    );
    assert!(
        recent_tx.exists(),
        "transcript file inside the long window is kept"
    );
    assert!(
        !old_session.exists(),
        "session file past the long window is pruned"
    );
    assert!(
        !old_proj.exists(),
        "project fallback file past the short window is pruned"
    );
    assert!(
        !old_tmp.exists(),
        "stale temp file is pruned on the short window"
    );
}

fn sub_run(g: &Gate, tool: &str, input: Value, extra: Value) -> Out {
    sub_run_env(g, tool, input, extra, &[])
}

fn sub_run_env(g: &Gate, tool: &str, input: Value, extra: Value, env: &[(&str, &str)]) -> Out {
    let mut payload = json!({ "tool_name": tool, "tool_input": input, "session_id": "subagent-sensitive-session" });
    merge(&mut payload, extra);
    let mut vars = NO_SESSION_ENV.to_vec();
    vars.extend_from_slice(env);
    out_of(g.edit(&payload, &vars))
}

fn sub_edit(g: &Gate, file_path: &str, extra: Value) -> Out {
    sub_run(
        g,
        "Edit",
        json!({ "file_path": file_path, "old_string": "a", "new_string": "b" }),
        extra,
    )
}

fn sub_agent() -> Value {
    json!({ "agent_id": "agent-sens" })
}

/// A subagent Edit of a sensitive file is denied once, then its retry passes.
#[test]
fn a_subagent_edit_of_a_sensitive_file_is_denied_once_then_its_retry_passes() {
    let g = Gate::new();
    let first = sub_edit(&g, "/src/.env", sub_agent());
    assert_eq!(
        first.decision.as_deref(),
        Some("deny"),
        "{}",
        first.run.stdout
    );
    assert!(first.reason.contains(SENS_LINE));
    assert_eq!(
        sub_edit(&g, "/src/.env", sub_agent()).decision,
        None,
        "subagent retry passes"
    );
}

/// A subagent pass on a sensitive file does not unlock it for the parent.
#[test]
fn a_subagent_pass_on_a_sensitive_file_does_not_unlock_it_for_the_parent() {
    let g = Gate::new();
    sub_edit(&g, "/src/auth/login.js", sub_agent());
    assert_eq!(
        sub_edit(&g, "/src/auth/login.js", sub_agent()).decision,
        None
    );
    let parent = sub_edit(&g, "/src/auth/login.js", json!({}));
    assert_eq!(
        parent.decision.as_deref(),
        Some("deny"),
        "parent first touch is still gated"
    );
}

/// A sensitive file the parent already gated passes in a subagent.
#[test]
fn a_sensitive_file_the_parent_already_gated_passes_in_a_subagent() {
    let g = Gate::new();
    assert_eq!(
        sub_edit(&g, "/src/secrets.json", json!({}))
            .decision
            .as_deref(),
        Some("deny")
    );
    assert_eq!(
        sub_edit(
            &g,
            "/src/secrets.json",
            json!({ "parent_tool_use_id": "toolu_parent" })
        )
        .decision,
        None
    );
}

/// Subagent Write and MultiEdit of sensitive targets are denied; ordinary targets still pass.
#[test]
fn subagent_write_and_multiedit_of_sensitive_targets_are_denied() {
    let g = Gate::new();
    let write = sub_run(
        &g,
        "Write",
        json!({ "file_path": "/repo/.github/workflows/ci.yml", "content": "x" }),
        sub_agent(),
    );
    assert_eq!(write.decision.as_deref(), Some("deny"));
    let multi = sub_run(
        &g,
        "MultiEdit",
        json!({ "edits": [
            { "file_path": "/src/plain.js", "old_string": "a", "new_string": "b" },
            { "file_path": "/src/payments/charge.js", "old_string": "a", "new_string": "b" }
        ] }),
        sub_agent(),
    );
    assert_eq!(multi.decision.as_deref(), Some("deny"));
    assert!(multi.reason.contains("charge.js"));
    assert_eq!(sub_edit(&g, "/src/ordinary.js", sub_agent()).decision, None);
    assert_eq!(
        sub_run(
            &g,
            "Write",
            json!({ "file_path": "/src/new-file.js", "content": "x" }),
            sub_agent()
        )
        .decision,
        None
    );
}

/// Subagent sensitive denials ignore prior-search credit and the denial cap.
#[test]
fn subagent_sensitive_denials_ignore_prior_search_credit_and_the_denial_cap() {
    let p = Proj::new();
    let mut records = vec![p.human("fix it")];
    records.extend(p.search(
        "toolu_sub1",
        "Grep",
        json!({ "pattern": "login", "path": "/src" }),
    ));
    let t = p.transcript(records);
    let mut extra = sub_agent();
    extra["transcript_path"] = json!(t.path);
    let result = sub_run(
        &p.gate,
        "Edit",
        json!({ "file_path": "/src/auth/login.js", "old_string": "a", "new_string": "b" }),
        extra,
    );
    assert_eq!(result.decision.as_deref(), Some("deny"));
    p.clear();
    let capped = sub_run_env(
        &p.gate,
        "Edit",
        json!({ "file_path": "/src/.env.local", "old_string": "a", "new_string": "b" }),
        sub_agent(),
        &[(CAP_ENV, "0")],
    );
    assert_eq!(capped.decision.as_deref(), Some("deny"));
}

fn notebook(p: &Proj, rel: &str, tx: Option<&Tx>, env: &[(&str, &str)], extra: Value) -> Out {
    let mut input = json!({ "notebook_path": p.abs(rel), "new_source": "x = 1", "cell_id": "c1" });
    merge(&mut input, extra);
    p.run("NotebookEdit", input, tx, env)
}

/// A first NotebookEdit is denied with the full code questions, then its retry passes.
#[test]
fn a_first_notebookedit_is_denied_with_the_full_code_questions_then_its_retry_passes() {
    let p = Proj::new();
    let first = notebook(&p, "nb/analysis.ipynb", None, &[], json!({}));
    assert_eq!(
        first.decision.as_deref(),
        Some("deny"),
        "{}",
        first.run.stdout
    );
    assert!(
        first
            .reason
            .contains(&format!("Before editing {}", p.abs("nb/analysis.ipynb"))),
        "{}",
        first.reason
    );
    for line in FULL_CODE_QUESTIONS {
        assert!(first.reason.contains(line), "{line}: {}", first.reason);
    }
    assert!(
        !first.reason.contains(SENS_LINE),
        "ordinary notebook has no sensitive line"
    );
    let retry = notebook(&p, "nb/analysis.ipynb", None, &[], json!({}));
    assert_eq!(retry.decision, None, "{}", retry.run.stdout);
    assert_eq!(p.state()["fact_force_denials"], 1);
}

/// NotebookEdit and Edit share one checked key for a notebook.
#[test]
fn notebookedit_and_edit_share_one_checked_key_for_a_notebook() {
    let p = Proj::new();
    assert_eq!(
        notebook(&p, "nb/shared.ipynb", None, &[], json!({}))
            .decision
            .as_deref(),
        Some("deny")
    );
    assert_eq!(
        p.edit("nb/shared.ipynb", None).decision,
        None,
        "Edit after a NotebookEdit denial passes"
    );
    assert_eq!(
        p.edit("nb/other.ipynb", None).decision.as_deref(),
        Some("deny")
    );
    assert_eq!(
        notebook(&p, "nb/other.ipynb", None, &[], json!({})).decision,
        None,
        "NotebookEdit after an Edit denial passes"
    );
}

/// NotebookEdit is gated by notebook_path, not by a file_path field.
#[test]
fn notebookedit_is_gated_by_notebook_path_not_by_a_file_path_field() {
    let p = Proj::new();
    p.edit("src/checked.py", None);
    let out = notebook(
        &p,
        "nb/target.ipynb",
        None,
        &[],
        json!({ "file_path": p.abs("src/checked.py") }),
    );
    assert_eq!(out.decision.as_deref(), Some("deny"), "{}", out.run.stdout);
    assert!(out.reason.contains("target.ipynb"), "{}", out.reason);
    let exempt = notebook(
        &p,
        "nb/exempt-by-file-path.ipynb",
        None,
        &[("GATEGUARD_EXEMPT_GLOBS", "**/other.py")],
        json!({ "file_path": p.abs("src/other.py") }),
    );
    assert_eq!(
        exempt.decision.as_deref(),
        Some("deny"),
        "an exempt file_path does not exempt the notebook"
    );
}

/// A NotebookEdit is never a trivial pass.
#[test]
fn a_notebookedit_is_never_a_trivial_pass() {
    let p = Proj::new();
    let out = notebook(
        &p,
        "nb/comment.ipynb",
        None,
        &[],
        json!({ "new_source": "# just a comment", "edit_mode": "replace" }),
    );
    assert_eq!(out.decision.as_deref(), Some("deny"), "{}", out.run.stdout);
    assert!(
        !out.context.contains("Comment or whitespace-only"),
        "{}",
        out.context
    );
    assert!(
        p.state()["trivial_allows"].as_i64().unwrap_or(0) == 0,
        "no trivial pass counted"
    );
}

/// A notebook under tests/ gets the test questions.
#[test]
fn a_notebook_under_tests_gets_the_test_questions() {
    let p = Proj::new();
    let out = notebook(&p, "tests/notebooks/check.ipynb", None, &[], json!({}));
    assert_eq!(out.decision.as_deref(), Some("deny"));
    assert!(
        out.reason.contains("Name what behaviour is under test"),
        "{}",
        out.reason
    );
}

/// A search naming the notebook credits its first NotebookEdit.
#[test]
fn a_search_naming_the_notebook_credits_its_first_notebookedit() {
    let p = Proj::new();
    let mut records = vec![p.human("update the notebook")];
    records.extend(p.search(
        "toolu_nb1",
        "Grep",
        json!({ "pattern": "forecast", "path": p.root_str() }),
    ));
    let t = p.transcript(records);
    let out = notebook(&p, "nb/forecast.ipynb", Some(&t), &[], json!({}));
    assert_ne!(out.decision.as_deref(), Some("deny"), "{}", out.run.stdout);
    assert!(out.context.contains(CREDIT_NOTE), "{}", out.run.stdout);
}

/// A sensitive notebook is denied despite a crediting search and past the denial cap.
#[test]
fn a_sensitive_notebook_is_denied_despite_a_crediting_search_and_past_the_denial_cap() {
    let p = Proj::new();
    let mut records = vec![p.human("update it")];
    records.extend(p.search(
        "toolu_nb2",
        "Grep",
        json!({ "pattern": "tokens", "path": p.root_str() }),
    ));
    let t = p.transcript(records);
    assert_sens_denied(
        &notebook(&p, "src/auth/tokens.ipynb", Some(&t), &[], json!({})),
        "credited sensitive notebook",
    );
    p.clear();
    let cap = [(CAP_ENV, "0")];
    assert_sens_denied(
        &notebook(&p, "src/auth/tokens.ipynb", None, &cap, json!({})),
        "sensitive notebook past cap 0",
    );
    let control = notebook(&p, "nb/capped.ipynb", None, &cap, json!({}));
    assert_eq!(
        control.decision, None,
        "ordinary notebook passes the cap like Edit"
    );
}

/// NotebookEdit honours exempt globs.
#[test]
fn notebookedit_honours_exempt_globs() {
    let p = Proj::new();
    let out = notebook(
        &p,
        "scratch/play.ipynb",
        None,
        &[("GATEGUARD_EXEMPT_GLOBS", "**/scratch/**")],
        json!({}),
    );
    assert_eq!(out.decision, None, "{}", out.run.stdout);
    assert_eq!(out.context, "");
}

/// A subagent NotebookEdit passes for an ordinary notebook and is denied for a sensitive one.
#[test]
fn a_subagent_notebookedit_passes_for_ordinary_and_is_denied_for_sensitive() {
    let g = Gate::new();
    let agent = json!({ "agent_id": "agent-notebook" });
    assert_eq!(
        sub_run(
            &g,
            "NotebookEdit",
            json!({ "notebook_path": "/src/nb/plain.ipynb", "new_source": "x" }),
            agent.clone()
        )
        .decision,
        None
    );
    let sensitive = sub_run(
        &g,
        "NotebookEdit",
        json!({ "notebook_path": "/src/payments/ledger.ipynb", "new_source": "x" }),
        agent,
    );
    assert_eq!(sensitive.decision.as_deref(), Some("deny"));
    assert!(sensitive.reason.contains(SENS_LINE));
}

/// A lower-case notebookedit tool name is gated the same way.
#[test]
fn a_lower_case_notebookedit_tool_name_is_gated_the_same_way() {
    let p = Proj::new();
    let out = p.run(
        "notebookedit",
        json!({ "notebook_path": p.abs("nb/lower.ipynb"), "new_source": "x = 1", "cell_id": "c1" }),
        None,
        &[],
    );
    assert_eq!(out.decision.as_deref(), Some("deny"));
}

fn linked_proj() -> Proj {
    let p = Proj::new();
    for (rel, alias) in [
        ("linked/src/report.js", "linked/vendor/report.js"),
        ("linked/src/auth/token.js", "linked/vendor/token.js"),
        ("linked/src/sub.js", "linked/vendor/sub.js"),
        ("linked/scratch/tmp.js", "linked/vendor/tmp.js"),
    ] {
        p.file(rel, "// old\nfoo();\n");
        p.mkdir("linked/vendor");
        std::fs::hard_link(p.abs(rel), p.abs(alias)).unwrap();
    }
    for rel in ["linked/src/plain.js", "linked/src/plain_two.js"] {
        p.file(rel, "// old\nfoo();\n");
    }
    p
}

fn linked_search(p: &Proj, n: u32) -> Tx {
    let mut records = vec![p.human("update the report")];
    records.extend(p.search(
        &format!("toolu_linked_{n}"),
        "Grep",
        json!({ "pattern": "report|plain|tmp", "path": p.root_str() }),
    ));
    p.transcript(records)
}

/// An Edit of a hard-linked file is denied despite a crediting search; the control is credited.
#[test]
fn an_edit_of_a_hard_linked_file_is_denied_despite_a_crediting_search() {
    let p = linked_proj();
    let t = linked_search(&p, 1);
    assert_linked_denied(&p.edit("linked/src/report.js", Some(&t)), "original name");
    assert_linked_denied(&p.edit("linked/vendor/report.js", Some(&t)), "second name");
    assert_credited(
        &p.edit("linked/src/plain.js", Some(&t)),
        "single-link control",
    );
    let state = p.state();
    assert_eq!(state["fact_force_denials"], 2);
    assert_eq!(state["fact_force_credited"], 1);
}

/// The full code questions are asked for a hard-linked file.
#[test]
fn the_full_code_questions_are_asked_for_a_hard_linked_file() {
    let p = linked_proj();
    let out = p.run(
        "Edit",
        json!({ "file_path": p.abs("linked/src/report.js"), "old_string": "foo();", "new_string": "bar();" }),
        None,
        &[],
    );
    assert_linked_denied(&out, "body-only change");
    for line in FULL_CODE_QUESTIONS {
        assert!(out.reason.contains(line), "{line}: {}", out.reason);
    }
}

/// A comment-only Edit of a hard-linked file is denied; the control passes as trivial.
#[test]
fn a_comment_only_edit_of_a_hard_linked_file_is_denied() {
    let p = linked_proj();
    let input = |rel: &str| json!({ "file_path": p.abs(rel), "old_string": "// old", "new_string": "// new" });
    assert_linked_denied(
        &p.run("Edit", input("linked/src/report.js"), None, &[]),
        "Edit",
    );
    let multi = p.run(
        "MultiEdit",
        json!({ "file_path": p.abs("linked/vendor/tmp.js"), "edits": [{ "old_string": "// old", "new_string": "// new" }] }),
        None,
        &[],
    );
    assert_linked_denied(&multi, "MultiEdit");
    let control = p.run("Edit", input("linked/src/plain_two.js"), None, &[]);
    assert_ne!(
        control.decision.as_deref(),
        Some("deny"),
        "{}",
        control.run.stdout
    );
    assert!(
        control
            .context
            .contains("Comment or whitespace-only change"),
        "{}",
        control.context
    );
}

/// A hard-linked file is denied past the denial cap; the control passes.
#[test]
fn a_hard_linked_file_is_denied_past_the_denial_cap() {
    let p = linked_proj();
    let env = [(CAP_ENV, "0")];
    assert_linked_denied(
        &p.edit_env("linked/src/report.js", None, &env),
        "Edit past cap 0",
    );
    let multi = p.multi(
        &["linked/src/plain.js", "linked/vendor/tmp.js"],
        "foo();",
        "bar();",
        None,
        &env,
    );
    assert_linked_denied(&multi, "MultiEdit entry past cap 0");
    assert!(multi.reason.contains("tmp.js"), "{}", multi.reason);
    let control = p.edit_env("linked/src/plain_two.js", None, &env);
    assert_eq!(control.decision, None, "{}", control.run.stdout);
}

/// A MultiEdit with a hard-linked entry is denied despite a crediting search.
#[test]
fn a_multiedit_with_a_hard_linked_entry_is_denied_despite_a_crediting_search() {
    let p = linked_proj();
    let t = linked_search(&p, 2);
    let multi = p.multi(
        &["linked/src/plain.js", "linked/src/report.js"],
        "foo();",
        "bar();",
        Some(&t),
        &[],
    );
    assert_linked_denied(&multi, "MultiEdit");
    assert!(multi.reason.contains("report.js"), "{}", multi.reason);
}

/// A subagent Edit of a hard-linked file is denied once; single-link targets still pass.
#[test]
fn a_subagent_edit_of_a_hard_linked_file_is_denied_once() {
    let p = linked_proj();
    let agent = json!({ "agent_id": "agent-linked", "cwd": p.root_str() });
    let first = sub_edit(&p.gate, &p.abs("linked/vendor/sub.js"), agent.clone());
    assert_eq!(
        first.decision.as_deref(),
        Some("deny"),
        "{}",
        first.run.stdout
    );
    assert!(first.reason.contains(LINKED_LINE), "{}", first.reason);
    assert_eq!(
        sub_edit(&p.gate, &p.abs("linked/vendor/sub.js"), agent.clone()).decision,
        None,
        "subagent retry passes"
    );
    assert_eq!(
        sub_edit(&p.gate, &p.abs("linked/src/plain.js"), agent).decision,
        None
    );
}

/// A hard-linked sensitive file carries the sensitive wording.
#[test]
fn a_hard_linked_sensitive_file_carries_the_sensitive_wording() {
    let p = linked_proj();
    let out = p.edit("linked/src/auth/token.js", None);
    assert_sens_denied(&out, "sensitive and hard-linked");
    assert!(!out.reason.contains(LINKED_LINE), "{}", out.reason);
    let alias = p.edit("linked/vendor/token.js", None);
    assert_linked_denied(&alias, "ordinary name of a hard link into auth/");
}

/// A new file next to a hard-linked file keeps its allowances.
#[test]
fn a_new_file_next_to_a_hard_linked_file_keeps_its_allowances() {
    let p = linked_proj();
    let mut records = vec![p.human("add a module")];
    records.extend(p.search(
        "toolu_linked_ls",
        "LS",
        json!({ "path": p.abs("linked/src") }),
    ));
    let t = p.transcript(records);
    assert_credited(
        &p.write("linked/src/new_module.js", Some(&t)),
        "missing new file",
    );
}

/// An exempt glob still exempts a hard-linked file.
#[test]
fn an_exempt_glob_still_exempts_a_hard_linked_file() {
    let p = linked_proj();
    let out = p.edit_env(
        "linked/scratch/tmp.js",
        None,
        &[("GATEGUARD_EXEMPT_GLOBS", "linked/scratch/**")],
    );
    assert_eq!(out.decision, None, "{}", out.run.stdout);
}

/// sanitizePath strips CI-defined dangerous invisible unicode from denial paths.
#[test]
fn sanitize_path_strips_dangerous_invisible_unicode_from_denial_paths() {
    let g = Gate::new();
    let file_path = "/src/eu2028\u{2028}eu2029\u{2029}app.js\u{200b}hidden\u{2060}name\u{feff}tail\u{ad}soft\u{3164}x\u{91}c1.js";
    let out = out_of(g.edit(
        &json!({ "tool_name": "Edit", "tool_input": { "file_path": file_path, "old_string": "foo", "new_string": "bar" } }),
        &[],
    ));
    for bad in [
        '\u{2028}', '\u{2029}', '\u{200b}', '\u{2060}', '\u{feff}', '\u{ad}', '\u{3164}', '\u{91}',
    ] {
        assert!(
            !out.reason.contains(bad),
            "denial reason must not carry U+{:x}",
            bad as u32
        );
    }
    assert!(
        out.reason.contains("app.js"),
        "visible path text must remain"
    );
}

const LEAKED: &[&str] = &[
    "ECC_GATEGUARD=off",
    "ECC_DISABLED_HOOKS",
    "GATEGUARD_EXEMPT_GLOBS",
    "GATEGUARD_BASH_ROUTINE_DISABLED",
];

/// The default denial does not name recovery bypass controls.
#[test]
fn default_denial_does_not_name_recovery_bypass_controls() {
    let g = Gate::new();
    let input = json!({
        "session_id": SESSION_ID,
        "tool_name": "Edit",
        "tool_input": { "file_path": "/workspace/app/src/recovery-hint.js", "old_string": "a", "new_string": "b" }
    });
    let out = out_of(g.edit(&input, &[("ECC_SHOW_RECOVERY_HINTS", "")]));
    assert_eq!(out.decision.as_deref(), Some("deny"), "expected a denial");
    for leaked in LEAKED {
        assert!(
            !out.reason.contains(leaked),
            "default denial must not name {leaked}"
        );
    }
}

/// The condensed default denial omits recovery markers and bypass controls.
#[test]
fn condensed_default_denial_omits_recovery_markers_and_bypass_controls() {
    let g = Gate::new();
    g.write_state(&json!({ "checked": [], "last_active": now_ms(), "fact_force_denials": 3 }));
    let input = json!({
        "session_id": SESSION_ID,
        "tool_name": "Edit",
        "tool_input": { "file_path": "/workspace/app/src/recovery-condensed.js", "old_string": "a", "new_string": "b" }
    });
    let out = out_of(g.edit(&input, &[("ECC_SHOW_RECOVERY_HINTS", "")]));
    assert_eq!(
        out.decision.as_deref(),
        Some("deny"),
        "expected the condensed denial"
    );
    assert!(
        out.reason.contains("denial #4"),
        "expected the condensed denial ordinal"
    );
    for leaked in ["Narrow recovery:", "Recovery:"].iter().chain(LEAKED) {
        assert!(
            !out.reason.contains(leaked),
            "condensed default denial must not contain {leaked}"
        );
    }
}
