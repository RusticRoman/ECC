mod support;

use std::cell::Cell;

use ecc_hook::common::js::Json;
use ecc_hook::gateguard::turn_scan::{
    create_turn_scanner, current_turn_id, excluded_batch_id, is_compaction_boundary,
    is_error_tool_result, is_tool_result_record, pending_tool_use_id, scan_current_turn,
    searches_may_name_target, transcript_path_for, ReadCall, Search, TurnScan,
};
use ecc_hook::Env;
use serde_json::{json, Value};
use support::TempDir;

fn j(value: &Value) -> Json {
    Json::parse(&value.to_string()).unwrap()
}

fn merged(mut base: Value, extra: Value) -> Value {
    if let (Some(target), Value::Object(extra)) = (base.as_object_mut(), extra) {
        target.extend(extra);
    }
    base
}

struct Fixtures {
    dir: TempDir,
    seq: Cell<usize>,
    uuid: Cell<usize>,
}

impl Fixtures {
    fn new() -> Fixtures {
        Fixtures {
            dir: TempDir::new("gateguard-turn-scan"),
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

    fn human_with(&self, text: &str, extra: Value) -> Value {
        merged(self.human(text), extra)
    }

    fn tool_use(&self, id: &str, name: &str, input: Value) -> Value {
        json!({
            "type": "assistant",
            "uuid": self.next_uuid(),
            "message": { "id": format!("msg_{id}"), "role": "assistant", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] }
        })
    }

    fn tool_result(&self, id: &str, is_error: bool) -> Value {
        json!({
            "type": "user",
            "uuid": self.next_uuid(),
            "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": is_error, "content": "ok" }] }
        })
    }

    fn search(&self, id: &str, name: &str, input: Value) -> Vec<Value> {
        vec![self.tool_use(id, name, input), self.tool_result(id, false)]
    }

    fn filler(&self, prefix: &str) -> Vec<Value> {
        let mut records = Vec::new();
        for i in 0..40 {
            let id = format!("toolu_{prefix}{i}");
            records.push(self.tool_use(&id, "Bash", json!({ "command": "npm test" })));
            records.push(json!({
                "type": "user",
                "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id, "content": "y".repeat(10 * 1024) }] }
            }));
        }
        records
    }

    fn pending_id(&self) -> String {
        format!("toolu_pending_{}", self.seq.get())
    }

    fn write_lines(&self, mut lines: Vec<String>, pending: bool) -> String {
        self.seq.set(self.seq.get() + 1);
        let seq = self.seq.get();
        if pending {
            let record = json!({
                "type": "assistant",
                "uuid": self.next_uuid(),
                "message": { "id": format!("msg_pending_{seq}"), "role": "assistant", "content": [{ "type": "tool_use", "id": format!("toolu_pending_{seq}"), "name": "Edit", "input": {} }] }
            });
            lines.push(record.to_string());
        }
        let file = self.dir.path().join(format!("t-{seq}.jsonl"));
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        file.display().to_string()
    }

    fn write(&self, records: &[Value]) -> String {
        self.write_lines(records.iter().map(Value::to_string).collect(), true)
    }

    fn write_done(&self, records: &[Value]) -> String {
        self.write_lines(records.iter().map(Value::to_string).collect(), false)
    }
}

fn scan(path: &str) -> TurnScan {
    scan_current_turn(path, "").unwrap()
}

fn stamp(records: Vec<Value>, prompt_id: &str) -> Vec<Value> {
    records
        .into_iter()
        .map(|r| {
            if r["type"] == "user" {
                merged(r, json!({ "promptId": prompt_id }))
            } else {
                r
            }
        })
        .collect()
}

fn names(scan: &TurnScan) -> Vec<&str> {
    scan.searches.iter().map(|s| s.name.as_str()).collect()
}

fn uuid_of(record: &Value) -> String {
    record["uuid"].as_str().unwrap().to_string()
}

fn is_hash_id(id: Option<&str>) -> bool {
    id.and_then(|id| id.strip_prefix("h:")).is_some_and(|hex| {
        hex.len() == 16
            && hex
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

#[test]
fn boundary_in_window_with_prompt_id_gives_that_prompt_id_as_turn_id() {
    let f = Fixtures::new();
    let mut records = vec![
        f.human_with("old", json!({ "promptId": "prompt-old" })),
        f.human_with("now", json!({ "promptId": "prompt-now" })),
    ];
    records.extend(stamp(
        f.search("toolu_pid1", "Grep", json!({ "pattern": "widget_factory" })),
        "prompt-now",
    ));
    assert_eq!(
        scan(&f.write(&records)).turn_id.as_deref(),
        Some("prompt-now")
    );
    let overlong = f.human_with("x", json!({ "promptId": "p".repeat(129) }));
    assert_eq!(
        scan(&f.write(std::slice::from_ref(&overlong))).turn_id,
        Some(uuid_of(&overlong)),
        "overlong promptId ignored"
    );
}

#[test]
fn records_without_prompt_id_keep_the_uuid_hash_or_null_turn_id() {
    let f = Fixtures::new();
    let boundary = f.human("now");
    assert_eq!(
        scan(&f.write(std::slice::from_ref(&boundary))).turn_id,
        Some(uuid_of(&boundary))
    );
    let no_uuid =
        f.write(&[json!({ "type": "user", "message": { "role": "user", "content": "x" } })]);
    assert!(is_hash_id(scan(&no_uuid).turn_id.as_deref()));
    let mut clipped = vec![f.human("long ago")];
    clipped.extend(f.filler("nopid"));
    assert_eq!(
        scan(&f.write(&clipped)).turn_id,
        None,
        "clipped window without promptId"
    );
}

#[test]
fn compaction_summary_and_compact_boundary_records_start_a_turn() {
    let f = Fixtures::new();
    let mut pre = vec![f.human("orig task")];
    pre.extend(f.search("toolu_c1", "Grep", json!({ "pattern": "payment" })));
    let summary = json!({ "type": "user", "uuid": f.next_uuid(), "isCompactSummary": true, "message": { "role": "user", "content": "Summary" } });
    let mut with_summary = pre.clone();
    with_summary.push(summary.clone());
    let after_summary = scan(&f.write_done(&with_summary));
    assert_eq!(after_summary.turn_id, Some(uuid_of(&summary)));
    assert!(
        after_summary.searches.is_empty(),
        "searches before compaction do not count"
    );
    let mut with_marker = pre.clone();
    with_marker.push(json!({ "type": "system", "uuid": "cb-1", "subtype": "compact_boundary" }));
    let marker = scan(&f.write_done(&with_marker));
    assert_eq!(marker.turn_id.as_deref(), Some("cb-1"));
    assert!(marker.searches.is_empty());
    assert!(
        !is_compaction_boundary(&j(&merged(summary, json!({ "isSidechain": true })))),
        "sidechain summaries are ignored"
    );
}

#[test]
fn meta_and_sidechain_user_records_are_not_boundaries_and_tool_result_records_are_not_either() {
    let f = Fixtures::new();
    let boundary = f.human("go");
    let mut records = vec![boundary.clone()];
    records.extend(f.search("toolu_m1", "Grep", json!({ "pattern": "alpha" })));
    records.push(f.human_with("meta note", json!({ "isMeta": true })));
    records.push(f.human_with("side prompt", json!({ "isSidechain": true })));
    let result = scan(&f.write_done(&records));
    assert_eq!(result.turn_id, Some(uuid_of(&boundary)));
    assert_eq!(names(&result), vec!["Grep"]);
    assert!(is_tool_result_record(&j(&f.tool_result("x", false))));
    assert!(!is_tool_result_record(&j(&f.human("x"))));
}

#[test]
fn a_search_qualifies_only_with_a_paired_non_error_unique_result() {
    let f = Fixtures::new();
    let mut records = vec![f.human("go")];
    records.extend(f.search("toolu_ok", "Grep", json!({ "pattern": "ok" })));
    records.push(f.tool_use("toolu_noresult", "Grep", json!({ "pattern": "pending" })));
    records.push(f.tool_use("toolu_err", "Grep", json!({ "pattern": "err" })));
    records.push(f.tool_result("toolu_err", true));
    records.extend(f.search("toolu_dup", "Glob", json!({ "pattern": "a/*" })));
    records.extend(f.search("toolu_dup", "Glob", json!({ "pattern": "b/*" })));
    records.extend(f.search("toolu_read", "Read", json!({ "file_path": "/x.js" })));
    let result = scan(&f.write_done(&records));
    let patterns: Vec<&str> = result
        .searches
        .iter()
        .filter_map(|s| s.input.get("pattern")?.as_str())
        .collect();
    assert_eq!(patterns, vec!["ok"]);
}

#[test]
fn error_results_are_recognised_without_a_boolean_is_error() {
    assert!(is_error_tool_result(&j(&json!({ "is_error": true }))));
    assert!(is_error_tool_result(&j(&json!({ "is_error": "true" }))));
    assert!(is_error_tool_result(&j(
        &json!({ "content": "  <tool_use_error>denied</tool_use_error>" })
    )));
    assert!(is_error_tool_result(&j(
        &json!({ "content": [{ "type": "text", "text": "<tool_use_error>x" }] })
    )));
    assert!(!is_error_tool_result(&j(
        &json!({ "is_error": false, "content": "found 3 files" })
    )));
}

#[test]
fn calls_ago_counts_back_from_the_newest_call_skipping_the_pending_call() {
    let f = Fixtures::new();
    let mut records = vec![f.human("go")];
    records.extend(f.search("toolu_a", "Grep", json!({ "pattern": "a" })));
    records.extend(f.search("toolu_b", "Bash", json!({ "command": "ls" })));
    let path = f.write(&records);
    let result = scan_current_turn(&path, &f.pending_id()).unwrap();
    let listed: Vec<(&str, usize)> = result
        .searches
        .iter()
        .map(|s| (s.name.as_str(), s.calls_ago))
        .collect();
    assert_eq!(listed, vec![("Bash", 1), ("Grep", 2)]);
    assert_eq!(result.shell_commands, vec!["ls".to_string()]);
}

fn read_call(path: &str, calls_ago: usize) -> ReadCall {
    ReadCall {
        name: "Read".to_string(),
        path: path.to_string(),
        calls_ago,
    }
}

#[test]
fn the_scan_lists_the_turn_read_calls_newest_first_skipping_the_pending_call() {
    let f = Fixtures::new();
    let mut records = vec![
        f.human("go"),
        f.tool_use("toolu_r1", "Read", json!({ "file_path": "src/a.js" })),
        f.tool_result("toolu_r1", false),
    ];
    records.extend(f.search("toolu_g", "Grep", json!({ "pattern": "a" })));
    records.push(f.tool_use("toolu_r2", "Read", json!({ "file_path": "src/b.js" })));
    records.push(f.tool_result("toolu_r2", false));
    records.push(f.tool_use("toolu_r3", "Read", json!({ "file_path": 42 })));
    let path = f.write(&records);
    let result = scan_current_turn(&path, &f.pending_id()).unwrap();
    assert_eq!(
        result.reads,
        vec![read_call("src/b.js", 2), read_call("src/a.js", 4)]
    );
    assert_eq!(names(&result), vec!["Grep"], "reads are never searches");
    let before = f.write(&[
        f.tool_use("toolu_r0", "Read", json!({ "file_path": "x" })),
        f.tool_result("toolu_r0", false),
        f.human("next"),
    ]);
    assert!(
        scan(&before).reads.is_empty(),
        "reads before the turn are not listed"
    );
}

#[test]
fn no_transcript_a_directory_or_a_whole_file_without_a_boundary_gives_no_searches() {
    let f = Fixtures::new();
    assert!(scan_current_turn("", "").is_none());
    assert!(scan_current_turn(
        &f.dir.path().join("missing.jsonl").display().to_string(),
        ""
    )
    .is_none());
    assert!(scan_current_turn(&f.dir.path().display().to_string(), "").is_none());
    let no_boundary = scan(&f.write_done(&f.search("toolu_nb", "Grep", json!({ "pattern": "x" }))));
    assert!(no_boundary.searches.is_empty());
    assert_eq!(no_boundary.turn_id, None);
}

#[test]
fn boundary_in_window_uses_the_boundary_record_own_prompt_id_not_a_newer_record() {
    let f = Fixtures::new();
    let late = merged(
        f.tool_result("toolu_n3a", false),
        json!({ "promptId": "P1" }),
    );
    let path = f.write(&[
        f.human_with("one", json!({ "promptId": "P1" })),
        f.human_with("two", json!({ "promptId": "P2" })),
        f.tool_use("toolu_n3a", "Bash", json!({ "command": "true" })),
        late,
    ]);
    assert_eq!(
        scan(&path).turn_id.as_deref(),
        Some("P2"),
        "late tool_result stamped with the previous promptId"
    );
    let no_pid = f.human("two");
    let path = f.write(&[
        no_pid.clone(),
        f.tool_use("toolu_n3b", "Bash", json!({ "command": "true" })),
        merged(
            f.tool_result("toolu_n3b", false),
            json!({ "promptId": "P9" }),
        ),
    ]);
    assert_eq!(
        scan(&path).turn_id,
        Some(uuid_of(&no_pid)),
        "boundary without promptId falls back to its uuid"
    );
}

#[test]
fn clipped_window_without_a_boundary_gives_a_prompt_id_only_when_all_user_records_agree() {
    let f = Fixtures::new();
    let mut agree = vec![f.human_with("long ago", json!({ "promptId": "PA" }))];
    let mut tail = f.filler("agree");
    tail.extend(f.search("toolu_agree", "Grep", json!({ "pattern": "payment" })));
    agree.extend(stamp(tail, "PA"));
    let agree_scan = scan(&f.write(&agree));
    assert_eq!(agree_scan.turn_id.as_deref(), Some("PA"));
    assert!(
        agree_scan.searches.iter().any(|s| s.name == "Grep"),
        "agreeing clipped window still credits"
    );

    let mixed = f.filler("mixed");
    let mut disagree = vec![f.human_with("long ago", json!({ "promptId": "PA" }))];
    disagree.extend(stamp(mixed[..60].to_vec(), "PA"));
    let mut rest = mixed[60..].to_vec();
    rest.extend(f.search("toolu_dis", "Grep", json!({ "pattern": "payment" })));
    disagree.extend(stamp(rest, "PB"));
    let disagree_scan = scan(&f.write(&disagree));
    assert_eq!(disagree_scan.turn_id, None, "two promptIds in the window");
    assert!(
        disagree_scan.searches.is_empty(),
        "unattributable clipped window gives no credit"
    );

    let mut meta_new = vec![f.human_with("long ago", json!({ "promptId": "PA" }))];
    let mut tail = f.filler("meta");
    tail.extend(f.search("toolu_meta", "Grep", json!({ "pattern": "payment" })));
    meta_new.extend(stamp(tail, "PA"));
    meta_new.push(json!({ "type": "user", "uuid": f.next_uuid(), "isMeta": true, "promptId": "PN", "message": { "role": "user", "content": "<command-message>" } }));
    let meta_scan = scan(&f.write(&meta_new));
    assert_eq!(
        meta_scan.turn_id, None,
        "a meta record from another prompt also disagrees"
    );
    assert!(
        meta_scan.searches.is_empty(),
        "previous-turn search behind an unrecognised turn start is not credited"
    );

    let mut partial = vec![f.human_with("long ago", json!({ "promptId": "PA" }))];
    partial.extend(f.filler("partial").into_iter().enumerate().map(|(i, r)| {
        if r["type"] == "user" && i > 70 {
            merged(r, json!({ "promptId": "PA" }))
        } else {
            r
        }
    }));
    assert_eq!(
        scan(&f.write(&partial)).turn_id.as_deref(),
        Some("PA"),
        "records without a promptId do not disagree"
    );
}

const MALFORMED_RECORDS: [&str; 11] = [
    r#"{"type":"assistant"}"#,
    r#"{"type":"assistant","message":null}"#,
    r#"{"type":"assistant","message":"str"}"#,
    r#"{"type":"assistant","message":{"content":"str"}}"#,
    r#"{"type":"assistant","message":{"content":[null,5,"x",{"type":"tool_use"}]}}"#,
    r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"q","content":{"toString":1}}]}}"#,
    r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"q","content":[null,{"type":"text","text":5}]}]}}"#,
    "null",
    "5",
    r#""str""#,
    "[]",
];

fn malformed_inputs() -> Vec<Json> {
    [
        "null",
        "0",
        "1",
        r#""""#,
        r#""x""#,
        "[]",
        "{}",
        r#"{"message":null}"#,
        r#"{"message":"str"}"#,
        r#"{"type":"assistant"}"#,
        r#"{"type":"user","message":{"content":{}}}"#,
        r#"{"cwd":5}"#,
        r#"{"tool_use_id":5}"#,
        r#"{"batchIds":null,"newestMessageId":5}"#,
        r#"{"searches":null}"#,
    ]
    .iter()
    .map(|text| Json::parse(text).unwrap())
    .collect()
}

#[test]
fn every_exported_function_tolerates_malformed_inputs_without_panicking() {
    let env = Env::new();
    let empty = TurnScan::default();
    for input in malformed_inputs() {
        transcript_path_for(&input, &env);
        pending_tool_use_id(&input);
        is_compaction_boundary(&input);
        is_tool_result_record(&input);
        is_error_tool_result(&input);
        excluded_batch_id(None, &input);
        excluded_batch_id(Some(&empty), &input);
        create_turn_scanner(&input, &env).get();
        for text in [input.as_str().unwrap_or(""), "src/widget.py", ""] {
            searches_may_name_target(Some(&empty), text);
            scan_current_turn(text, text);
        }
    }
    assert_eq!(current_turn_id(None), None);
}

#[test]
fn scan_current_turn_skips_each_malformed_record_and_keeps_the_rest_of_the_turn() {
    let f = Fixtures::new();
    let to_lines = |records: Vec<Value>, bad: &str| {
        let mut lines: Vec<String> = records.iter().map(Value::to_string).collect();
        lines.push(bad.to_string());
        lines
    };
    for bad in MALFORMED_RECORDS {
        let mut records = vec![f.human_with("go", json!({ "promptId": "PM" }))];
        records.extend(f.search("toolu_m1", "Grep", json!({ "pattern": "payment" })));
        let path = f.write_lines(to_lines(records, bad), true);
        let result = scan_current_turn(&path, &f.pending_id())
            .unwrap_or_else(|| panic!("{bad}: scan result"));
        assert_eq!(result.turn_id.as_deref(), Some("PM"), "{bad}: turn id");
        assert_eq!(names(&result), vec!["Grep"], "{bad}: search kept");
    }
    for bad in [
        r#"{"type":"user"}"#,
        r#"{"type":"user","message":null}"#,
        r#"{"type":"user","message":{"content":{}}}"#,
    ] {
        let mut records = vec![f.human_with("go", json!({ "promptId": "PM" }))];
        records.extend(f.search("toolu_m2", "Grep", json!({ "pattern": "payment" })));
        let path = f.write_lines(to_lines(records, bad), true);
        let result = scan_current_turn(&path, &f.pending_id()).unwrap();
        assert!(
            result
                .turn_id
                .as_deref()
                .is_some_and(|id| id.starts_with("h:")),
            "{bad}: boundary turn id"
        );
        assert!(
            result.searches.is_empty(),
            "{bad}: searches before it do not count"
        );
    }
}

#[test]
fn excluded_batch_id_is_the_pending_call_message_when_located_else_the_newest_message() {
    let f = Fixtures::new();
    let mut records = vec![f.human("go")];
    records.extend(f.search("toolu_s1", "Grep", json!({ "pattern": "a" })));
    let path = f.write(&records);
    let pending_id = f.pending_id();
    let result = scan_current_turn(&path, &pending_id).unwrap();
    let pending_message = format!("msg_pending_{}", f.seq.get());
    assert_eq!(
        excluded_batch_id(Some(&result), &j(&json!({ "tool_use_id": pending_id }))),
        Some(pending_message.clone())
    );
    assert_eq!(
        excluded_batch_id(Some(&result), &j(&json!({}))),
        result.newest_message_id
    );
    assert_eq!(
        excluded_batch_id(
            Some(&result),
            &j(&json!({ "tool_use_id": "toolu_unknown" }))
        ),
        Some(pending_message),
        "unknown id: newest message"
    );
}

#[test]
fn create_turn_scanner_reads_the_transcript_once_and_current_turn_id_guards_the_shape() {
    let f = Fixtures::new();
    let boundary = f.human("go");
    let path = f.write(std::slice::from_ref(&boundary));
    let env: Env = [("CLAUDE_TRANSCRIPT_PATH".to_string(), String::new())]
        .into_iter()
        .collect();
    let data = j(&json!({ "transcript_path": path }));
    let scanner = create_turn_scanner(&data, &env);
    let first = scanner.get().unwrap() as *const TurnScan;
    std::fs::write(&path, f.human("changed").to_string() + "\n").unwrap();
    let again = scanner.get().unwrap();
    assert!(std::ptr::eq(first, again), "cached for the rest of run()");
    assert_eq!(
        current_turn_id(Some(again)),
        Some(uuid_of(&boundary).as_str())
    );
    assert_eq!(current_turn_id(None), None);
    let empty_turn = TurnScan {
        turn_id: Some(String::new()),
        ..TurnScan::default()
    };
    assert_eq!(current_turn_id(Some(&empty_turn)), None);
    assert_eq!(
        transcript_path_for(&j(&json!({ "transcriptPath": "/x.jsonl" })), &env),
        "/x.jsonl"
    );
    let no_transcript = j(&json!({}));
    assert!(
        create_turn_scanner(&no_transcript, &env).get().is_none(),
        "no transcript: null scan"
    );
}

fn bash_scan(inputs: &[Value]) -> TurnScan {
    TurnScan {
        searches: inputs
            .iter()
            .map(|input| Search {
                name: "Bash".to_string(),
                input: j(input),
                calls_ago: 1,
                message_id: None,
            })
            .collect(),
        ..TurnScan::default()
    }
}

#[test]
fn searches_may_name_target_finds_the_stem_in_any_search_input() {
    let may =
        |inputs: &[Value], target: &str| searches_may_name_target(Some(&bash_scan(inputs)), target);
    assert!(may(&[json!({ "command": "rg widget ." })], "src/widget.py"));
    assert!(!may(
        &[
            json!({ "command": "rg other ." }),
            json!({ "pattern": "x", "glob": "*.md" })
        ],
        "src/widget.py"
    ));
    assert!(
        may(&[json!({ "command": "rg wid''get ." })], "src/widget.py"),
        "quotes cannot split the stem"
    );
    assert!(
        may(
            &[json!({ "command": "rg \"wid\\get\" ." })],
            "src/widget.py"
        ),
        "backslashes cannot split the stem"
    );
    assert!(
        may(&[json!({ "command": "rg WIDGET ." })], "src/widget.py"),
        "case-insensitive"
    );
    assert!(
        may(&[json!({ "pattern": "widget" })], "tests/test_widget.py"),
        "test prefix stripped"
    );
    assert!(
        may(&[json!({ "pattern": "widget" })], "src/widget.test.js"),
        "test suffix stripped"
    );
    assert!(
        may(&[json!({ "pattern": "widget" })], "pkg/widget_test.go"),
        "go test suffix stripped"
    );
    assert!(!searches_may_name_target(
        Some(&TurnScan::default()),
        "src/widget.py"
    ));
    assert!(!searches_may_name_target(None, "src/widget.py"));
    assert!(
        may(&[json!({ "command": "ls" })], "dir/"),
        "no stem: never skipped"
    );
}
