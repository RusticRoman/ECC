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

pub fn tokens_of(bytes: usize) -> u64 {
    (bytes / 4) as u64
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
