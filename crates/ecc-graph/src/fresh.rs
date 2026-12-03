use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::index::{alive, lock_holder, lock_path, set_lock, take_lock};
use crate::manifest::{hash_file, index_dir, sha256_hex, Manifest};
use crate::model::RootIndex;
use crate::roots::{git_files, own_files};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Freshness {
    pub changed: BTreeMap<String, usize>,
    pub changed_files: Vec<String>,
    pub missing: Vec<String>,
    pub fingerprint: String,
}

impl Freshness {
    pub fn is_fresh(&self) -> bool {
        self.changed.is_empty() && self.missing.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rebuild {
    Started,
    Running { secs: u64 },
    Backoff,
    None,
}

pub fn check(git_root: &Path, roots: &[RootIndex], m: Option<&Manifest>) -> Freshness {
    let files = git_files(git_root);
    let mut hashes: HashMap<String, Option<String>> = HashMap::new();
    let mut hash = |path: &str| {
        hashes
            .entry(path.to_string())
            .or_insert_with(|| hash_file(&git_root.join(path)))
            .clone()
    };
    let mut f = Freshness::default();
    let mut changed_files = BTreeMap::new();
    for root in roots {
        let entry = m
            .and_then(|m| m.roots.get(&root.name))
            .filter(|e| git_root.join(&e.scip).is_file());
        let Some(entry) = entry else {
            f.missing.push(shown(&root.dir));
            continue;
        };
        let mut n = 0;
        for (path, old) in &entry.files {
            let now = hash(path);
            if now.as_ref() != Some(old) {
                n += 1;
                changed_files.insert(path.clone(), now.unwrap_or_else(|| "deleted".into()));
            }
        }
        for path in own_files(&files, root, roots) {
            if entry.files.contains_key(path) {
                continue;
            }
            if let Some(h) = hash(path) {
                n += 1;
                changed_files.insert(path.clone(), h);
            }
        }
        if n > 0 {
            f.changed.insert(root.name.clone(), n);
        }
    }
    let mut print = String::new();
    for (path, h) in &changed_files {
        print.push_str(&format!("{path}\0{h}\n"));
    }
    for dir in &f.missing {
        print.push_str(&format!("missing\0{dir}\n"));
    }
    f.fingerprint = sha256_hex(print.as_bytes());
    f.changed_files = changed_files.into_keys().collect();
    f
}

fn shown(dir: &str) -> String {
    if dir.is_empty() { "." } else { dir }.to_string()
}

pub fn ensure_rebuild(git_root: &Path, f: &Freshness, m: Option<&Manifest>) -> Rebuild {
    if f.is_fresh() {
        return Rebuild::None;
    }
    let lock = lock_path(git_root);
    if std::fs::create_dir_all(index_dir(git_root)).is_err() {
        return Rebuild::None;
    }
    if let Some(r) = running(&lock) {
        return r;
    }
    if m.and_then(|m| m.last_failure.as_ref())
        .is_some_and(|fail| fail.fingerprint == f.fingerprint)
    {
        return Rebuild::Backoff;
    }
    let me = std::process::id() as i32;
    match take_lock(&lock, me) {
        Ok(None) => {}
        Ok(Some(_)) => return running(&lock).unwrap_or(Rebuild::Running { secs: 0 }),
        Err(_) => return Rebuild::None,
    }
    match spawn(git_root) {
        Some(pid) => {
            let _ = set_lock(&lock, pid);
            Rebuild::Started
        }
        None => {
            let _ = std::fs::remove_file(&lock);
            Rebuild::None
        }
    }
}

fn running(lock: &Path) -> Option<Rebuild> {
    let pid = lock_holder(lock)?;
    if !alive(pid) {
        return None;
    }
    let secs = std::fs::metadata(lock)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map_or(0, |d| d.as_secs());
    Some(Rebuild::Running { secs })
}

fn spawn(git_root: &Path) -> Option<i32> {
    let bin = match std::env::var_os("ECC_GRAPH_BIN") {
        Some(bin) => bin.into(),
        None => std::env::current_exe().ok()?,
    };
    let log = File::create(index_dir(git_root).join("rebuild.log")).ok()?;
    let child = Command::new(bin)
        .args(["index", "--background"])
        .current_dir(git_root)
        .stdin(Stdio::null())
        .stdout(log.try_clone().ok()?)
        .stderr(log)
        .process_group(0)
        .spawn()
        .ok()?;
    Some(child.id() as i32)
}

pub fn status_lines(f: &Freshness, r: &Rebuild, m: Option<&Manifest>) -> Vec<String> {
    let n = f.changed_files.len();
    let mut lines = Vec::new();
    match r {
        Rebuild::Started if n > 0 => {
            let last = m
                .and_then(|m| m.roots.values().map(|e| e.duration_ms).max())
                .map(|ms| format!(" (last took {} s)", (ms + 500) / 1000))
                .unwrap_or_default();
            lines.push(format!(
                "[ecc-graph] stale: {n} files changed; rebuild started{last}, answering from old index"
            ));
        }
        Rebuild::Running { secs } => lines.push(format!(
            "[ecc-graph] stale: rebuild running for {secs} s, answering from old index"
        )),
        Rebuild::Backoff | Rebuild::None if n > 0 => lines.push(format!(
            "[ecc-graph] stale: {n} files changed since index (run: ecc-graph index)"
        )),
        _ => {}
    }
    if *r == Rebuild::Backoff {
        lines.push("[ecc-graph] last rebuild failed, see .ecc-graph/rebuild.log".to_string());
    }
    lines.extend(
        f.missing
            .iter()
            .map(|d| format!("[ecc-graph] not indexed: {d}")),
    );
    lines
}
