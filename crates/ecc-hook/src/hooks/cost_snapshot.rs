use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::common::fs::{node_tmpdir, read_text_lossy};
use crate::common::js::{is_safe_integer, js_number, random_hex, sha256_hex, JsError, Json};
use crate::common::time::{date_parse, mtime_ms, now_ms};
use crate::output::write_stderr;
use crate::root;
use crate::Env;
use sha2::{Digest, Sha256};

pub const SCHEMA_VERSION: &str = "ecc.cost-snapshot.v1";
const SNAPSHOT_DIRECTORY: &str = "cost-snapshots";
const COST_LOG_FILENAME: &str = "costs.jsonl";
const READ_CHUNK_BYTES: usize = 64 * 1024;
const MAX_JSONL_LINE_BYTES: usize = 1024 * 1024;
const MAX_SCAN_BYTES: u64 = 16 * 1024 * 1024;
const FINGERPRINT_WINDOW_BYTES: u64 = 256;
const PRUNE_INTERVAL_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
const SNAPSHOT_MAX_AGE_MS: f64 = 30.0 * 24.0 * 60.0 * 60.0 * 1000.0;
const MAX_SNAPSHOTS: usize = 512;
const WARNING_CACHE_PREFIX: &str = "ecc-cost-snapshot-warnings-";

type Fingerprint = [String; 3];

use crate::common::session_bridge::sanitize_bridge_session_id;

fn assert_safe(session_id: &str) -> Result<(), JsError> {
    if sanitize_bridge_session_id(session_id).as_deref() == Some(session_id) {
        Ok(())
    } else {
        Err(JsError::plain("Cost snapshot requires a safe session ID"))
    }
}

pub fn snapshot_path(metrics_dir: &Path, session_id: &str) -> Result<PathBuf, JsError> {
    assert_safe(session_id)?;
    Ok(metrics_dir
        .join(SNAPSHOT_DIRECTORY)
        .join(format!("session-{session_id}.json")))
}

fn finite_non_negative(value: Option<&Json>) -> bool {
    matches!(value, Some(Json::Num(n)) if n.is_finite() && *n >= 0.0)
}

pub fn is_valid_row(row: &Json, session_id: &str) -> bool {
    row.get("session_id").and_then(Json::as_str) == Some(session_id)
        && finite_non_negative(row.get("estimated_cost_usd"))
        && finite_non_negative(row.get("input_tokens"))
        && finite_non_negative(row.get("output_tokens"))
}

fn num(row: &Json, key: &str) -> f64 {
    row.get(key).and_then(Json::as_num).unwrap_or(f64::NAN)
}

fn timestamp(row: &Json) -> f64 {
    row.get("timestamp")
        .and_then(Json::as_str)
        .and_then(date_parse)
        .unwrap_or(f64::NAN)
}

fn choose_newer(current: Option<Json>, next: Json) -> Json {
    let Some(current) = current else {
        return next;
    };
    let keys = ["input_tokens", "output_tokens", "estimated_cost_usd"];
    let next_dominates = keys.iter().all(|k| num(&next, k) >= num(&current, k));
    let current_dominates = keys.iter().all(|k| num(&current, k) >= num(&next, k));
    if next_dominates && !current_dominates {
        return next;
    }
    if current_dominates && !next_dominates {
        return current;
    }
    let (n, c) = (timestamp(&next), timestamp(&current));
    if n.is_finite() && c.is_finite() {
        return if n >= c { next } else { current };
    }
    next
}

struct Stat {
    size: u64,
    identity: String,
    mtime_ms: f64,
}

fn fstat(file: &File, path: &Path) -> Result<Stat, JsError> {
    use std::os::unix::fs::MetadataExt;
    let meta = file
        .metadata()
        .map_err(|e| JsError::io(&e, "fstat", path))?;
    Ok(Stat {
        size: meta.len(),
        identity: format!(
            "{}:{}",
            js_number(meta.dev() as f64),
            js_number(meta.ino() as f64)
        ),
        mtime_ms: mtime_ms(&meta),
    })
}

fn hash_window(file: &File, position: u64, length: u64) -> String {
    let mut buffer = vec![0u8; length as usize];
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read_at(&mut buffer[filled..], position + filled as u64) {
            Ok(0) | Err(_) => break,
            Ok(n) => filled += n,
        }
    }
    sha256_hex(&buffer)
}

fn fingerprint(file: &File, offset: u64) -> Fingerprint {
    let window = FINGERPRINT_WINDOW_BYTES.min(offset);
    let middle = (offset - window) / 2;
    [
        hash_window(file, 0, window),
        hash_window(file, middle, window),
        hash_window(file, offset - window, window),
    ]
}

fn fingerprint_json(print: &Fingerprint) -> Json {
    Json::Obj(vec![
        ("start".to_string(), Json::Str(print[0].clone())),
        ("middle".to_string(), Json::Str(print[1].clone())),
        ("end".to_string(), Json::Str(print[2].clone())),
    ])
}

fn fingerprint_matches(stored: Option<&Json>, print: &Fingerprint) -> bool {
    let Some(stored) = stored else {
        return false;
    };
    ["start", "middle", "end"]
        .iter()
        .zip(print.iter())
        .all(|(key, value)| stored.get(key).and_then(Json::as_str) == Some(value.as_str()))
}

struct Base {
    row: Option<Json>,
    offset: u64,
    discarding: bool,
}

fn valid_base(snapshot: &Json, file: &File, stat: &Stat, session_id: &str) -> Option<Base> {
    if snapshot.get("schema_version").and_then(Json::as_str) != Some(SCHEMA_VERSION) {
        return None;
    }
    let row = match snapshot.get("row") {
        Some(Json::Null) => None,
        Some(row) if is_valid_row(row, session_id) => Some(row.clone()),
        _ => return None,
    };
    let source = snapshot.get("source")?;
    if source.get("identity").and_then(Json::as_str) != Some(stat.identity.as_str()) {
        return None;
    }
    let offset = source.get("offset_bytes").and_then(Json::as_num)?;
    if !is_safe_integer(offset) || offset < 0.0 {
        return None;
    }
    if offset > stat.size as f64 {
        return None;
    }
    let offset = offset as u64;
    if offset == stat.size && source.get("mtime_ms").and_then(Json::as_num) != Some(stat.mtime_ms) {
        return None;
    }
    if !fingerprint_matches(source.get("fingerprint"), &fingerprint(file, offset)) {
        return None;
    }
    Some(Base {
        row,
        offset,
        discarding: source.get("discarding_line") == Some(&Json::Bool(true)),
    })
}

struct LineScan<'a> {
    session_id: &'a str,
    latest: Option<Json>,
    committed: Option<Json>,
    pending: Vec<u8>,
    discarding: bool,
    malformed: u64,
    invalid: u64,
    malformed_hash: Sha256,
    invalid_hash: Sha256,
}

impl LineScan<'_> {
    fn process(&mut self, line: &[u8], committed: bool) {
        let text = String::from_utf8_lossy(line);
        if crate::common::js::js_trim(&text).is_empty() {
            return;
        }
        let row = match Json::parse(&text) {
            Some(Json::Null) | None => {
                if committed {
                    self.malformed += 1;
                    self.malformed_hash.update(text.as_bytes());
                    self.malformed_hash.update(b"\0");
                }
                return;
            }
            Some(row) => row,
        };
        if row.get("session_id").and_then(Json::as_str) != Some(self.session_id) {
            return;
        }
        if !is_valid_row(&row, self.session_id) {
            if committed {
                self.invalid += 1;
                self.invalid_hash.update(text.as_bytes());
                self.invalid_hash.update(b"\0");
            }
            return;
        }
        if committed {
            self.committed = Some(choose_newer(self.committed.take(), row.clone()));
        }
        self.latest = Some(choose_newer(self.latest.take(), row));
    }

    fn segment(&mut self, segment: &[u8], terminated: bool) {
        if self.discarding {
            self.discarding = !terminated;
            return;
        }
        if self.pending.len() + segment.len() > MAX_JSONL_LINE_BYTES {
            let remaining = MAX_JSONL_LINE_BYTES.saturating_sub(self.pending.len());
            self.malformed += 1;
            self.malformed_hash.update(&self.pending);
            self.malformed_hash
                .update(&segment[..remaining.min(segment.len())]);
            self.malformed_hash.update(b"\0<oversized>");
            self.pending.clear();
            self.discarding = !terminated;
            return;
        }
        self.pending.extend_from_slice(segment);
        if !terminated {
            return;
        }
        let line = std::mem::take(&mut self.pending);
        self.process(&line, true);
        self.discarding = false;
    }

    fn chunk(&mut self, chunk: &[u8], absolute_start: u64, processed: u64) -> u64 {
        let mut next = processed;
        let mut start = 0;
        while let Some(index) = chunk[start..].iter().position(|b| *b == b'\n') {
            let newline = start + index;
            self.segment(&chunk[start..newline], true);
            next = absolute_start + newline as u64 + 1;
            start = newline + 1;
        }
        self.segment(&chunk[start..], false);
        if self.discarding {
            next = absolute_start + chunk.len() as u64;
        }
        next
    }
}

fn signature(count: u64, hash: Sha256) -> Option<String> {
    (count > 0).then(|| {
        hash.finalize()
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect()
    })
}

struct ScanResult {
    latest: Option<Json>,
    committed: Option<Json>,
    processed: u64,
    discarding: bool,
    malformed: u64,
    invalid: u64,
    malformed_signature: Option<String>,
    invalid_signature: Option<String>,
}

fn scan_range(
    file: &File,
    start: u64,
    end: u64,
    session_id: &str,
    base: Option<Base>,
) -> ScanResult {
    let (row, discarding) = base.map_or((None, false), |b| (b.row, b.discarding));
    let mut scan = LineScan {
        session_id,
        latest: row.clone(),
        committed: row,
        pending: Vec::new(),
        discarding,
        malformed: 0,
        invalid: 0,
        malformed_hash: Sha256::new(),
        invalid_hash: Sha256::new(),
    };
    let mut buffer = vec![0u8; READ_CHUNK_BYTES];
    let mut position = start;
    let mut processed = start;
    while position < end {
        let want = (READ_CHUNK_BYTES as u64).min(end - position) as usize;
        let read = match file.read_at(&mut buffer[..want], position) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        processed = scan.chunk(&buffer[..read], position, processed);
        position += read as u64;
    }
    if !scan.pending.is_empty() {
        let line = std::mem::take(&mut scan.pending);
        scan.process(&line, false);
    }
    ScanResult {
        latest: scan.latest,
        committed: scan.committed,
        processed,
        discarding: scan.discarding,
        malformed: scan.malformed,
        invalid: scan.invalid,
        malformed_signature: signature(scan.malformed, scan.malformed_hash),
        invalid_signature: signature(scan.invalid, scan.invalid_hash),
    }
}

fn write_file_atomic(
    path: &Path,
    content: &str,
    before_rename: impl Fn() -> Result<(), JsError>,
) -> Result<(), JsError> {
    let resolved = root::resolve(&root::cwd(), path);
    let parent = resolved
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/"));
    let base = resolved
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = parent.join(format!(
        ".{base}.{}.{}.tmp",
        std::process::id(),
        random_hex(8)
    ));
    fs::create_dir_all(&parent).map_err(|e| JsError::io(&e, "mkdir", &parent))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .map_err(|e| JsError::io(&e, "open", &temp))?;
    let result = (|| {
        file.write_all(content.as_bytes())
            .map_err(|e| JsError::io(&e, "write", &temp))?;
        file.sync_all()
            .map_err(|e| JsError::io(&e, "fsync", &temp))?;
        drop(file);
        before_rename()?;
        fs::rename(&temp, &resolved)
            .map_err(|e| JsError::io_dest(&e, "rename", &temp, Some(&resolved)))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn write_snapshot(
    metrics_dir: &Path,
    session_id: &str,
    scan: &ScanResult,
    file: &File,
    costs_path: &Path,
    stat: &Stat,
) -> Result<(), JsError> {
    if let Some(row) = &scan.committed {
        if !is_valid_row(row, session_id) {
            return Ok(());
        }
    }
    let offset = scan.processed;
    let print = fingerprint(file, offset);
    let snapshot = Json::Obj(vec![
        (
            "schema_version".to_string(),
            Json::Str(SCHEMA_VERSION.to_string()),
        ),
        (
            "source".to_string(),
            Json::Obj(vec![
                ("identity".to_string(), Json::Str(stat.identity.clone())),
                ("offset_bytes".to_string(), Json::Num(offset as f64)),
                ("mtime_ms".to_string(), Json::Num(stat.mtime_ms)),
                ("discarding_line".to_string(), Json::Bool(scan.discarding)),
                ("fingerprint".to_string(), fingerprint_json(&print)),
            ]),
        ),
        (
            "row".to_string(),
            scan.committed.clone().unwrap_or(Json::Null),
        ),
    ]);
    let target = snapshot_path(metrics_dir, session_id)?;
    write_file_atomic(&target, &snapshot.stringify(), || {
        let current = fstat(file, costs_path)?;
        if current.size < offset {
            return Err(JsError::plain(
                "Cost log was truncated during snapshot publication",
            ));
        }
        if current.size == offset && current.mtime_ms != stat.mtime_ms {
            return Err(JsError::plain(
                "Cost log changed during snapshot publication",
            ));
        }
        if fingerprint(file, offset) != print {
            return Err(JsError::plain(
                "Cost log prefix changed during snapshot publication",
            ));
        }
        Ok(())
    })
}

#[derive(Default)]
pub struct SnapshotRead {
    pub row: Option<Json>,
    pub malformed: u64,
    pub invalid: u64,
    pub malformed_signature: Option<String>,
    pub invalid_signature: Option<String>,
    pub snapshot_error: Option<JsError>,
}

fn refresh(metrics_dir: &Path, session_id: &str) -> Result<SnapshotRead, JsError> {
    assert_safe(session_id)?;
    let costs_path = metrics_dir.join(COST_LOG_FILENAME);
    let file = File::open(&costs_path).map_err(|e| JsError::io(&e, "open", &costs_path))?;
    let stat = fstat(&file, &costs_path)?;
    let snapshot = read_text_lossy(&snapshot_path(metrics_dir, session_id)?)
        .ok()
        .and_then(|text| Json::parse(&text));
    let base = snapshot.and_then(|s| valid_base(&s, &file, &stat, session_id));
    let start = base.as_ref().map_or(0, |b| b.offset);
    if let Some(base) = base.as_ref().filter(|b| b.offset == stat.size) {
        return Ok(SnapshotRead {
            row: base.row.clone(),
            ..SnapshotRead::default()
        });
    }
    let end = stat.size.min(start + MAX_SCAN_BYTES);
    let scan = scan_range(&file, start, end, session_id, base);
    let snapshot_error = if scan.committed.is_none() && scan.processed == 0 {
        None
    } else {
        write_snapshot(metrics_dir, session_id, &scan, &file, &costs_path, &stat).err()
    };
    Ok(SnapshotRead {
        row: scan.latest,
        malformed: scan.malformed,
        invalid: scan.invalid,
        malformed_signature: scan.malformed_signature,
        invalid_signature: scan.invalid_signature,
        snapshot_error,
    })
}

pub fn read_snapshot(metrics_dir: &Path, session_id: &str) -> Result<SnapshotRead, JsError> {
    match refresh(metrics_dir, session_id) {
        Err(error) if error.code == "ENOENT" => Ok(SnapshotRead::default()),
        other => other,
    }
}

fn needs_separator(costs_path: &Path) -> Result<bool, JsError> {
    let file = match File::open(costs_path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(JsError::io(&e, "open", costs_path)),
    };
    let size = fstat(&file, costs_path)?.size;
    if size == 0 {
        return Ok(false);
    }
    let mut last = [0u8; 1];
    let read = file
        .read_at(&mut last, size - 1)
        .map_err(|e| JsError::io(&e, "read", costs_path))?;
    Ok(read == 1 && last[0] != b'\n')
}

pub fn append_row(
    metrics_dir: &Path,
    session_id: &str,
    row: &Json,
    env: &Env,
) -> Result<(), JsError> {
    assert_safe(session_id)?;
    if !is_valid_row(row, session_id) {
        return Err(JsError::plain(
            "Cost snapshot requires valid non-negative numeric totals for its session",
        ));
    }
    let costs_path = metrics_dir.join(COST_LOG_FILENAME);
    let prefix = if needs_separator(&costs_path)? {
        "\n"
    } else {
        ""
    };
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(&costs_path)
        .and_then(|mut f| f.write_all(format!("{prefix}{}\n", row.stringify()).as_bytes()))
        .map_err(|e| JsError::io(&e, "open", &costs_path))?;
    if let Some(error) = refresh(metrics_dir, session_id)?.snapshot_error {
        return Err(error);
    }
    if let Err(error) = prune(metrics_dir) {
        let _ = warn_failure("retention", metrics_dir, session_id, &error, env);
    }
    Ok(())
}

fn prune(metrics_dir: &Path) -> Result<(), JsError> {
    let dir = metrics_dir.join(SNAPSHOT_DIRECTORY);
    let now = now_ms();
    let marker = dir.join(".last-prune");
    fs::create_dir_all(&dir).map_err(|e| JsError::io(&e, "mkdir", &dir))?;
    let listing = fs::read_dir(&dir).map_err(|e| JsError::io(&e, "scandir", &dir))?;
    let mut names = Vec::new();
    for entry in listing.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
        if is_file && name.starts_with("session-") && name.len() > 13 && name.ends_with(".json") {
            names.push(name);
        }
    }
    match fs::metadata(&marker) {
        Ok(meta) => {
            if now - mtime_ms(&meta) < PRUNE_INTERVAL_MS && names.len() <= MAX_SNAPSHOTS {
                return Ok(());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(JsError::io(&e, "stat", &marker)),
    }
    let mut snapshots = Vec::new();
    for name in names {
        let path = dir.join(name);
        let meta = fs::metadata(&path).map_err(|e| JsError::io(&e, "stat", &path))?;
        snapshots.push((path, mtime_ms(&meta)));
    }
    snapshots.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (index, (path, recorded)) in snapshots.iter().enumerate() {
        if index < MAX_SNAPSHOTS && now - recorded <= SNAPSHOT_MAX_AGE_MS {
            continue;
        }
        match fs::metadata(path) {
            Ok(meta) if mtime_ms(&meta) <= *recorded => match fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(JsError::io(&e, "rm", path)),
            },
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(JsError::io(&e, "stat", path)),
        }
    }
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&marker)
        .and_then(|mut f| f.write_all(js_number(now).as_bytes()))
        .map_err(|e| JsError::io(&e, "open", &marker))
}

pub fn warn_failure(
    kind: &str,
    metrics_dir: &Path,
    session_id: &str,
    error: &JsError,
    env: &Env,
) -> Result<(), JsError> {
    let target = snapshot_path(metrics_dir, session_id)?;
    let signature = format!("{kind}:{}:{}", target.display(), error.code);
    let resolved = root::resolve(&root::cwd(), metrics_dir);
    let key =
        sha256_hex(format!("{}\0{session_id}\0{kind}\0{signature}", resolved.display()).as_bytes());
    let claim = node_tmpdir(env).join(format!("{WARNING_CACHE_PREFIX}{}.claim", &key[..16]));
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&claim);
    if matches!(&created, Err(e) if e.kind() == io::ErrorKind::AlreadyExists) {
        return Ok(());
    }
    write_stderr(&format!(
        "[cost-snapshot] {kind} failed for session {session_id}: {}\n",
        error.message
    ));
    Ok(())
}
