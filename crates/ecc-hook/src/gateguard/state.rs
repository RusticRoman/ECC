use crate::common::js::Json;
use crate::gateguard::target_class::COLLAPSIBLE_CLASSES;

pub type Entries<T> = Vec<(String, T)>;

fn to_count(value: Option<&Json>) -> u64 {
    let n = value.map_or(f64::NAN, Json::to_number);
    if n.is_finite() && n >= 0.0 {
        n.floor() as u64
    } else {
        0
    }
}

fn field<'a>(state: Option<&'a Json>, key: &str) -> Option<&'a Json> {
    state.and_then(|s| s.get(key))
}

pub fn get_denial_count(state: Option<&Json>) -> u64 {
    to_count(field(state, "fact_force_denials"))
}

pub fn get_credited_count(state: Option<&Json>) -> u64 {
    to_count(field(state, "fact_force_credited"))
}

pub fn get_cap_allow_count(state: Option<&Json>) -> u64 {
    to_count(field(state, "cap_allows"))
}

pub fn get_trivial_allow_count(state: Option<&Json>) -> u64 {
    to_count(field(state, "trivial_allows"))
}

pub fn get_routine_readonly_pass_count(state: Option<&Json>) -> u64 {
    to_count(field(state, "routine_readonly_passes"))
}

pub fn get_sibling_allow_count(state: Option<&Json>) -> u64 {
    to_count(field(state, "sibling_allows"))
}

const MAX_DIR_GATES: usize = 50;
const MAX_BATCH_LOCKS: usize = 50;
const DIR_GATE_KEY_SEPARATOR: char = '\u{0}';

fn is_safe_key(key: &str) -> bool {
    !key.is_empty() && !matches!(key, "__proto__" | "constructor" | "prototype")
}

fn object_entries(value: Option<&Json>) -> &[(String, Json)] {
    match value {
        Some(Json::Obj(entries)) => entries,
        _ => &[],
    }
}

pub fn lookup<'a, T>(map: &'a Entries<T>, key: &str) -> Option<&'a T> {
    map.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn set_entry<T>(map: &mut Entries<T>, key: &str, value: T) {
    match map.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => map.push((key.to_string(), value)),
    }
}

pub fn with_entry<T: Clone>(map: &Entries<T>, key: &str, value: T) -> Entries<T> {
    let mut out = map.clone();
    set_entry(&mut out, key, value);
    out
}

pub fn get_class_counts(state: Option<&Json>, field_name: &str) -> Entries<u64> {
    object_entries(field(state, field_name))
        .iter()
        .filter(|(cls, value)| is_safe_key(cls) && matches!(value, Json::Num(_)))
        .map(|(cls, value)| (cls.clone(), to_count(Some(value))))
        .filter(|(_, n)| *n > 0)
        .collect()
}

pub fn merge_class_counts(a: &Entries<u64>, b: &Entries<u64>) -> Entries<u64> {
    let mut merged = a.clone();
    for (cls, n) in b {
        let current = lookup(&merged, cls).copied().unwrap_or(0);
        set_entry(&mut merged, cls, current.max(*n));
    }
    merged
}

pub fn increment_class_count(counts: &Entries<u64>, cls: &str) -> Entries<u64> {
    if !is_safe_key(cls) {
        return counts.clone();
    }
    with_entry(counts, cls, lookup(counts, cls).copied().unwrap_or(0) + 1)
}

pub fn dir_gate_key(cls: &str, dir: &str) -> String {
    format!("{cls}{DIR_GATE_KEY_SEPARATOR}{dir}")
}

fn is_dir_gate_key(key: &str) -> bool {
    if !is_safe_key(key) {
        return false;
    }
    match key.find(DIR_GATE_KEY_SEPARATOR) {
        Some(at) => at > 0 && at + 1 < key.len() && COLLAPSIBLE_CLASSES.contains(&&key[..at]),
        None => false,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DirGate {
    pub turn: Option<String>,
    pub at: f64,
    pub first: String,
    pub ordinal: u64,
}

fn finite_at(entry: &Json) -> Option<f64> {
    entry
        .get("at")
        .and_then(Json::as_num)
        .filter(|n| n.is_finite())
}

fn dir_gate_entry(entry: &Json) -> Option<DirGate> {
    if !matches!(entry, Json::Obj(_)) {
        return None;
    }
    let at = finite_at(entry)?;
    let first = entry.get("first")?.as_str()?.to_string();
    let turn = match entry.get("turn") {
        None | Some(Json::Null) => None,
        Some(Json::Str(s)) => Some(s.clone()).filter(|s| !s.is_empty()),
        Some(_) => return None,
    };
    Some(DirGate {
        turn,
        at,
        first,
        ordinal: to_count(entry.get("ordinal")),
    })
}

pub fn get_dir_gates(state: Option<&Json>) -> Entries<DirGate> {
    object_entries(field(state, "dir_gates"))
        .iter()
        .filter(|(key, _)| is_dir_gate_key(key))
        .filter_map(|(key, value)| Some((key.clone(), dir_gate_entry(value)?)))
        .collect()
}

fn merge_newer<T: Clone>(older: &Entries<T>, newer: &Entries<T>, at: fn(&T) -> f64) -> Entries<T> {
    let mut merged = older.clone();
    for (key, entry) in newer {
        if lookup(&merged, key).is_none_or(|old| at(entry) >= at(old)) {
            set_entry(&mut merged, key, entry.clone());
        }
    }
    merged
}

fn cap_newest<T: Clone>(entries: &Entries<T>, max: usize, at: fn(&T) -> f64) -> Entries<T> {
    if entries.len() <= max {
        return entries.clone();
    }
    let mut sorted = entries.clone();
    sorted.sort_by(|a, b| at(&b.1).total_cmp(&at(&a.1)));
    sorted.truncate(max);
    sorted
}

pub fn merge_dir_gates(older: &Entries<DirGate>, newer: &Entries<DirGate>) -> Entries<DirGate> {
    merge_newer(older, newer, |g| g.at)
}

pub fn cap_dir_gates(gates: &Entries<DirGate>) -> Entries<DirGate> {
    cap_newest(gates, MAX_DIR_GATES, |g| g.at)
}

#[derive(Debug, Clone, PartialEq)]
pub struct BatchLock {
    pub batch: String,
    pub at: f64,
}

fn batch_lock_entry(entry: &Json) -> Option<BatchLock> {
    let batch = entry.get("batch")?.as_str().filter(|b| !b.is_empty())?;
    Some(BatchLock {
        batch: batch.to_string(),
        at: finite_at(entry)?,
    })
}

pub fn get_batch_locks(state: Option<&Json>) -> Entries<BatchLock> {
    object_entries(field(state, "batch_locks"))
        .iter()
        .filter(|(key, _)| is_safe_key(key))
        .filter_map(|(key, value)| Some((key.clone(), batch_lock_entry(value)?)))
        .collect()
}

pub fn merge_batch_locks(
    older: &Entries<BatchLock>,
    newer: &Entries<BatchLock>,
) -> Entries<BatchLock> {
    merge_newer(older, newer, |l| l.at)
}

pub fn cap_batch_locks(locks: &Entries<BatchLock>) -> Entries<BatchLock> {
    cap_newest(locks, MAX_BATCH_LOCKS, |l| l.at)
}
