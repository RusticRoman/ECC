mod support;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use support::{run_hook, Run, TempDir};

use ecc_gain::{Amount, Event};
use ecc_hook::dispatch::{record_hook, run_native, HookRun};
use ecc_hook::input::{HookContext, Input};
use ecc_hook::{registry, Env, HookCtx, HookResult};

const ASYNC: &str = "post:dispatcher:async";
const PRE: &str = "pre:bash:dispatcher";
const SESSION: &str = "gain-session";

struct Fixture {
    repo: TempDir,
    home: TempDir,
    ledger_dir: TempDir,
}

fn now() -> u64 {
    ecc_gain::now_secs()
}

fn set_mtime(path: &Path, secs: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap();
}

impl Fixture {
    fn new() -> Fixture {
        let repo = TempDir::new("gain-repo");
        fs::create_dir_all(repo.path().join(".git")).unwrap();
        fs::create_dir_all(repo.path().join("src")).unwrap();
        fs::write(repo.path().join("src/lib.rs"), "pub fn load_rows() {}\n").unwrap();
        let fixture = Fixture {
            repo,
            home: TempDir::new("gain-home"),
            ledger_dir: TempDir::new("gain-ledger"),
        };
        fixture.write_manifest(now() - 1000, Value::Null);
        fs::write(fixture.index().join("symbols.txt"), "load_rows\nmain\n").unwrap();
        set_mtime(&fixture.repo.path().join("src/lib.rs"), now() - 2000);
        fixture
    }

    fn root(&self) -> &Path {
        self.repo.path()
    }

    fn index(&self) -> PathBuf {
        self.root().join(".ecc-graph")
    }

    fn write_manifest(&self, built_at: u64, last_failure: Value) {
        fs::create_dir_all(self.index()).unwrap();
        let manifest = json!({
            "roots": { "crate": {
                "dir": ".",
                "scip": ".ecc-graph/crate.scip",
                "built_at": built_at,
                "duration_ms": 1,
                "head": "",
                "files": { "src/lib.rs": "hash" },
            }},
            "last_failure": last_failure,
        });
        fs::write(self.index().join("manifest.json"), manifest.to_string()).unwrap();
    }

    fn ledger(&self) -> PathBuf {
        self.ledger_dir.path().join("gain.jsonl")
    }

    fn hooks_ledger(&self) -> PathBuf {
        self.ledger_dir.path().join("gain-hooks.jsonl")
    }

    fn ledger_env(&self) -> Vec<(String, String)> {
        vec![
            ("ECC_GAIN".to_string(), "1".to_string()),
            (
                "ECC_GAIN_LEDGER".to_string(),
                self.ledger().to_string_lossy().into_owned(),
            ),
        ]
    }

    fn run_in(&self, id: &str, payload: &Value, cwd: &Path, extra: &[(&str, &str)]) -> Run {
        let owned = self.ledger_env();
        let mut env: Vec<(&str, &str)> = owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        env.extend_from_slice(extra);
        run_hook(
            id,
            payload.to_string().as_bytes(),
            cwd,
            self.home.path(),
            &env,
        )
    }

    fn run(&self, id: &str, payload: &Value, extra: &[(&str, &str)]) -> Run {
        self.run_in(id, payload, self.root(), extra)
    }

    fn bash(&self, command: &str) -> Value {
        json!({
            "hook_event_name": "PostToolUse",
            "tool_name": "Bash",
            "session_id": SESSION,
            "cwd": self.root(),
            "tool_input": { "command": command },
            "tool_response": { "stdout": "src/lib.rs:1:pub fn load_rows() {}", "stderr": "" },
        })
    }

    fn grep_bash(&self, command: &str) -> Run {
        self.run(ASYNC, &self.bash(command), &[])
    }

    fn events(&self, path: &Path) -> Vec<Event> {
        let mut out = Vec::new();
        ecc_gain::read(path, |e| out.push(e));
        out
    }

    fn misses(&self) -> Vec<Event> {
        self.events(&self.ledger())
            .into_iter()
            .filter(|e| e.tool == "miss")
            .collect()
    }

    fn catches(&self) -> Vec<Event> {
        self.events(&self.ledger())
            .into_iter()
            .filter(|e| e.tool == "catch")
            .collect()
    }

    fn graph_event(&self, age: u64) {
        let event = Event {
            v: ecc_gain::SCHEMA,
            ts: now() - age,
            tool: "graph".to_string(),
            kind: "callers".to_string(),
            project: ecc_gain::project_of(self.root()),
            session_id: SESSION.to_string(),
            measured: Amount::default(),
            tests: None,
            ok: true,
        };
        ecc_gain::append(&self.ledger(), &event).unwrap();
    }

    fn env(&self) -> Env {
        self.ledger_env().into_iter().collect()
    }
}

fn assert_one_miss(f: &Fixture, command: &str) {
    let run = f.grep_bash(command);
    assert_eq!(run.status, 0, "{}", run.stderr);
    let misses = f.misses();
    assert_eq!(misses.len(), 1, "{command}: {}", run.stderr);
    let response = json!({ "stdout": "src/lib.rs:1:pub fn load_rows() {}", "stderr": "" });
    let miss = &misses[0];
    assert_eq!(miss.kind, "grep");
    assert!(miss.ok);
    assert_eq!(
        miss.measured.tokens,
        (response.to_string().len() / 4) as u64
    );
    assert_eq!(miss.session_id, SESSION);
    assert_eq!(miss.project, ecc_gain::project_of(f.root()));
}

fn assert_no_miss(f: &Fixture, command: &str) {
    let run = f.grep_bash(command);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert!(f.misses().is_empty(), "{command} logged a miss");
}

#[test]
fn miss_logged_for_rg_symbol() {
    //! rg for a name in symbols.txt with a fresh index logs one miss.
    assert_one_miss(&Fixture::new(), "rg load_rows src");
}

#[test]
fn miss_logged_for_rtk_grep() {
    //! rtk grep with \b anchors counts as a miss.
    assert_one_miss(&Fixture::new(), r#"rtk grep "\bload_rows\b""#);
}

#[test]
fn miss_logged_for_typed_rg() {
    //! rg -t rust skips the type value and counts as a miss.
    assert_one_miss(&Fixture::new(), "rg -t rust load_rows");
}

#[test]
fn miss_logged_for_fn_form() {
    //! A "fn name" pattern counts as a miss for name.
    assert_one_miss(&Fixture::new(), r#"grep -rn "fn load_rows" ."#);
}

#[test]
fn miss_logged_for_call_form() {
    //! A trailing \( on the pattern is removed before the lookup.
    assert_one_miss(&Fixture::new(), r#"rg "load_rows\(""#);
}

#[test]
fn miss_logged_after_cd() {
    //! A grep in a later && segment is read.
    assert_one_miss(&Fixture::new(), "cd crates && rg load_rows");
}

#[test]
fn miss_logged_for_git_grep() {
    //! git grep counts as a grep.
    assert_one_miss(&Fixture::new(), "git grep load_rows");
}

#[test]
fn miss_logged_for_grep_tool() {
    //! The built-in Grep tool with a symbol pattern logs one miss through the async dispatcher.
    let f = Fixture::new();
    let payload = json!({
        "hook_event_name": "PostToolUse",
        "tool_name": "Grep",
        "session_id": SESSION,
        "cwd": f.root(),
        "tool_input": { "pattern": "load_rows", "path": "src" },
        "tool_response": { "filenames": ["src/lib.rs"] },
    });
    let run = f.run(ASYNC, &payload, &[]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    let misses = f.misses();
    assert_eq!(misses.len(), 1, "{}", run.stderr);
    let response = json!({ "filenames": ["src/lib.rs"] });
    assert_eq!(
        misses[0].measured.tokens,
        (response.to_string().len() / 4) as u64
    );
}

#[test]
fn no_miss_for_grep_tool_on_non_rust_file() {
    //! The built-in Grep tool over a non-.rs file logs nothing.
    let f = Fixture::new();
    let payload = json!({
        "hook_event_name": "PostToolUse",
        "tool_name": "Grep",
        "session_id": SESSION,
        "cwd": f.root(),
        "tool_input": { "pattern": "load_rows", "path": "Cargo.toml" },
        "tool_response": { "filenames": ["Cargo.toml"] },
    });
    let run = f.run(ASYNC, &payload, &[]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert!(f.misses().is_empty(), "{}", run.stderr);
}

#[test]
fn no_miss_for_unknown_symbol() {
    //! A name absent from symbols.txt logs nothing.
    assert_no_miss(&Fixture::new(), "rg unknown_symbol src");
}

#[test]
fn no_miss_for_short_name() {
    //! Names under 5 characters never count.
    assert_no_miss(&Fixture::new(), "rg main src");
}

#[test]
fn no_miss_for_non_rust_target() {
    //! A grep over a non-.rs file logs nothing.
    assert_no_miss(&Fixture::new(), "grep load_rows Cargo.toml");
}

#[test]
fn no_miss_for_non_identifier_pattern() {
    //! A regex pattern that is not an identifier logs nothing.
    assert_no_miss(&Fixture::new(), "rg 'fn .*rows'");
}

#[test]
fn no_miss_for_piped_grep() {
    //! A grep after a pipe filters other output and logs nothing.
    assert_no_miss(&Fixture::new(), "cargo build 2>&1 | grep load_rows");
}

#[test]
fn no_miss_for_truncated_input() {
    //! Input over the stdin cap logs no miss.
    let f = Fixture::new();
    let mut payload = f.bash("rg load_rows src");
    payload["tool_response"]["stdout"] = Value::String("x".repeat(4096));
    let run = f.run(ASYNC, &payload, &[("ECC_HOOK_INPUT_MAX_BYTES", "1024")]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert!(f.misses().is_empty());
}

#[test]
fn no_miss_without_index() {
    //! A repo with no .ecc-graph directory logs nothing and prints no error.
    let f = Fixture::new();
    fs::remove_dir_all(f.index()).unwrap();
    let run = f.grep_bash("rg load_rows src");
    assert_eq!(run.status, 0);
    assert!(!run.stderr.contains("[ecc-gain]"), "{}", run.stderr);
    assert!(f.misses().is_empty());
}

#[test]
fn no_miss_without_symbols_file() {
    //! An index built before symbols.txt existed logs nothing.
    let f = Fixture::new();
    fs::remove_file(f.index().join("symbols.txt")).unwrap();
    assert_no_miss(&f, "rg load_rows src");
}

#[test]
fn no_miss_when_index_stale() {
    //! A .rs file edited after built_at makes the index stale.
    let f = Fixture::new();
    set_mtime(&f.root().join("src/lib.rs"), now() - 10);
    assert_no_miss(&f, "rg load_rows src");
}

#[test]
fn no_miss_when_file_deleted() {
    //! A manifest file that no longer exists makes the index stale.
    let f = Fixture::new();
    fs::remove_file(f.root().join("src/lib.rs")).unwrap();
    assert_no_miss(&f, "rg load_rows src");
}

#[test]
fn no_miss_when_new_file_added() {
    //! An untracked .rs file written after built_at makes the index stale.
    let f = Fixture::new();
    fs::write(f.root().join("src/extra.rs"), "fn extra() {}\n").unwrap();
    assert_no_miss(&f, "rg load_rows src");
}

#[test]
fn no_miss_when_last_failure_set() {
    //! A manifest with last_failure set is not fresh.
    let f = Fixture::new();
    f.write_manifest(now() - 1000, json!({ "at": 1, "fingerprint": "x" }));
    assert_no_miss(&f, "rg load_rows src");
}

#[test]
fn no_miss_after_graph_query_in_session() {
    //! A graph query in the same session and project 60 s earlier suppresses the miss.
    let f = Fixture::new();
    f.graph_event(60);
    assert_no_miss(&f, "rg load_rows src");
}

#[test]
fn miss_logged_when_graph_query_is_old() {
    //! A graph query 700 s earlier is outside the window and the miss is logged.
    let f = Fixture::new();
    f.graph_event(700);
    assert_one_miss(&f, "rg load_rows src");
}

#[test]
fn hook_event_written_per_run() {
    //! One pre:bash:dispatcher run writes one hook line to gain-hooks.jsonl.
    let f = Fixture::new();
    let run = f.run(PRE, &json!({ "tool_input": { "command": "ls" } }), &[]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    let hooks = f.events(&f.hooks_ledger());
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0].tool, "hook");
    assert_eq!(hooks[0].kind, PRE);
    assert_eq!(hooks[0].measured.calls, 1);
    assert!(hooks[0].ok);
    assert!(f.events(&f.ledger()).is_empty());
}

#[test]
fn deny_counts_as_catch() {
    //! A permissionDecision deny on stdout records one catch under the dispatcher id.
    let f = Fixture::new();
    let state = TempDir::new("gain-gateguard");
    let payload = json!({
        "tool_name": "Bash",
        "session_id": "gain-deny",
        "tool_input": { "command": "git push --force origin main" },
    });
    let run = f.run(
        PRE,
        &payload,
        &[
            ("ECC_HOOK_PROFILE", "strict"),
            ("GATEGUARD_STATE_DIR", state.path().to_str().unwrap()),
        ],
    );
    assert!(run.stdout.contains("\"deny\""), "{}", run.stdout);
    let catches = f.catches();
    assert_eq!(catches.len(), 1);
    assert_eq!(catches[0].kind, PRE);
}

#[test]
fn exit_2_counts_as_catch() {
    //! Exit code 2 from the dispatcher records one catch and a hook line with ok false.
    let f = Fixture::new();
    let payload = json!({ "tool_input": { "command": "git commit --no-verify -m \"x\"" } });
    let run = f.run(PRE, &payload, &[("ECC_HOOK_PROFILE", "strict")]);
    assert_eq!(run.status, 2, "{}", run.stderr);
    assert_eq!(f.catches().len(), 1);
    let hooks = f.events(&f.hooks_ledger());
    assert_eq!(hooks.len(), 1);
    assert!(!hooks[0].ok);
}

#[test]
fn stop_block_is_not_a_catch() {
    //! decision block on a Stop event is not a catch; on PostToolUse it is.
    let f = Fixture::new();
    let root = f.root().to_string_lossy().into_owned();
    let stop = HookRun {
        id: "stop:evaluate-session",
        event: "Stop",
        us: 5,
        stdout: r#"{"decision":"block","reason":"r"}"#,
        code: 0,
        returned: true,
        cwd: &root,
        session_id: SESSION,
    };
    record_hook(&stop, &f.env());
    assert!(f.catches().is_empty());
    assert_eq!(f.events(&f.hooks_ledger()).len(), 1);
    record_hook(
        &HookRun {
            event: "PostToolUse",
            ..stop
        },
        &f.env(),
    );
    assert_eq!(f.catches().len(), 1);
}

#[test]
fn panic_is_not_a_catch() {
    //! A panicking fail-closed hook exits 2 but records a hook line and no catch.
    let f = Fixture::new();
    let hook = registry::find(PRE).unwrap();
    let broken: fn(&HookCtx) -> HookResult = |_| panic!("boom");
    let input = Input {
        raw: "{}".to_string(),
        truncated: false,
        context: HookContext::default(),
    };
    let run = run_native(hook, broken, &input, 1024, "", &f.env());
    assert_eq!(run.code, 2);
    assert!(run.ran);
    assert!(!run.returned);
    let root = f.root().to_string_lossy().into_owned();
    record_hook(
        &HookRun {
            id: hook.id,
            event: "PreToolUse",
            us: run.us,
            stdout: &run.stdout,
            code: run.code,
            returned: run.returned,
            cwd: &root,
            session_id: "",
        },
        &f.env(),
    );
    assert!(f.catches().is_empty());
    assert_eq!(f.events(&f.hooks_ledger()).len(), 1);
}

#[test]
fn truncated_input_is_not_a_catch() {
    //! A truncation block exits 2 and records nothing at all.
    let f = Fixture::new();
    let payload = json!({ "tool_name": "Bash", "tool_input": { "command": format!("echo {}", "x".repeat(256)) } });
    let run = f.run(PRE, &payload, &[("ECC_HOOK_INPUT_MAX_BYTES", "64")]);
    assert_eq!(run.status, 2, "{}", run.stderr);
    assert!(!f.ledger().exists());
    assert!(!f.hooks_ledger().exists());
}

#[test]
fn session_and_project_from_payload() {
    //! The payload session_id and cwd land in the hook event, cwd mapped to the repo root.
    let f = Fixture::new();
    let sub = f.root().join("src");
    let elsewhere = TempDir::new("gain-elsewhere");
    let payload = json!({
        "tool_name": "Bash",
        "session_id": "payload-session",
        "cwd": sub,
        "tool_input": { "command": "ls" },
    });
    let run = f.run_in(PRE, &payload, elsewhere.path(), &[]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    let hooks = f.events(&f.hooks_ledger());
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0].session_id, "payload-session");
    assert_eq!(hooks[0].project, f.root().to_string_lossy());
}

#[test]
fn missing_cwd_uses_process_cwd() {
    //! Without a payload cwd the project comes from the process cwd.
    let f = Fixture::new();
    let payload = json!({ "tool_name": "Bash", "tool_input": { "command": "ls" } });
    let run = f.run_in(PRE, &payload, &f.root().join("src"), &[]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    let hooks = f.events(&f.hooks_ledger());
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0].project, f.root().to_string_lossy());
    assert_eq!(hooks[0].session_id, "");
}

#[test]
fn ledger_write_failure_keeps_exit_code() {
    //! A ledger path under a regular file changes neither stdout nor the exit code, and adds no stderr line.
    let f = Fixture::new();
    let blocker = f.ledger_dir.path().join("file");
    fs::write(&blocker, "x").unwrap();
    let bad = blocker.join("gain.jsonl");
    let payload = json!({ "tool_input": { "command": "git commit --no-verify -m \"x\"" } });
    for id in [PRE, ASYNC] {
        let input = if id == PRE {
            payload.clone()
        } else {
            f.bash("rg load_rows src")
        };
        let off = run_hook(
            id,
            input.to_string().as_bytes(),
            f.root(),
            f.home.path(),
            &[("ECC_HOOK_PROFILE", "strict")],
        );
        let on = run_hook(
            id,
            input.to_string().as_bytes(),
            f.root(),
            f.home.path(),
            &[
                ("ECC_HOOK_PROFILE", "strict"),
                ("ECC_GAIN", "1"),
                ("ECC_GAIN_LEDGER", bad.to_str().unwrap()),
            ],
        );
        assert_eq!(on.status, off.status, "{id}");
        assert_eq!(on.stdout, off.stdout, "{id}");
        assert!(!on.stderr.contains("[ecc-gain]"), "{id}: {}", on.stderr);
    }
}

#[test]
fn ledger_holds_no_command_text() {
    //! No ledger line holds the command, a symbol, a path below the repo root or the grep words.
    let f = Fixture::new();
    for command in ["rg load_rows src", "cd crates && rg load_rows"] {
        f.grep_bash(command);
    }
    let payload = json!({
        "tool_name": "Bash",
        "session_id": SESSION,
        "cwd": f.root().join("src"),
        "tool_input": { "command": "grep -rn load_rows src" },
    });
    f.run(PRE, &payload, &[]);
    assert!(!f.misses().is_empty());
    let project = ecc_gain::project_of(f.root());
    let mut text = fs::read_to_string(f.ledger()).unwrap();
    text.push_str(&fs::read_to_string(f.hooks_ledger()).unwrap());
    let text = text
        .replace(&format!("\"project\":\"{project}\""), "")
        .replace("\"kind\":\"grep\"", "");
    assert!(!text.contains(&project), "{text}");
    for needle in ["load_rows", "src", "crates"] {
        assert!(!text.contains(needle), "{needle} in {text}");
    }
    let words: Vec<&str> = text.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    assert!(!words.contains(&"rg"), "{text}");
    assert!(!words.contains(&"grep"), "{text}");
}

#[test]
fn gain_disabled_writes_nothing() {
    //! ECC_GAIN=0 with a ledger override creates no ledger file.
    let f = Fixture::new();
    let ledger = f.ledger().to_string_lossy().into_owned();
    let off = [("ECC_GAIN", "0"), ("ECC_GAIN_LEDGER", ledger.as_str())];
    run_hook(
        ASYNC,
        f.bash("rg load_rows src").to_string().as_bytes(),
        f.root(),
        f.home.path(),
        &off,
    );
    run_hook(
        PRE,
        json!({ "tool_input": { "command": "ls" } })
            .to_string()
            .as_bytes(),
        f.root(),
        f.home.path(),
        &off,
    );
    assert_eq!(fs::read_dir(f.ledger_dir.path()).unwrap().count(), 0);
}

#[test]
fn dry_run_records_nothing() {
    //! ECC_DRY_RUN=1 with ECC_GAIN=1 creates no ledger file.
    let f = Fixture::new();
    f.run(ASYNC, &f.bash("rg load_rows src"), &[("ECC_DRY_RUN", "1")]);
    f.run(
        PRE,
        &json!({ "tool_input": { "command": "ls" } }),
        &[("ECC_DRY_RUN", "1")],
    );
    assert_eq!(fs::read_dir(f.ledger_dir.path()).unwrap().count(), 0);
}
