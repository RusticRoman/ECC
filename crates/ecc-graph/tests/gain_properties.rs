use std::collections::BTreeMap;

use ecc_gain::{Amount, Event, TestSel, SCHEMA};
use ecc_graph::{
    gain_build as build, parse_since, render_gain_json, render_gain_text, Calibration, Filter,
    TokenKinds,
};
use proptest::collection::vec;
use proptest::prelude::*;

fn event() -> impl Strategy<Value = Event> {
    let amount = || prop_oneof![0u64..10_000, any::<u64>()];
    (
        prop_oneof![Just("graph"), Just("hook"), Just("catch"), Just("miss")],
        prop_oneof![Just("a"), Just("b")],
        0u64..400_000,
        (amount(), amount()),
        proptest::option::of((amount(), amount())),
    )
        .prop_map(|(tool, kind, ts, (tokens, us), tests)| Event {
            v: SCHEMA,
            ts,
            tool: tool.into(),
            kind: kind.into(),
            measured: Amount {
                tokens,
                us,
                calls: 1,
            },
            tests: tests.map(|(selected, total)| TestSel { selected, total }),
            ok: true,
            ..Event::default()
        })
}

fn calibration(tokens: i64, us: i64) -> Calibration {
    let kinds = TokenKinds {
        input: tokens,
        ..TokenKinds::default()
    };
    Calibration {
        v: 1,
        graph: BTreeMap::from([("a".to_string(), kinds)]),
        hooks: BTreeMap::from([("a".to_string(), us)]),
        ..Calibration::default()
    }
}

proptest! {
    /// Ledger math: totals are the saturating sum of the events, in any order.
    #[test]
    fn totals_are_saturating_sums(events in vec(event(), 0..30), tokens in 0..=i64::MAX, us in 0..=i64::MAX) {
        let c = calibration(tokens, us);
        let sum = |tool: &str, f: fn(&Event) -> u64| {
            events.iter().filter(|e| e.tool == tool).map(f).fold(0u64, u64::saturating_add)
        };
        let report = build(events.clone(), 0, &Filter::default(), &c, "opus");
        prop_assert_eq!(report.totals.graph_tokens_out, sum("graph", |e| e.measured.tokens));
        prop_assert_eq!(report.totals.miss_tokens, sum("miss", |e| e.measured.tokens));
        prop_assert_eq!(report.totals.hook_us_measured, sum("hook", |e| e.measured.us));
        prop_assert_eq!(report.rows.iter().map(|r| r.count).sum::<u64>(), events.len() as u64);
        prop_assert_eq!(report.history.iter().map(|(_, t)| t.catches).sum::<u64>(), report.totals.catches);

        let mut reversed = events.clone();
        reversed.reverse();
        prop_assert_eq!(&build(reversed, 0, &Filter::default(), &c, "opus"), &report);

        let text = render_gain_text(&report, true);
        let negative = text.as_bytes().windows(3).any(|w| w[..2] == *b" -" && w[2].is_ascii_digit());
        prop_assert!(!negative, "{}", text);
        render_gain_json(&report);
    }

    /// --since: a real date maps to its own UTC midnight, day 32 is rejected and any other text never panics.
    #[test]
    fn since_accepts_dates_and_rejects_the_rest(day in 0u64..2_900_000, text in "-?[0-9]{1,19}-[0-9]{1,19}-[0-9]{1,19}|[0-9]{1,20}d") {
        let (y, m, d) = ecc_gain::civil_from_days(day as i64);
        prop_assert_eq!(parse_since(&format!("{y:04}-{m:02}-{d:02}"), 0), Some(day * 86_400));
        prop_assert_eq!(parse_since(&format!("{y:04}-{m:02}-32"), 0), None);
        parse_since(&text, 1_000);
    }
}
