mod support;

use std::cell::Cell;

use ecc_hook::common::js::Json;
use ecc_hook::gateguard::search_evidence::SearchEvidence;
use ecc_hook::gateguard::turn_scan::{scan_current_turn, ReadCall, Search, TurnScan};
use ecc_hook::Env;
use serde_json::{json, Value};
use support::TempDir;

const ROOT: &str = "/proj-search";

fn j(value: Value) -> Json {
    Json::parse(&value.to_string()).unwrap()
}

struct Transcripts {
    dir: TempDir,
    seq: Cell<usize>,
    uuid: Cell<usize>,
}

impl Transcripts {
    fn new() -> Transcripts {
        Transcripts {
            dir: TempDir::new("gateguard-search-evidence"),
            seq: Cell::new(0),
            uuid: Cell::new(0),
        }
    }

    fn next_uuid(&self) -> String {
        self.uuid.set(self.uuid.get() + 1);
        format!("uuid-{}", self.uuid.get())
    }

    fn human(&self, text: &str) -> Value {
        json!({ "type": "user", "uuid": self.next_uuid(), "message": { "role": "user", "content": text } })
    }

    fn tool_use(&self, id: &str, name: &str, input: Value) -> Value {
        json!({
            "type": "assistant",
            "uuid": self.next_uuid(),
            "message": { "id": format!("msg_{id}"), "role": "assistant", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] }
        })
    }

    fn tool_result(&self, id: &str) -> Value {
        json!({
            "type": "user",
            "uuid": self.next_uuid(),
            "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": false, "content": "ok" }] }
        })
    }

    fn search(&self, id: &str, name: &str, input: Value) -> Vec<Value> {
        vec![self.tool_use(id, name, input), self.tool_result(id)]
    }

    fn write(&self, records: &[Value]) -> String {
        self.seq.set(self.seq.get() + 1);
        let file = self.dir.path().join(format!("t-{}.jsonl", self.seq.get()));
        let body: Vec<String> = records.iter().map(Value::to_string).collect();
        std::fs::write(&file, body.join("\n") + "\n").unwrap();
        file.display().to_string()
    }
}

fn data_for(cwd: &str) -> Json {
    j(json!({ "cwd": cwd }))
}

fn search(name: &str, input: Value) -> Search {
    search_in(name, input, "msg_1")
}

fn search_in(name: &str, input: Value, message_id: &str) -> Search {
    Search {
        name: name.to_string(),
        input: j(input),
        calls_ago: 1,
        message_id: Some(message_id.to_string()),
    }
}

fn scan_of(searches: Vec<Search>) -> TurnScan {
    TurnScan {
        searches,
        ..TurnScan::default()
    }
}

struct Fixture {
    evidence: SearchEvidence,
    env: Env,
    data: Json,
}

impl Fixture {
    fn new() -> Fixture {
        Fixture {
            evidence: SearchEvidence::default(),
            env: Env::new(),
            data: data_for(ROOT),
        }
    }

    fn credits(&self, scan: &TurnScan, target: &str, allow_dir: bool) -> bool {
        self.evidence
            .find_crediting_search(Some(scan), target, allow_dir, &self.data, &self.env)
            .is_some()
    }

    fn reason(&self, scan: &TurnScan, target: &str, allow_dir: bool) -> Option<&'static str> {
        self.evidence
            .find_closest_miss(Some(scan), target, allow_dir, &self.data, &self.env)
            .map(|m| m.reason)
    }
}

#[test]
fn credits_by_glob_literal_prefix_directory_and_stem_folding_case_only_for_windows_paths() {
    let t = Transcripts::new();
    let f = Fixture::new();
    let boundary = t.human("go");
    let boundary_uuid = boundary["uuid"].as_str().unwrap().to_string();
    let mut records = vec![t.human("old"), boundary];
    records.extend(t.search("toolu_u1", "Glob", json!({ "pattern": "**/*.md" })));
    records.push(t.tool_use("toolu_u2", "Grep", json!({ "pattern": "pending" })));
    let scan = scan_current_turn(&t.write(&records), "").unwrap();
    assert_eq!(
        scan.turn_id.as_deref(),
        Some(boundary_uuid.as_str()),
        "turnId is the boundary uuid"
    );
    let listed: Vec<(&str, usize)> = scan
        .searches
        .iter()
        .map(|s| (s.name.as_str(), s.calls_ago))
        .collect();
    assert_eq!(listed, vec![("Glob", 2)]);
    let missing = t.dir.path().join("missing.jsonl");
    assert!(scan_current_turn(&missing.display().to_string(), "").is_none());
    assert!(
        !f.credits(&scan, &format!("{ROOT}/new-notes.md"), true),
        "Glob **/*.md gives no dir credit"
    );
    let mut docs = vec![t.human("go")];
    docs.extend(t.search("toolu_u3", "Glob", json!({ "pattern": "docs/*.md" })));
    docs.push(t.tool_use("toolu_u4", "Grep", json!({ "pattern": "x" })));
    let docs_scan = scan_current_turn(&t.write(&docs), "").unwrap();
    assert!(
        f.credits(&docs_scan, &format!("{ROOT}/docs/new-notes.md"), true),
        "Glob literal prefix names the dir"
    );
    assert!(
        !f.credits(&docs_scan, &format!("{ROOT}/docs/sub/new-notes.md"), true),
        "not a subdirectory"
    );
    assert!(
        !f.credits(&scan, &format!("{ROOT}/new-notes.md"), false),
        "Edit needs a stem match"
    );
    assert!(f
        .evidence
        .find_crediting_search(None, &format!("{ROOT}/x.md"), true, &f.data, &f.env)
        .is_none());
    let win_scan = scan_of(vec![search_in(
        "LS",
        json!({ "path": "C:\\Proj\\Src" }),
        "msg_w",
    )]);
    assert!(
        f.evidence
            .find_crediting_search(
                Some(&win_scan),
                "c:/proj/src/new_file.js",
                true,
                &data_for("C:\\proj"),
                &f.env
            )
            .is_some(),
        "win32 dir match folds case"
    );
    let posix_scan = scan_of(vec![search_in(
        "LS",
        json!({ "path": "/Proj/Src" }),
        "msg_p",
    )]);
    assert!(
        f.evidence
            .find_crediting_search(
                Some(&posix_scan),
                "/proj/src/new_file.js",
                true,
                &data_for("/proj"),
                &f.env
            )
            .is_none(),
        "posix is case-sensitive"
    );
}

#[test]
fn find_closest_miss_reports_a_reason_code_for_the_nearest_non_qualifying_search() {
    let f = Fixture::new();
    let target = format!("{ROOT}/src/widget_factory.py");
    let reason = |scan: TurnScan| f.reason(&scan, &target, false);
    assert_eq!(
        reason(scan_of(vec![search(
            "Grep",
            json!({ "pattern": "widget_factory", "path": format!("{ROOT}/docs") })
        )])),
        Some("out-of-scope")
    );
    assert_eq!(
        reason(scan_of(vec![search(
            "Grep",
            json!({ "pattern": "widget_factory", "glob": "!*.py" })
        )])),
        Some("excluded")
    );
    assert_eq!(
        reason(scan_of(vec![search(
            "Grep",
            json!({ "pattern": "widget_factory", "glob": "*.md" })
        )])),
        Some("excluded"),
        "include globs that miss"
    );
    let same_batch = TurnScan {
        newest_message_id: Some("msg_b".to_string()),
        ..scan_of(vec![search_in(
            "Grep",
            json!({ "pattern": "widget_factory" }),
            "msg_b",
        )])
    };
    assert_eq!(reason(same_batch), Some("same-batch"));
    assert_eq!(
        reason(scan_of(vec![search(
            "Bash",
            json!({ "command": "git diff | grep widget_factory" })
        )])),
        Some("stdin-only")
    );
    assert_eq!(
        reason(scan_of(vec![search(
            "Bash",
            json!({ "command": "cat src/widget_factory.py" })
        )])),
        Some("not-a-search")
    );
    let reads = TurnScan {
        reads: vec![ReadCall {
            name: "Read".to_string(),
            path: "src/widget_factory.py".to_string(),
            calls_ago: 1,
        }],
        ..TurnScan::default()
    };
    assert_eq!(reason(reads), Some("not-a-search"));
    assert_eq!(
        f.reason(
            &scan_of(vec![search("Grep", json!({ "pattern": "index" }))]),
            &format!("{ROOT}/src/index.py"),
            false
        ),
        Some("generic-stem")
    );
    assert_eq!(
        reason(scan_of(vec![search(
            "Grep",
            json!({ "pattern": "unrelated" })
        )])),
        None
    );
    assert_eq!(
        reason(scan_of(vec![search(
            "Grep",
            json!({ "pattern": "widget_factory" })
        )])),
        None,
        "a crediting search is not a miss"
    );
    assert_eq!(
        f.reason(
            &scan_of(vec![search("LS", json!({ "path": format!("{ROOT}/src") }))]),
            &format!("{ROOT}/src/brand_new.py"),
            true
        ),
        None,
        "dir credit is not a miss"
    );
    assert_eq!(
        reason(scan_of(vec![
            search(
                "Grep",
                json!({ "pattern": "widget_factory", "path": format!("{ROOT}/docs") })
            ),
            search(
                "Grep",
                json!({ "pattern": "widget_factory", "glob": "!*.py" })
            ),
        ])),
        Some("excluded"),
        "excluded outranks out-of-scope"
    );
    let miss = f
        .evidence
        .find_closest_miss(
            Some(&scan_of(vec![search(
                "Grep",
                json!({ "pattern": "widget_factory", "path": format!("{ROOT}/docs") }),
            )])),
            &target,
            false,
            &f.data,
            &f.env,
        )
        .unwrap();
    assert_eq!((miss.name.as_str(), miss.reason), ("Grep", "out-of-scope"));
    assert!(miss.detail.contains("widget_factory"));
    let nameless = Search {
        name: "Grep".to_string(),
        input: Json::Null,
        calls_ago: 1,
        message_id: None,
    };
    let empty_read = TurnScan {
        reads: vec![ReadCall {
            name: "Read".to_string(),
            path: String::new(),
            calls_ago: 1,
        }],
        ..TurnScan::default()
    };
    for bad in [TurnScan::default(), scan_of(vec![nameless]), empty_read] {
        assert_eq!(reason(bad), None);
    }
    assert!(f
        .evidence
        .find_closest_miss(None, &target, false, &f.data, &f.env)
        .is_none());
    let elsewhere = scan_of(vec![search(
        "Grep",
        json!({ "pattern": "widget_factory", "path": "/elsewhere" }),
    )]);
    assert!(f
        .evidence
        .find_closest_miss(Some(&elsewhere), "", false, &f.data, &f.env)
        .is_none());
}

#[test]
fn a_test_target_is_credited_by_its_module_stem_once_the_test_affix_is_stripped() {
    let f = Fixture::new();
    let credits =
        |s: Search, file: &str| f.credits(&scan_of(vec![s]), &format!("{ROOT}/{file}"), false);
    assert!(
        credits(
            search(
                "Bash",
                json!({ "command": "rg -n \"tokenizer\" src tests" })
            ),
            "tests/parser/tokenizer.test.js"
        ),
        ".test"
    );
    assert!(
        credits(
            search(
                "Grep",
                json!({ "pattern": "tokenizer", "path": format!("{ROOT}/tests") })
            ),
            "tests/parser/tokenizer.spec.ts"
        ),
        ".spec"
    );
    assert!(
        credits(
            search("Grep", json!({ "pattern": "widget_factory" })),
            "tests/test_widget_factory.py"
        ),
        "test_ prefix"
    );
    assert!(
        credits(
            search("Grep", json!({ "pattern": "widget_factory" })),
            "pkg/widget_factory_test.py"
        ),
        "_test.py suffix"
    );
    assert!(
        credits(
            search("Grep", json!({ "pattern": "codec" })),
            "internal/codec/codec_test.go"
        ),
        "_test.go suffix"
    );
    assert!(
        credits(
            search("Grep", json!({ "pattern": "tokenizer.test" })),
            "tests/parser/tokenizer.test.js"
        ),
        "the full stem still names it"
    );
}

#[test]
fn stripped_test_stems_keep_the_generic_length_word_boundary_and_scope_rules() {
    let f = Fixture::new();
    let credits =
        |s: Search, file: &str| f.credits(&scan_of(vec![s]), &format!("{ROOT}/{file}"), false);
    let grep = |input: Value| search("Grep", input);
    assert!(
        !credits(grep(json!({ "pattern": "index" })), "tests/index.test.js"),
        "index is generic"
    );
    assert!(
        !credits(grep(json!({ "pattern": "app" })), "src/app.spec.ts"),
        "app is generic"
    );
    assert!(
        !credits(grep(json!({ "pattern": "util" })), "tests/test_util.py"),
        "util is generic"
    );
    assert!(
        !credits(grep(json!({ "pattern": "main" })), "cmd/main_test.go"),
        "main is generic"
    );
    assert!(
        !credits(grep(json!({ "pattern": "abc" })), "tests/abc.test.js"),
        "too short"
    );
    assert!(
        !credits(
            grep(json!({ "pattern": "tokenizers" })),
            "tests/tokenizer.test.js"
        ),
        "word boundary"
    );
    assert!(
        !credits(
            grep(json!({ "pattern": "tokenizer", "path": format!("{ROOT}/src") })),
            "tests/tokenizer.test.js"
        ),
        "scope"
    );
    assert!(
        !credits(
            grep(json!({ "pattern": "tokenizer", "glob": "!*.test.js" })),
            "tests/tokenizer.test.js"
        ),
        "excluded"
    );
    assert!(
        !credits(
            grep(json!({ "pattern": "x", "glob": "!tokenizer*" })),
            "tests/tokenizer.test.js"
        ),
        "exclusion names the stem"
    );
    assert!(
        !credits(
            grep(json!({ "pattern": "widget" })),
            "tests/widget.test.test.js"
        ),
        "one affix only"
    );
    assert!(
        !credits(grep(json!({ "pattern": "helpers" })), "src/test_helpers.js"),
        "test_ prefix only for Python"
    );
    assert!(
        !credits(grep(json!({ "pattern": "widget" })), "src/widget_test.js"),
        "_test suffix only for Python and Go"
    );
    assert!(
        !credits(
            grep(json!({ "pattern": "tokenizer" })),
            "skills/tokenizer.test.md"
        ),
        "instruction targets keep the full stem"
    );
    assert_eq!(
        f.reason(
            &scan_of(vec![grep(json!({ "pattern": "index" }))]),
            &format!("{ROOT}/tests/index.test.js"),
            false
        ),
        Some("generic-stem")
    );
}

fn label(name: &str, input: &Value) -> String {
    format!("{name} {input}")
}

#[test]
fn a_type_extension_or_path_pattern_that_misses_the_target_stops_its_stem_from_crediting() {
    let f = Fixture::new();
    let target = format!("{ROOT}/src/parser/tokenizer.js");
    let missing = [
        ("Bash", json!({ "command": "rg -t py tokenizer src" })),
        ("Bash", json!({ "command": "rg -T js tokenizer src" })),
        (
            "Bash",
            json!({ "command": "rg --type-not js tokenizer src" }),
        ),
        ("Bash", json!({ "command": "fd -e py tokenizer src" })),
        ("Grep", json!({ "pattern": "tokenizer", "type": "py" })),
        ("Glob", json!({ "pattern": "**/tokenizer.py" })),
        ("Bash", json!({ "command": "rg tokenizer src/*.py" })),
        (
            "Bash",
            json!({ "command": "grep -rn tokenizer src/**/*.py" }),
        ),
        ("Bash", json!({ "command": "git grep tokenizer -- '*.py'" })),
        ("Bash", json!({ "command": "git ls-files '*tokenizer.py'" })),
    ];
    for (name, input) in missing {
        let scan = scan_of(vec![search(name, input.clone())]);
        assert!(!f.credits(&scan, &target, false), "{}", label(name, &input));
        assert_eq!(
            f.reason(&scan, &target, false),
            Some("excluded"),
            "{}",
            label(name, &input)
        );
    }
    let covering = [
        ("Bash", json!({ "command": "rg -t js tokenizer src" })),
        ("Bash", json!({ "command": "fd -e js tokenizer src" })),
        ("Grep", json!({ "pattern": "tokenizer", "type": "js" })),
        ("Glob", json!({ "pattern": "**/tokenizer*" })),
        ("Glob", json!({ "pattern": "src/**/*tokenizer*" })),
        ("Bash", json!({ "command": "rg tokenizer src/*" })),
        ("Bash", json!({ "command": "rg tokenizer lib/*.py src" })),
        ("Bash", json!({ "command": "git grep tokenizer -- '*.js'" })),
        (
            "Bash",
            json!({ "command": "git grep tokenizer -- 'src/*.js'" }),
        ),
    ];
    for (name, input) in covering {
        assert!(
            f.credits(&scan_of(vec![search(name, input.clone())]), &target, false),
            "{}",
            label(name, &input)
        );
    }
}

#[test]
fn a_search_confined_to_the_target_file_name_is_a_lookup_not_a_search() {
    let f = Fixture::new();
    let target = format!("{ROOT}/src/parser/tokenizer.js");
    let lookups = [
        ("Glob", json!({ "pattern": "**/tokenizer.js" })),
        ("Glob", json!({ "pattern": "src/**/tokenizer.js" })),
        (
            "Grep",
            json!({ "pattern": "tokenizer", "glob": "tokenizer.js" }),
        ),
        (
            "Grep",
            json!({ "pattern": "tokenizer", "glob": "**/tokenizer.js" }),
        ),
        ("Bash", json!({ "command": "find src -name tokenizer.js" })),
        (
            "Bash",
            json!({ "command": "rg -g tokenizer.js tokenizer src" }),
        ),
        (
            "Bash",
            json!({ "command": "rg -t js -g tokenizer.js tokenizer src" }),
        ),
        (
            "Grep",
            json!({ "pattern": "tokenizer", "type": "js", "glob": "tokenizer.js" }),
        ),
        (
            "Bash",
            json!({ "command": "rg --files -g tokenizer.js src" }),
        ),
        (
            "Bash",
            json!({ "command": "rg tokenizer src/**/tokenizer.js" }),
        ),
    ];
    for (name, input) in lookups {
        let scan = scan_of(vec![search(name, input.clone())]);
        assert!(!f.credits(&scan, &target, false), "{}", label(name, &input));
        assert_eq!(
            f.reason(&scan, &target, false),
            Some("lookup"),
            "{}",
            label(name, &input)
        );
    }
    let searches = [
        ("Glob", json!({ "pattern": "**/tokenizer.*" })),
        ("Bash", json!({ "command": "find src -name 'tokenizer.*'" })),
        (
            "Bash",
            json!({ "command": "rg -g tokenizer.js -g '*.ts' tokenizer src" }),
        ),
    ];
    for (name, input) in searches {
        assert!(
            f.credits(&scan_of(vec![search(name, input.clone())]), &target, false),
            "{}",
            label(name, &input)
        );
    }
    let test_target = format!("{ROOT}/tests/parser/tokenizer.test.js");
    let lookup_of_module = scan_of(vec![search(
        "Glob",
        json!({ "pattern": "**/tokenizer.js" }),
    )]);
    assert!(
        !f.credits(&lookup_of_module, &test_target, false),
        "a Glob of the module never listed its test"
    );
    assert_eq!(
        f.reason(&lookup_of_module, &test_target, false),
        Some("excluded")
    );
}

#[test]
fn powershell_single_quoted_backslash_filters_preserve_inclusion_and_exclusion_scope() {
    let evidence = SearchEvidence::default();
    let env = Env::new();
    let target = r"C:\repo\src\lexer\handler.py";
    let data = data_for(r"C:\repo");
    let ps = |command: &str| scan_of(vec![search("PowerShell", json!({ "command": command }))]);
    for command in [r"rg -g 'src\lexer\*.py' handler .", r"rg handler src\lexer"] {
        assert!(
            evidence
                .find_crediting_search(Some(&ps(command)), target, false, &data, &env)
                .is_some(),
            "{command}"
        );
    }
    let scan = ps(r"rg -g '!src\lexer\*.py' handler .");
    assert!(evidence
        .find_crediting_search(Some(&scan), target, false, &data, &env)
        .is_none());
    assert_eq!(
        evidence
            .find_closest_miss(Some(&scan), target, false, &data, &env)
            .map(|m| m.reason),
        Some("excluded")
    );
    let ambiguous = ps(r"rg -g 'src''\lexer\*.py' handler .");
    assert!(
        evidence
            .find_crediting_search(Some(&ambiguous), target, false, &data, &env)
            .is_none(),
        "unsupported PowerShell literal-apostrophe syntax must never credit a different path"
    );
}
