use ecc_hook::common::js::Json;
use ecc_hook::gateguard::state::{
    cap_batch_locks, cap_dir_gates, dir_gate_key, get_batch_locks, get_cap_allow_count,
    get_class_counts, get_denial_count, get_dir_gates, get_routine_readonly_pass_count,
    get_trivial_allow_count, increment_class_count, lookup, merge_batch_locks, merge_class_counts,
    merge_dir_gates, BatchLock, DirGate, Entries,
};
use serde_json::{json, Value};

fn j(value: Value) -> Json {
    Json::parse(&value.to_string()).unwrap()
}

fn with_field(key: &str, value: Json) -> Json {
    Json::Obj(vec![(key.to_string(), value)])
}

fn bad_counts() -> Vec<Json> {
    vec![
        Json::Null,
        Json::Num(-1.0),
        Json::Str("x".to_string()),
        Json::Num(f64::NAN),
        Json::Num(f64::INFINITY),
        Json::Obj(Vec::new()),
    ]
}

fn keys<T>(entries: &Entries<T>) -> Vec<&str> {
    entries.iter().map(|(k, _)| k.as_str()).collect()
}

fn owned<T: Clone>(pairs: &[(&str, T)]) -> Entries<T> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

#[test]
fn trivial_allows_reads_as_a_non_negative_integer() {
    assert_eq!(
        get_trivial_allow_count(Some(&j(json!({ "trivial_allows": 3 })))),
        3
    );
    assert_eq!(get_trivial_allow_count(Some(&j(json!({})))), 0);
    for bad in bad_counts() {
        assert_eq!(
            get_trivial_allow_count(Some(&with_field("trivial_allows", bad.clone()))),
            0,
            "{bad:?}"
        );
    }
    assert_eq!(get_trivial_allow_count(None), 0);
}

#[test]
fn routine_readonly_passes_reads_as_a_non_negative_integer() {
    assert_eq!(
        get_routine_readonly_pass_count(Some(&j(json!({ "routine_readonly_passes": 4 })))),
        4
    );
    assert_eq!(get_routine_readonly_pass_count(Some(&j(json!({})))), 0);
    for bad in bad_counts() {
        assert_eq!(
            get_routine_readonly_pass_count(Some(&with_field(
                "routine_readonly_passes",
                bad.clone()
            ))),
            0,
            "{bad:?}"
        );
    }
    assert_eq!(get_routine_readonly_pass_count(None), 0);
}

#[test]
fn malformed_or_missing_counters_read_as_zero() {
    assert_eq!(get_denial_count(None), 0);
    assert_eq!(
        get_denial_count(Some(&j(json!({ "fact_force_denials": "x" })))),
        0
    );
    assert_eq!(
        get_denial_count(Some(&j(json!({ "fact_force_denials": -3 })))),
        0
    );
    assert_eq!(
        get_denial_count(Some(&j(json!({ "fact_force_denials": 2.9 })))),
        2
    );
    assert_eq!(
        get_cap_allow_count(Some(&with_field("cap_allows", Json::Num(f64::INFINITY)))),
        0
    );
}

#[test]
fn class_counts_reject_prototype_keys_and_non_numeric_values() {
    let state =
        Json::parse(r#"{"denials_by_class":{"__proto__":5,"code":2,"test":"3","prose":0}}"#)
            .unwrap();
    let counts = get_class_counts(Some(&state), "denials_by_class");
    assert_eq!(counts, owned(&[("code", 2u64)]));
    assert_eq!(increment_class_count(&counts, "constructor"), counts);
    assert_eq!(
        lookup(&increment_class_count(&counts, "code"), "code"),
        Some(&3)
    );
    assert_eq!(
        lookup(
            &merge_class_counts(&counts, &owned(&[("code", 1u64), ("test", 4)])),
            "test"
        ),
        Some(&4)
    );
}

fn gate(turn: Option<&str>, at: f64, first: &str, ordinal: u64) -> DirGate {
    DirGate {
        turn: turn.map(str::to_string),
        at,
        first: first.to_string(),
        ordinal,
    }
}

#[test]
fn dir_gates_keep_valid_class_prefixed_entries_newest_wins_on_merge_capped_at_50() {
    let key = dir_gate_key("code", "/p/src");
    let mut dir_gates = serde_json::Map::new();
    dir_gates.insert(
        key.clone(),
        json!({ "turn": "t1", "at": 10, "first": "/p/src/a.js", "ordinal": 1 }),
    );
    dir_gates.insert(
        "/p/old-shape".into(),
        json!({ "turn": null, "at": 10, "first": "/p/old-shape/a.js", "ordinal": 1 }),
    );
    dir_gates.insert(
        dir_gate_key("config", "/p/cfg"),
        json!({ "turn": null, "at": 10, "first": "/p/cfg/a.json", "ordinal": 1 }),
    );
    dir_gates.insert(
        dir_gate_key("test", "/p/bad"),
        json!({ "at": "soon", "first": "/p/bad/a.js" }),
    );
    let gates = get_dir_gates(Some(&j(json!({ "dir_gates": dir_gates }))));
    assert_eq!(keys(&gates), vec![key.as_str()]);
    let merged = merge_dir_gates(
        &gates,
        &vec![(key.clone(), gate(Some("t2"), 20.0, "/p/src/b.js", 2))],
    );
    assert_eq!(lookup(&merged, &key).unwrap().turn.as_deref(), Some("t2"));
    let many: Entries<DirGate> = (0..60)
        .map(|i| {
            (
                dir_gate_key("code", &format!("/p/d{i}")),
                gate(None, i as f64, &format!("/p/d{i}/a.js"), 1),
            )
        })
        .collect();
    let capped = cap_dir_gates(&many);
    assert_eq!(capped.len(), 50);
    assert!(
        lookup(&capped, &dir_gate_key("code", "/p/d0")).is_none(),
        "oldest evicted"
    );
}

fn lock(batch: &str, at: f64) -> BatchLock {
    BatchLock {
        batch: batch.to_string(),
        at,
    }
}

#[test]
fn batch_locks_keep_valid_batch_at_entries_newest_wins_on_merge_capped_at_50() {
    let locks = get_batch_locks(Some(&j(json!({
        "batch_locks": {
            "/p/a.js": { "batch": "msg_1", "at": 10, "extra": true },
            "/p/b.js": { "batch": "", "at": 10 },
            "/p/c.js": { "batch": 7, "at": 10 },
            "/p/d.js": { "batch": "msg_2", "at": "soon" },
            "/p/e.js": "msg_3",
            "constructor": { "batch": "msg_4", "at": 10 }
        }
    }))));
    assert_eq!(locks, owned(&[("/p/a.js", lock("msg_1", 10.0))]));
    let proto = Json::parse(r#"{"batch_locks":{"__proto__":{"batch":"m","at":1}}}"#).unwrap();
    assert!(get_batch_locks(Some(&proto)).is_empty());
    assert!(get_batch_locks(Some(&j(json!({ "batch_locks": [] })))).is_empty());
    assert!(get_batch_locks(None).is_empty());
    let newer = owned(&[("/p/a.js", lock("msg_9", 20.0))]);
    assert_eq!(
        lookup(&merge_batch_locks(&locks, &newer), "/p/a.js")
            .unwrap()
            .batch,
        "msg_9"
    );
    assert_eq!(
        lookup(&merge_batch_locks(&newer, &locks), "/p/a.js")
            .unwrap()
            .batch,
        "msg_9",
        "older entry never wins"
    );
    let many: Entries<BatchLock> = (0..60)
        .map(|i| (format!("/p/f{i}.js"), lock(&format!("msg_{i}"), i as f64)))
        .collect();
    let capped = cap_batch_locks(&many);
    assert_eq!(capped.len(), 50);
    assert!(lookup(&capped, "/p/f0.js").is_none(), "oldest evicted");
}
