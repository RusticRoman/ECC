use std::path::Path;

use ecc_gain::{append_capped, read, Event, SCHEMA};
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Ledger: after any appends, both files stay under the cap and hold the newest events in order.
    #[test]
    fn rotation_keeps_the_newest_events_in_order(kinds in proptest::collection::vec("[a-z]{0,60}", 1..25), spare in 0u64..600) {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ecc-gain-rotation").join("gain.jsonl");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let event = |i: usize| Event { v: SCHEMA, ts: i as u64, kind: kinds[i].clone(), ..Event::default() };
        let longest = (0..kinds.len()).map(|i| serde_json::to_string(&event(i)).unwrap().len() as u64 + 1).max().unwrap();
        let cap = longest + spare;
        for i in 0..kinds.len() {
            append_capped(&path, &event(i), cap).unwrap();
        }
        let mut seen = Vec::new();
        prop_assert_eq!(read(&path, |e| seen.push(e)), 0);
        prop_assert!(!seen.is_empty());
        let seen_all = seen.len() == kinds.len();
        let expected: Vec<Event> = (kinds.len() - seen.len()..kinds.len()).map(event).collect();
        prop_assert_eq!(seen, expected);
        let old = path.with_file_name("gain.jsonl.1");
        prop_assert!(old.exists() || seen_all);
        for file in [&path, &old].into_iter().filter(|f| f.exists()) {
            prop_assert!(std::fs::metadata(file).unwrap().len() <= cap);
        }
    }
}
