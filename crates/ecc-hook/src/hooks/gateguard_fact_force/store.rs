use std::fs;
use std::path::{Path, PathBuf};

use crate::common::js::{js_trim, random_hex, sha256_hex, Json};
use crate::common::node_path::{posix, process_cwd};
use crate::common::time::{mtime_ms, now_ms};
use crate::gateguard::state::{
    cap_batch_locks, cap_dir_gates, get_batch_locks, get_cap_allow_count, get_class_counts,
    get_credited_count, get_denial_count, get_dir_gates, get_routine_readonly_pass_count,
    get_sibling_allow_count, get_trivial_allow_count, increment_class_count, lookup,
    merge_batch_locks, merge_class_counts, merge_dir_gates, with_entry, BatchLock, DirGate,
    Entries,
};
use crate::Env;

const SESSION_TIMEOUT_MS: f64 = 30.0 * 60.0 * 1000.0;
const SESSION_ID_TIMEOUT_MS: f64 = 8.0 * 60.0 * 60.0 * 1000.0;
const PROJECT_KEY_PREFIX: &str = "proj-";
const READ_HEARTBEAT_MS: f64 = 60.0 * 1000.0;
const MAX_CHECKED_ENTRIES: usize = 500;
const MAX_SESSION_KEYS: usize = 50;
const SIBLING_NO_TURN_WINDOW_MS: f64 = 120.0 * 1000.0;
pub const ROUTINE_BASH_SESSION_KEY: &str = "__bash_session__";

pub fn state_dir(env: &Env) -> PathBuf {
    let get = |k: &str| env.get(k).filter(|v| !v.is_empty());
    if let Some(dir) = get("GATEGUARD_STATE_DIR") {
        return PathBuf::from(dir);
    }
    let home = get("HOME")
        .or_else(|| get("USERPROFILE"))
        .map_or("/tmp", String::as_str);
    Path::new(home).join(".gateguard")
}

fn idle_window_for_key(session_key: &str) -> f64 {
    if session_key.starts_with(PROJECT_KEY_PREFIX) {
        SESSION_TIMEOUT_MS
    } else {
        SESSION_ID_TIMEOUT_MS
    }
}

pub fn prune_stale_files(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let now = now_ms();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix("state-") else {
            continue;
        };
        let is_json = name.ends_with(".json");
        if !is_json && !name.contains(".json.tmp.") {
            continue;
        }
        let window = if is_json {
            idle_window_for_key(rest)
        } else {
            SESSION_TIMEOUT_MS
        };
        let path = entry.path();
        if let Ok(meta) = fs::metadata(&path) {
            if now - mtime_ms(&meta) > window * 2.0 {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

fn hash_session_key(prefix: &str, value: &str) -> String {
    format!("{prefix}-{}", &sha256_hex(value)[..24])
}

fn sanitize_session_key(value: &str) -> String {
    let raw = js_trim(value);
    if raw.is_empty() {
        return String::new();
    }
    let sanitized: String = raw
        .encode_utf16()
        .map(|u| match char::from_u32(u32::from(u)) {
            Some(c) if c.is_ascii_alphanumeric() || c == '_' || c == '-' => c,
            _ => '_',
        })
        .collect();
    if sanitized.chars().count() <= 64 {
        return sanitized;
    }
    hash_session_key("sid", raw)
}

fn candidate_text(value: Option<&Json>) -> String {
    match value {
        Some(v) if v.truthy() => v.to_js_string(),
        _ => String::new(),
    }
}

pub fn resolve_session_key(data: &Json, env: &Env) -> String {
    let env_text = |k: &str| env.get(k).cloned().unwrap_or_default();
    let candidates = [
        candidate_text(data.get("session_id")),
        candidate_text(data.get("sessionId")),
        candidate_text(data.get("session").and_then(|s| s.get("id"))),
        env_text("CLAUDE_SESSION_ID"),
        env_text("ECC_SESSION_ID"),
    ];
    for candidate in candidates {
        let sanitized = sanitize_session_key(&candidate);
        if !sanitized.is_empty() {
            return sanitized;
        }
    }
    let transcript = data
        .get("transcript_path")
        .filter(|v| v.truthy())
        .or_else(|| data.get("transcriptPath").filter(|v| v.truthy()))
        .map(Json::to_js_string)
        .unwrap_or_else(|| env_text("CLAUDE_TRANSCRIPT_PATH"));
    if !js_trim(&transcript).is_empty() {
        return hash_session_key("tx", &posix::resolve(&[js_trim(&transcript)]));
    }
    let project = env
        .get("CLAUDE_PROJECT_DIR")
        .filter(|v| !v.is_empty())
        .cloned()
        .unwrap_or_else(process_cwd);
    hash_session_key("proj", &posix::resolve(&[&project]))
}

#[derive(Clone)]
pub struct State(pub Json);

impl State {
    fn fresh() -> State {
        State(Json::Obj(vec![
            ("checked".into(), Json::Arr(Vec::new())),
            ("last_active".into(), Json::Num(now_ms())),
        ]))
    }

    pub fn json(&self) -> Option<&Json> {
        Some(&self.0)
    }

    pub fn checked(&self) -> Vec<String> {
        match self.0.get("checked") {
            Some(Json::Arr(items)) => items
                .iter()
                .filter_map(|i| i.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn has(&self, key: &str) -> bool {
        self.checked().iter().any(|k| k == key)
    }

    fn last_active(&self) -> f64 {
        match self.0.get("last_active") {
            Some(v) if v.truthy() => v.to_number(),
            _ => 0.0,
        }
    }

    fn with_key(&self, key: &str) -> State {
        let mut next = self.clone();
        if !self.has(key) {
            let mut checked: Vec<Json> = match self.0.get("checked") {
                Some(Json::Arr(items)) => items.clone(),
                _ => Vec::new(),
            };
            checked.push(Json::Str(key.to_string()));
            next.0.set("checked", Json::Arr(checked));
        }
        next
    }

    pub fn set_count(&mut self, field: &str, n: u64) {
        self.0.set(field, Json::Num(n as f64));
    }
}

fn counts_json(counts: &Entries<u64>) -> Json {
    Json::Obj(
        counts
            .iter()
            .map(|(k, n)| (k.clone(), Json::Num(*n as f64)))
            .collect(),
    )
}

fn dir_gates_json(gates: &Entries<DirGate>) -> Json {
    Json::Obj(
        gates
            .iter()
            .map(|(k, g)| {
                let turn = g.turn.clone().map_or(Json::Null, Json::Str);
                let entry = Json::Obj(vec![
                    ("turn".into(), turn),
                    ("at".into(), Json::Num(g.at)),
                    ("first".into(), Json::Str(g.first.clone())),
                    ("ordinal".into(), Json::Num(g.ordinal as f64)),
                ]);
                (k.clone(), entry)
            })
            .collect(),
    )
}

fn batch_locks_json(locks: &Entries<BatchLock>) -> Json {
    Json::Obj(
        locks
            .iter()
            .map(|(k, l)| {
                let entry = Json::Obj(vec![
                    ("batch".into(), Json::Str(l.batch.clone())),
                    ("at".into(), Json::Num(l.at)),
                ]);
                (k.clone(), entry)
            })
            .collect(),
    )
}

fn prune_checked_entries(checked: Vec<String>) -> Vec<String> {
    if checked.len() <= MAX_CHECKED_ENTRIES {
        return checked;
    }
    let preserved: Vec<String> = if checked.iter().any(|k| k == ROUTINE_BASH_SESSION_KEY) {
        vec![ROUTINE_BASH_SESSION_KEY.to_string()]
    } else {
        Vec::new()
    };
    let session: Vec<&String> = checked
        .iter()
        .filter(|k| k.starts_with("__") && *k != ROUTINE_BASH_SESSION_KEY)
        .collect();
    let files: Vec<&String> = checked.iter().filter(|k| !k.starts_with("__")).collect();
    let session_slots = MAX_SESSION_KEYS.saturating_sub(preserved.len());
    let capped_session = &session[session.len().saturating_sub(session_slots)..];
    let file_slots = MAX_CHECKED_ENTRIES.saturating_sub(preserved.len() + capped_session.len());
    let capped_files = &files[files.len().saturating_sub(file_slots)..];
    preserved
        .iter()
        .chain(capped_session.iter().copied())
        .chain(capped_files.iter().copied())
        .cloned()
        .collect()
}

pub type DirGateSpec = (String, Option<String>, String);

pub struct DenialOpts<'a> {
    pub cls: Option<&'a str>,
    pub dir_gate: Option<DirGateSpec>,
    pub batch_id: Option<String>,
    pub cap: Option<u64>,
}

pub struct Store {
    pub dir: PathBuf,
    pub file: PathBuf,
    pub session_key: String,
    idle_window: f64,
}

impl Store {
    pub fn new(dir: PathBuf, data: &Json, env: &Env) -> Store {
        let session_key = resolve_session_key(data, env);
        Store {
            file: dir.join(format!("state-{session_key}.json")),
            dir,
            idle_window: idle_window_for_key(&session_key),
            session_key,
        }
    }

    pub fn load(&self) -> State {
        let Ok(text) = fs::read_to_string(&self.file) else {
            return State::fresh();
        };
        match Json::parse(&text) {
            None | Some(Json::Null) => State::fresh(),
            Some(state) => {
                let state = State(state);
                if now_ms() - state.last_active() > self.idle_window {
                    let _ = fs::remove_file(&self.file);
                    return State::fresh();
                }
                if matches!(state.0, Json::Obj(_)) {
                    state
                } else {
                    State::fresh()
                }
            }
        }
    }

    pub fn save(&self, state: &State) -> bool {
        if fs::create_dir_all(&self.dir).is_err() {
            return false;
        }
        let s = state.json();
        let mut checked = state.checked();
        let mut last_active = match state.0.get("last_active") {
            Some(Json::Num(n)) => *n,
            _ => 0.0,
        };
        let mut denials = get_denial_count(s);
        let mut credited = get_credited_count(s);
        let mut dir_gates = get_dir_gates(s);
        let mut batch_locks = get_batch_locks(s);
        let mut denials_by_class = get_class_counts(s, "denials_by_class");
        let mut credited_by_class = get_class_counts(s, "credited_by_class");
        let mut sibling = get_sibling_allow_count(s);
        let mut cap = get_cap_allow_count(s);
        let mut trivial = get_trivial_allow_count(s);
        let mut readonly = get_routine_readonly_pass_count(s);
        if let Some(disk) = fs::read_to_string(&self.file)
            .ok()
            .and_then(|t| Json::parse(&t))
            .filter(|d| !matches!(d, Json::Null))
        {
            let d = Some(&disk);
            if let Some(Json::Arr(items)) = disk.get("checked") {
                let mut merged: Vec<String> = Vec::new();
                let mut seen = std::collections::HashSet::new();
                for key in items
                    .iter()
                    .filter_map(|i| i.as_str().map(str::to_string))
                    .chain(checked)
                {
                    if seen.insert(key.clone()) {
                        merged.push(key);
                    }
                }
                checked = merged;
            }
            if let Some(Json::Num(n)) = disk.get("last_active") {
                last_active = last_active.max(*n);
            }
            denials = denials.max(get_denial_count(d));
            credited = credited.max(get_credited_count(d));
            dir_gates = merge_dir_gates(&get_dir_gates(d), &dir_gates);
            batch_locks = merge_batch_locks(&get_batch_locks(d), &batch_locks);
            denials_by_class =
                merge_class_counts(&get_class_counts(d, "denials_by_class"), &denials_by_class);
            credited_by_class = merge_class_counts(
                &get_class_counts(d, "credited_by_class"),
                &credited_by_class,
            );
            sibling = sibling.max(get_sibling_allow_count(d));
            cap = cap.max(get_cap_allow_count(d));
            trivial = trivial.max(get_trivial_allow_count(d));
            readonly = readonly.max(get_routine_readonly_pass_count(d));
        }
        let num = |n: u64| Json::Num(n as f64);
        let final_state = Json::Obj(vec![
            (
                "checked".into(),
                Json::Arr(
                    prune_checked_entries(checked)
                        .into_iter()
                        .map(Json::Str)
                        .collect(),
                ),
            ),
            ("last_active".into(), Json::Num(last_active.max(now_ms()))),
            ("fact_force_denials".into(), num(denials)),
            ("fact_force_credited".into(), num(credited)),
            (
                "dir_gates".into(),
                dir_gates_json(&cap_dir_gates(&dir_gates)),
            ),
            (
                "batch_locks".into(),
                batch_locks_json(&cap_batch_locks(&batch_locks)),
            ),
            ("denials_by_class".into(), counts_json(&denials_by_class)),
            ("credited_by_class".into(), counts_json(&credited_by_class)),
            ("sibling_allows".into(), num(sibling)),
            ("cap_allows".into(), num(cap)),
            ("trivial_allows".into(), num(trivial)),
            ("routine_readonly_passes".into(), num(readonly)),
        ]);
        let tmp = PathBuf::from(format!(
            "{}.tmp.{}.{}",
            self.file.display(),
            std::process::id(),
            random_hex(4)
        ));
        if fs::write(&tmp, final_state.stringify_pretty()).is_err() {
            let _ = fs::remove_file(&tmp);
            return false;
        }
        match fs::rename(&tmp, &self.file) {
            Ok(()) => return true,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                let _ = fs::remove_file(&self.file);
                if fs::rename(&tmp, &self.file).is_ok() {
                    return true;
                }
            }
            Err(_) => {}
        }
        let _ = fs::remove_file(&tmp);
        false
    }

    pub fn mark_checked(&self, key: &str) -> bool {
        let state = self.load();
        if state.has(key) {
            return true;
        }
        self.save(&state.with_key(key))
    }

    pub fn is_checked(&self, keys: &[&str]) -> bool {
        let state = self.load();
        let checked = state.checked();
        let found = keys.iter().any(|k| checked.iter().any(|c| c == k));
        if found && now_ms() - state.last_active() > READ_HEARTBEAT_MS {
            self.save(&state);
        }
        found
    }

    fn mark_checked_with<T>(
        &self,
        key: &str,
        update: impl FnOnce(State) -> (State, T),
    ) -> (bool, T) {
        let (state, value) = update(self.load().with_key(key));
        (self.save(&state), value)
    }

    pub fn mark_denial(&self, key: &str, opts: DenialOpts) -> (bool, Option<u64>) {
        self.mark_checked_with(key, |mut state| {
            let s = state.json();
            let count = get_denial_count(s);
            if opts.cap.is_some_and(|cap| count >= cap) {
                let caps = get_cap_allow_count(s) + 1;
                state.set_count("cap_allows", caps);
                return (state, None);
            }
            let ordinal = count + 1;
            let by_class = opts
                .cls
                .map(|cls| increment_class_count(&get_class_counts(s, "denials_by_class"), cls));
            let gates = opts.dir_gate.as_ref().map(|(gate_key, turn, first)| {
                let gate = DirGate {
                    turn: turn.clone(),
                    at: now_ms(),
                    first: first.clone(),
                    ordinal,
                };
                with_entry(&get_dir_gates(s), gate_key, gate)
            });
            let locks = opts.batch_id.as_ref().map(|batch| {
                let lock = BatchLock {
                    batch: batch.clone(),
                    at: now_ms(),
                };
                with_entry(&get_batch_locks(s), key, lock)
            });
            state.set_count("fact_force_denials", ordinal);
            if let Some(c) = by_class {
                state.0.set("denials_by_class", counts_json(&c));
            }
            if let Some(g) = gates {
                state.0.set("dir_gates", dir_gates_json(&g));
            }
            if let Some(l) = locks {
                state.0.set("batch_locks", batch_locks_json(&l));
            }
            (state, Some(ordinal))
        })
    }

    pub fn mark_credit(&self, key: &str, cls: &str) -> bool {
        self.mark_checked_with(key, |mut state| {
            let s = state.json();
            let credited = get_credited_count(s) + 1;
            let by_class = increment_class_count(&get_class_counts(s, "credited_by_class"), cls);
            state.set_count("fact_force_credited", credited);
            state.0.set("credited_by_class", counts_json(&by_class));
            (state, ())
        })
        .0
    }

    pub fn mark_sibling(&self, key: &str) -> bool {
        self.mark_checked_with(key, |mut state| {
            let n = get_sibling_allow_count(state.json()) + 1;
            state.set_count("sibling_allows", n);
            (state, ())
        })
        .0
    }

    pub fn bump(&self, field: &str, get: fn(Option<&Json>) -> u64) -> bool {
        let mut state = self.load();
        let n = get(state.json()) + 1;
        state.set_count(field, n);
        self.save(&state)
    }

    pub fn find_sibling_gate(&self, key: &str, turn_id: Option<&str>) -> Option<DirGate> {
        let gates = get_dir_gates(self.load().json());
        let entry = lookup(&gates, key)?;
        let age = now_ms() - entry.at;
        if age.is_nan() || age < 0.0 || entry.ordinal < 1 {
            return None;
        }
        let ok = match turn_id {
            Some(turn) => entry.turn.as_deref() == Some(turn),
            None => entry.turn.is_none() && age <= SIBLING_NO_TURN_WINDOW_MS,
        };
        ok.then(|| entry.clone())
    }

    pub fn batch_lock(&self, key: &str) -> Option<BatchLock> {
        lookup(&get_batch_locks(self.load().json()), key).cloned()
    }
}
