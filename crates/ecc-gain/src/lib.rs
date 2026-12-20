mod ledger;
mod project;
pub mod rates;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub use ledger::{append, append_capped, read, recent_graph_query, record};
pub use project::project_of;
pub use rates::{rates_for, Rates};

pub const SCHEMA: u32 = 1;
pub const MAX_BYTES: u64 = 10 * 1024 * 1024;
pub const GRAPH_WINDOW_SECS: u64 = 600;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Amount {
    pub tokens: u64,
    pub us: u64,
    pub calls: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestSel {
    pub selected: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub v: u32,
    pub ts: u64,
    pub tool: String,
    pub kind: String,
    pub project: String,
    pub session_id: String,
    pub measured: Amount,
    pub tests: Option<TestSel>,
    pub ok: bool,
}

fn non_empty(get: &impl Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    get(key).filter(|v| !v.is_empty())
}

pub fn ledger_path(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Some(p) = non_empty(&get, "ECC_GAIN_LEDGER") {
        return Some(PathBuf::from(p));
    }
    let home = non_empty(&get, "HOME").or_else(|| non_empty(&get, "USERPROFILE"))?;
    Some(
        Path::new(&home)
            .join(".claude")
            .join("ecc")
            .join("gain.jsonl"),
    )
}

pub fn write_path(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if get("ECC_GAIN").as_deref() == Some("0") {
        return None;
    }
    ledger_path(get)
}

pub fn session_id(payload: &str, get: impl Fn(&str) -> Option<String>) -> String {
    if !payload.is_empty() {
        return payload.to_string();
    }
    [
        "ECC_SESSION_ID",
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDE_SESSION_ID",
    ]
    .iter()
    .find_map(|k| non_empty(&get, k))
    .unwrap_or_default()
}

pub fn hooks_path(ledger: &Path) -> PathBuf {
    ledger.with_file_name("gain-hooks.jsonl")
}

pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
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

pub fn tokens_of(bytes: usize) -> u64 {
    (bytes / 4) as u64
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(kani)]
mod proofs {
    use super::{civil_from_days, days_from_civil};

    const MAX_DAYS: i64 = 100_000_000;

    /// Days to date and back is the identity over the JavaScript Date range, with a valid month and day.
    #[kani::proof]
    fn civil_dates_round_trip() {
        let days: i64 = kani::any();
        kani::assume((-MAX_DAYS..=MAX_DAYS).contains(&days));
        let (y, m, d) = civil_from_days(days);
        assert!((1..=12).contains(&m) && (1..=31).contains(&d));
        assert_eq!(days_from_civil(y, m, d), days);
    }
}
