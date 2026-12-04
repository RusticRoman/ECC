use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::index::Runner;
use crate::lock::{keep_open_across_exec, RebuildLock, LOCK_FD_ENV};
use crate::manifest::{hash_file, index_dir, sha256_hex, Manifest};
use crate::model::RootIndex;
use crate::roots::{git_files, own_files, shown};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rebuild {
    Started,
    Running { secs: u64 },
    Backoff,
    Failed(String),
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
            .filter(|e| e.built_for(git_root, root));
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

pub fn ensure_rebuild(
    git_root: &Path,
    f: &Freshness,
    m: Option<&Manifest>,
    runner: &Runner,
) -> Rebuild {
    if f.is_fresh() {
        return Rebuild::None;
    }
    let lock = match RebuildLock::try_take(git_root) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            return Rebuild::Running {
                secs: RebuildLock::held_secs(git_root),
            }
        }
        Err(e) => return Rebuild::Failed(e.to_string()),
    };
    if m.and_then(|m| m.last_failure.as_ref())
        .is_some_and(|fail| fail.fingerprint == f.fingerprint)
    {
        return Rebuild::Backoff;
    }
    match spawn(git_root, lock, runner) {
        Ok(()) => Rebuild::Started,
        Err(e) => Rebuild::Failed(e.to_string()),
    }
}

fn spawn(git_root: &Path, mut lock: RebuildLock, runner: &Runner) -> std::io::Result<()> {
    let bin = match &runner.bin {
        Some(bin) => bin.clone(),
        None => std::env::current_exe()?,
    };
    let log = File::create(index_dir(git_root).join("rebuild.log"))?;
    let fd = lock.fd();
    let mut cmd = Command::new(bin);
    runner
        .apply(cmd.arg("index"))
        .env(LOCK_FD_ENV, fd.to_string())
        .current_dir(git_root)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .process_group(0);
    unsafe {
        cmd.pre_exec(move || {
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            keep_open_across_exec(fd)
        });
    }
    let child = cmd.spawn()?;
    let _ = lock.write_pid(child.id());
    Ok(())
}

pub fn status_lines(f: &Freshness, r: &Rebuild, m: Option<&Manifest>) -> Vec<String> {
    let n = f.changed_files.len();
    let mut lines = Vec::new();
    match r {
        Rebuild::Started => {
            let last = m
                .and_then(|m| m.roots.values().map(|e| e.duration_ms).max())
                .map(|ms| format!(" (last took {} s)", (ms + 500) / 1000))
                .unwrap_or_default();
            lines.push(if n > 0 {
                format!(
                    "[ecc-graph] stale: {n} files changed; rebuild started{last}, answering from old index"
                )
            } else {
                format!("[ecc-graph] rebuild started{last}")
            });
        }
        Rebuild::Running { secs } => lines.push(format!(
            "[ecc-graph] stale: rebuild running for {secs} s, answering from old index"
        )),
        Rebuild::Backoff | Rebuild::Failed(_) | Rebuild::None if n > 0 => lines.push(format!(
            "[ecc-graph] stale: {n} files changed since index (run: ecc-graph index)"
        )),
        _ => {}
    }
    lines.extend(note_lines(f, r));
    lines
}

pub fn note_lines(f: &Freshness, r: &Rebuild) -> Vec<String> {
    let mut lines = Vec::new();
    match r {
        Rebuild::Backoff => {
            lines.push("[ecc-graph] last rebuild failed, see .ecc-graph/rebuild.log".to_string())
        }
        Rebuild::Failed(e) => lines.push(format!("[ecc-graph] cannot start rebuild: {e}")),
        _ => {}
    }
    lines.extend(
        f.missing
            .iter()
            .map(|d| format!("[ecc-graph] not indexed: {d}")),
    );
    lines
}
