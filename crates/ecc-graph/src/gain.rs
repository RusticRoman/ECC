use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use ecc_gain::{rates_for, Event, Rates};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const BUILTIN: &str = include_str!("../calibration.json");
const DAY: u64 = 86_400;
const RULE: &str = "════════════════════════════════════════════════════════════════════";
const THIN: &str = "──────────────────────────────────────────────────────────────────────";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TokenKinds {
    pub input: i64,
    pub output: i64,
    pub cache_write: i64,
    pub cache_read: i64,
}

impl TokenKinds {
    fn sum(&self) -> i64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_write)
            .saturating_add(self.cache_read)
    }

    fn usd(&self, r: &Rates) -> f64 {
        (self.input as f64 * r.input
            + self.output as f64 * r.output
            + self.cache_write as f64 * r.cache_write
            + self.cache_read as f64 * r.cache_read)
            / 1e6
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Calibration {
    pub v: u32,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub graph: BTreeMap<String, TokenKinds>,
    #[serde(default)]
    pub hooks: BTreeMap<String, i64>,
}

fn parse_calibration(text: &str) -> Option<Calibration> {
    serde_json::from_str::<Calibration>(text)
        .ok()
        .filter(|c| c.v == 1)
}

pub fn calibration(get: impl Fn(&str) -> Option<String>) -> Calibration {
    if let Some(path) = get("ECC_GAIN_CALIBRATION").filter(|p| !p.is_empty()) {
        match std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| parse_calibration(&t))
        {
            Some(c) => return c,
            None => eprintln!("[ecc-gain] calibration {path} unusable; using built-in"),
        }
    }
    parse_calibration(BUILTIN).unwrap_or_default()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    pub project: Option<String>,
    pub since: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Row {
    pub tool: String,
    pub kind: String,
    pub count: u64,
    pub measured_tokens: u64,
    pub measured_us: u64,
    pub estimated_tokens: i64,
    pub estimated_us: i64,
    pub has_estimate: bool,
    pub tests_selected: u64,
    pub tests_total: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Totals {
    pub graph_queries: u64,
    pub graph_tokens_out: u64,
    pub miss_count: u64,
    pub miss_tokens: u64,
    pub catches: u64,
    pub hook_us_measured: u64,
    pub est_tokens_saved: i64,
    pub hook_us_saved: i64,
    pub est_usd: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Report {
    pub rows: Vec<Row>,
    pub totals: Totals,
    pub history: Vec<(String, Totals)>,
    pub model: String,
    pub project: Option<String>,
    pub since: Option<u64>,
    pub calibration_date: String,
    pub calibration_model: String,
    pub calibration_source: String,
    pub oldest_event: Option<u64>,
    pub oldest_hook_event: Option<u64>,
    pub skipped_lines: u64,
}

fn tool_rank(tool: &str) -> u8 {
    match tool {
        "graph" => 0,
        "hook" => 1,
        "catch" => 2,
        "miss" => 3,
        _ => 4,
    }
}

fn rows_of<'a>(events: impl Iterator<Item = &'a Event>, c: &Calibration) -> Vec<Row> {
    let mut by_key: BTreeMap<(&str, &str), Row> = BTreeMap::new();
    for e in events {
        let row = by_key
            .entry((e.tool.as_str(), e.kind.as_str()))
            .or_insert_with(|| Row {
                tool: e.tool.clone(),
                kind: e.kind.clone(),
                ..Row::default()
            });
        row.count += 1;
        row.measured_tokens += e.measured.tokens;
        row.measured_us += e.measured.us;
        if let Some(t) = e.tests {
            row.tests_selected += t.selected;
            row.tests_total += t.total;
        }
    }
    let mut rows: Vec<Row> = by_key.into_values().collect();
    for row in &mut rows {
        let count = row.count as i64;
        match row.tool.as_str() {
            "graph" => {
                if let Some(k) = c.graph.get(&row.kind) {
                    row.has_estimate = true;
                    row.estimated_tokens = count.saturating_mul(k.sum());
                }
            }
            "hook" => {
                if let Some(us) = c.hooks.get(&row.kind) {
                    row.has_estimate = true;
                    row.estimated_us = count.saturating_mul(*us);
                }
            }
            _ => {}
        }
    }
    rows.sort_by(|a, b| {
        tool_rank(&a.tool)
            .cmp(&tool_rank(&b.tool))
            .then(b.count.cmp(&a.count))
            .then(a.kind.cmp(&b.kind))
    });
    rows
}

fn totals_of(rows: &[Row], c: &Calibration, r: &Rates) -> Totals {
    let mut t = Totals::default();
    for row in rows {
        match row.tool.as_str() {
            "graph" => {
                t.graph_queries += row.count;
                t.graph_tokens_out += row.measured_tokens;
                if row.has_estimate {
                    t.est_tokens_saved += row.estimated_tokens;
                    if let Some(k) = c.graph.get(&row.kind) {
                        t.est_usd += row.count as f64 * k.usd(r);
                    }
                }
            }
            "hook" => {
                t.hook_us_measured += row.measured_us;
                if row.has_estimate {
                    t.hook_us_saved += row.estimated_us;
                }
            }
            "catch" => t.catches += row.count,
            "miss" => {
                t.miss_count += row.count;
                t.miss_tokens += row.measured_tokens;
            }
            _ => {}
        }
    }
    t
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn day_of(ts: u64) -> String {
    let (y, m, d) = civil_from_days((ts / DAY) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn parse_since(s: &str, now: u64) -> Option<u64> {
    if let Some(n) = s.strip_suffix('d') {
        return Some(now.saturating_sub(n.parse::<u64>().ok()?.checked_mul(DAY)?));
    }
    let mut parts = s.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    let days = days_from_civil(y, m, d);
    if days < 0 || civil_from_days(days) != (y, m, d) {
        return None;
    }
    Some(days as u64 * DAY)
}

pub fn build(events: Vec<Event>, skipped: u64, f: &Filter, c: &Calibration, model: &str) -> Report {
    let rates = rates_for(model, false);
    let kept: Vec<Event> = events
        .into_iter()
        .filter(|e| f.project.as_ref().is_none_or(|p| *p == e.project))
        .filter(|e| f.since.is_none_or(|s| e.ts >= s))
        .collect();
    let rows = rows_of(kept.iter(), c);
    let totals = totals_of(&rows, c, &rates);
    let mut days: BTreeMap<u64, Vec<&Event>> = BTreeMap::new();
    for e in &kept {
        days.entry(e.ts / DAY).or_default().push(e);
    }
    let history = days
        .into_iter()
        .map(|(day, evs)| {
            let rows = rows_of(evs.into_iter(), c);
            (day_of(day * DAY), totals_of(&rows, c, &rates))
        })
        .collect();
    let oldest = |hook: bool| {
        kept.iter()
            .filter(|e| (e.tool == "hook") == hook)
            .map(|e| e.ts)
            .min()
    };
    Report {
        oldest_event: oldest(false),
        oldest_hook_event: oldest(true),
        rows,
        totals,
        history,
        model: model.to_string(),
        project: f.project.clone(),
        since: f.since,
        calibration_date: c.date.clone(),
        calibration_model: c.model.clone(),
        calibration_source: c.source.clone(),
        skipped_lines: skipped,
    }
}

fn tokens(n: i64) -> String {
    let a = n.unsigned_abs();
    let sign = if n < 0 { "-" } else { "" };
    if a < 1000 {
        format!("{sign}{a}")
    } else if a < 1_000_000 {
        format!("{sign}{}K", (a + 500) / 1000)
    } else {
        format!("{sign}{:.1}M", a as f64 / 1e6)
    }
}

fn duration(us: i64) -> String {
    let a = us.unsigned_abs();
    let sign = if us < 0 { "-" } else { "" };
    let s = a / 1_000_000;
    if a < 1000 {
        format!("{sign}{a}us")
    } else if s == 0 {
        format!("{sign}{}ms", a / 1000)
    } else if s < 60 {
        format!("{sign}{s}s")
    } else if s < 3600 {
        format!("{sign}{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{sign}{}h{:02}m", s / 3600, (s % 3600) / 60)
    }
}

fn label(row: &Row) -> String {
    match (row.tool.as_str(), row.kind.as_str()) {
        ("graph", k @ ("tests-for" | "diff-impact")) => k.to_string(),
        (tool, kind) => format!("{tool} {kind}"),
    }
}

fn is_test_row(row: &Row) -> bool {
    row.tool == "graph" && matches!(row.kind.as_str(), "tests-for" | "diff-impact")
}

fn measured_cell(row: &Row) -> String {
    match row.tool.as_str() {
        "graph" if is_test_row(row) => {
            format!("{}/{} tests", row.tests_selected, row.tests_total)
        }
        "graph" | "miss" => format!("tok {:>5}", tokens(row.measured_tokens as i64)),
        "hook" => duration(row.measured_us as i64),
        _ => "-".to_string(),
    }
}

fn estimated_cell(row: &Row) -> String {
    match row.tool.as_str() {
        _ if !row.has_estimate => "-".to_string(),
        "graph" => format!("tok {:>5} est.", tokens(row.estimated_tokens)),
        "hook" => format!("{} est.", duration(row.estimated_us)),
        _ => "-".to_string(),
    }
}

fn project_name(project: Option<&str>) -> String {
    match project {
        None => "all".to_string(),
        Some(p) => Path::new(p)
            .file_name()
            .map_or_else(|| p.to_string(), |n| n.to_string_lossy().into_owned()),
    }
}

fn header(r: &Report) -> String {
    let since = r
        .since
        .or(match (r.oldest_event, r.oldest_hook_event) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        })
        .map_or_else(|| "-".to_string(), day_of);
    format!(
        "ECC Gain (Project: {}, since {since}, priced at {})",
        project_name(r.project.as_deref()),
        r.model
    )
}

fn calibration_note(r: &Report) -> String {
    if r.calibration_date.is_empty() {
        return "(calibration: none)".to_string();
    }
    format!(
        "(calibration: {} {}, {})",
        r.calibration_date, r.calibration_source, r.calibration_model
    )
}

pub fn render_text(r: &Report, history: bool) -> String {
    let mut s = String::new();
    if r.rows.is_empty() {
        s.push_str("[ecc-gain] no events yet\n");
        if r.skipped_lines > 0 {
            let _ = writeln!(s, "skipped {} unreadable ledger lines", r.skipped_lines);
        }
        return s;
    }
    let t = &r.totals;
    let _ = writeln!(s, "{}", header(r));
    let _ = writeln!(s, "{RULE}");
    let _ = writeln!(
        s,
        "{:<20}{:<13}{:<29}{:>6}",
        "Graph queries:", t.graph_queries, "Misses (grep, fresh graph):", t.miss_count
    );
    let _ = writeln!(
        s,
        "{:<20}{:<13}{:<29}{:>6}",
        "Tokens saved:",
        format!("{} est.", tokens(t.est_tokens_saved)),
        "Tokens spent in misses:",
        tokens(t.miss_tokens as i64)
    );
    let _ = writeln!(
        s,
        "{:<20}{:<13}{:<29}{:>6}",
        "Hook time saved:",
        format!("{} est.", duration(t.hook_us_saved)),
        "Catches:",
        t.catches
    );
    let _ = writeln!(
        s,
        "{:<20}{:<13}{}",
        "Est. value:",
        format!("${:.2}", t.est_usd),
        calibration_note(r)
    );
    let oldest = |ts: Option<u64>| ts.map_or_else(|| "-".to_string(), day_of);
    let _ = writeln!(
        s,
        "Oldest events:      gain.jsonl {}, gain-hooks.jsonl {}",
        oldest(r.oldest_event),
        oldest(r.oldest_hook_event)
    );
    if r.skipped_lines > 0 {
        let _ = writeln!(s, "skipped {} unreadable ledger lines", r.skipped_lines);
    }
    let _ = writeln!(s, "\nBy Tool\n{THIN}");
    let _ = writeln!(
        s,
        "{:>3}  {:<30}{:>7}  {:>13}  {:>16}",
        "#", "Tool", "Count", "Measured", "Estimated"
    );
    let _ = writeln!(s, "{THIN}");
    for (i, row) in r.rows.iter().enumerate() {
        let _ = writeln!(
            s,
            "{:>3}  {:<30}{:>7}  {:>13}  {:>16}",
            format!("{}.", i + 1),
            label(row),
            row.count,
            measured_cell(row),
            estimated_cell(row)
        );
    }
    let _ = writeln!(s, "{THIN}");
    if history {
        let _ = writeln!(s, "\nBy Day\n{THIN}");
        let _ = writeln!(
            s,
            "{:<12}{:>8}{:>9}{:>14}{:>8}{:>9}{:>14}",
            "Date", "Queries", "Tok out", "Saved est.", "Misses", "Catches", "Hook est."
        );
        let _ = writeln!(s, "{THIN}");
        for (day, d) in &r.history {
            let _ = writeln!(
                s,
                "{:<12}{:>8}{:>9}{:>14}{:>8}{:>9}{:>14}",
                day,
                d.graph_queries,
                tokens(d.graph_tokens_out as i64),
                tokens(d.est_tokens_saved),
                d.miss_count,
                d.catches,
                duration(d.hook_us_saved)
            );
        }
        let _ = writeln!(s, "{THIN}");
    }
    s
}

pub fn render_json(r: &Report) -> String {
    let mut v = serde_json::to_value(r).unwrap_or(Value::Null);
    if let Some(rows) = v.get_mut("rows").and_then(Value::as_array_mut) {
        for (row, src) in rows.iter_mut().zip(&r.rows) {
            if !src.has_estimate {
                row["estimated_tokens"] = Value::Null;
                row["estimated_us"] = Value::Null;
            }
        }
    }
    let mut s = serde_json::to_string_pretty(&v).unwrap_or_default();
    s.push('\n');
    s
}
