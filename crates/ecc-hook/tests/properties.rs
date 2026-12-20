mod support;

use std::io::{Cursor, Read};

use ecc_hook::common::js::{from_json_str, js_number, string_to_number, utf16_prefix, Json};
use ecc_hook::common::time::{date_parse, iso_from_ms};
use ecc_hook::flags::{check_hook, VALID_PROFILES};
use ecc_hook::input::{read_bounded, HookContext};
use proptest::collection::vec;
use proptest::prelude::*;
use serde_json::{json, Value};
use support::env_of;

struct Pieces(Vec<u8>, usize);

impl Read for Pieces {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.1.min(self.0.len()).min(buf.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0.drain(..n);
        Ok(n)
    }
}

fn json_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i32>().prop_map(Value::from),
        any::<String>().prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 16, 4, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..4).prop_map(Value::from),
            vec((any::<String>(), inner), 0..4)
                .prop_map(|entries| Value::Object(entries.into_iter().collect())),
        ]
    })
}

fn escaped_units() -> impl Strategy<Value = Vec<u16>> {
    vec(
        prop_oneof![
            0xD800u16..0xDC00,
            0xDC00u16..0xE000,
            0x20u16..0x7F,
            any::<u16>(),
        ],
        0..12,
    )
}

proptest! {
    /// Hook input: the streaming context equals the parsed payload for any chunk size.
    #[test]
    fn context_matches_the_parsed_payload(
        event in "\\PC{0,40}",
        tool in any::<String>().prop_filter("short", |s| s.len() < 40),
        cwd in "\\PC{0,40}",
        active in any::<bool>(),
        extra in json_value(),
        step in 1usize..40,
    ) {
        let payload = json!({
            "tool_input": extra,
            "hook_event_name": event,
            "stop_hook_active": active,
            "tool_name": tool,
            "tool_response": {"cwd": "nested", "stop_hook_active": !active},
            "cwd": cwd,
            "session_id": "s",
        });
        let raw = payload.to_string();
        let input = read_bounded(Pieces(raw.clone().into_bytes(), step), 1 << 20, false, 0, &mut |_| {});
        prop_assert_eq!(input.raw, raw);
        prop_assert!(!input.truncated);
        prop_assert_eq!(input.context, HookContext {
            hook_event_name: event,
            tool_name: tool,
            stop_hook_active: Some(active),
            cwd,
            session_id: "s".to_string(),
        });
    }

    /// Hook input: a byte cap yields a prefix of valid text.
    #[test]
    fn capped_text_input_is_a_prefix(text in any::<String>(), cap in 1usize..64) {
        let input = read_bounded(Cursor::new(text.clone().into_bytes()), cap, false, 0, &mut |_| {});
        prop_assert!(text.starts_with(&input.raw));
        prop_assert!(input.raw.len() <= cap);
        prop_assert_eq!(input.truncated, text.len() > cap);
        if input.truncated {
            prop_assert!(input.raw.len() + 4 > cap);
        } else {
            prop_assert_eq!(input.raw, text);
        }
    }

    /// Hook input: a capped payload drops the cwd and session_id it had already read.
    #[test]
    fn capped_payload_drops_cwd_and_session_id(cwd in "[a-z]{1,20}", filler in 100usize..200, full in any::<bool>()) {
        let raw = format!(r#"{{"cwd":"{cwd}","session_id":"s","filler":"{}"}}"#, "x".repeat(filler));
        let cap = if full { raw.len() } else { 100 };
        let context = read_bounded(Cursor::new(raw.into_bytes()), cap, false, 0, &mut |_| {}).context;
        let expected = if full { (cwd.as_str(), "s") } else { ("", "") };
        prop_assert_eq!((context.cwd.as_str(), context.session_id.as_str()), expected);
    }

    /// Hook input: arbitrary bytes never panic the reader.
    #[test]
    fn any_bytes_are_read(bytes in vec(any::<u8>(), 0..200), cap in 1usize..220, step in 1usize..20) {
        read_bounded(Pieces(bytes, step), cap, false, 0, &mut |_| {});
    }

    /// Surrogates: escaped UTF-16 decodes as JSON.parse does, lone halves as U+FFFD.
    #[test]
    fn escaped_utf16_decodes_like_json_parse(units in escaped_units()) {
        let body: String = units.iter().map(|u| format!("\\u{u:04x}")).collect();
        let parsed: String = from_json_str(&format!("\"{body}\"")).unwrap();
        prop_assert_eq!(parsed, String::from_utf16_lossy(&units));
    }

    /// JSON: stringify then parse returns the same value.
    #[test]
    fn json_round_trips(value in json_value()) {
        let parsed = Json::parse(&value.to_string()).unwrap();
        prop_assert_eq!(serde_json::from_str::<Value>(&parsed.stringify()).unwrap(), value);
        prop_assert_eq!(Json::parse(&parsed.stringify_pretty()), Some(parsed));
    }

    /// ECMA-262 Number::toString: the text reads back as the same number.
    #[test]
    fn numbers_round_trip(n in proptest::num::f64::NORMAL | proptest::num::f64::SUBNORMAL | proptest::num::f64::ZERO) {
        prop_assert_eq!(string_to_number(&js_number(n)), n);
    }

    /// UTF-16 cuts never exceed the limit.
    #[test]
    fn utf16_prefix_respects_the_limit(text in any::<String>(), units in 0usize..40) {
        let cut = utf16_prefix(&text, units);
        prop_assert_eq!(cut.encode_utf16().count(), text.encode_utf16().count().min(units));
    }

    /// Dates: ISO text parses back to the same millisecond.
    #[test]
    fn iso_time_round_trips(ms in 0i64..253_402_300_800_000) {
        prop_assert_eq!(date_parse(&iso_from_ms(ms)), Some(ms as f64));
    }

    /// Dates: any text is parsed or rejected, never a panic.
    #[test]
    fn any_date_text_is_handled(text in "[+-]?[0-9]{4,6}-[0-9]{2}-[0-9]{2}([T ][0-9]{2}:[0-9]{2}(:[0-9]{2}(\\.[0-9]{1,30})?)?(Z|[+-][0-9]{2}:?[0-9]{2})?)?") {
        date_parse(&text);
    }

    /// Gating: a hook runs only when hooks are on, its id is not disabled and the profile matches.
    #[test]
    fn gate_follows_switch_disabled_list_and_profile(
        on in any::<bool>(),
        listed in any::<bool>(),
        upper in any::<bool>(),
        active in 0usize..3,
        allowed in proptest::sample::subsequence(VALID_PROFILES.to_vec(), 1..=3),
    ) {
        let id = "pre:bash:dispatcher";
        let shown = if upper { id.to_uppercase() } else { format!(" {id} ") };
        let disabled = if listed { format!("other,{shown}") } else { "other".to_string() };
        let env = env_of(&[
            ("ECC_HOOKS_ENABLED", if on { "1" } else { "0" }),
            ("ECC_DISABLED_HOOKS", &disabled),
            ("ECC_HOOK_PROFILE", VALID_PROFILES[active]),
        ]);
        let gate = check_hook(id, Some(&allowed.join(",")), &env);
        prop_assert_eq!(gate.enabled, on && !listed && allowed.contains(&VALID_PROFILES[active]));
    }
}
