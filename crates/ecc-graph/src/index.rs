use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use protobuf::Message;
use scip::types::Index;

use crate::fresh::check;
use crate::load::normalize;
use crate::manifest::{hash_file, index_dir, now_secs, Failure, Manifest, RootEntry};
use crate::model::{GraphError, RootIndex};
use crate::roots::{crates, discover, git, git_files, own_files, rust_files_under};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexReport {
    pub built: Vec<Built>,
    pub failed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    pub name: String,
    pub duration_ms: u64,
}

pub fn index(git_root: &Path, only_stale: bool) -> Result<IndexReport, GraphError> {
    let roots = discover(git_root)?;
    let dir = index_dir(git_root);
    std::fs::create_dir_all(&dir)?;
    add_exclude(git_root)?;
    let _lock = Lock::acquire(git_root)?;
    let old = Manifest::read(&dir).ok().flatten();
    let fresh = check(git_root, &roots, old.as_ref());
    let mut m = old.unwrap_or_default();
    m.roots
        .retain(|name, _| roots.iter().any(|r| r.name == *name));
    let files = git_files(git_root);
    let mut report = IndexReport::default();
    let mut no_indexer = false;
    for root in &roots {
        let indexed = m
            .roots
            .get(&root.name)
            .is_some_and(|e| git_root.join(&e.scip).is_file());
        if only_stale && indexed && !fresh.changed.contains_key(&root.name) {
            continue;
        }
        match build(git_root, root, &files, &roots) {
            Ok(entry) => {
                report.built.push(Built {
                    name: root.name.clone(),
                    duration_ms: entry.duration_ms,
                });
                m.roots.insert(root.name.clone(), entry);
            }
            Err(GraphError::IndexerMissing) => {
                no_indexer = true;
                break;
            }
            Err(e) => {
                eprintln!("[ecc-graph] {e}");
                report.failed.push(root.name.clone());
            }
        }
    }
    m.last_failure = (no_indexer || !report.failed.is_empty()).then(|| Failure {
        at: now_secs(),
        fingerprint: check(git_root, &roots, Some(&m)).fingerprint,
    });
    m.write_atomic(&dir)?;
    if no_indexer {
        return Err(GraphError::IndexerMissing);
    }
    Ok(report)
}

fn build(
    git_root: &Path,
    root: &RootIndex,
    files: &[String],
    roots: &[RootIndex],
) -> Result<RootEntry, GraphError> {
    let deps = crates(git_root, &root.dir)
        .map(|c| c.path_deps)
        .unwrap_or_default();
    let mut hashes: BTreeMap<String, String> = own_files(files, root, roots)
        .chain(deps.iter().flat_map(|d| rust_files_under(files, d)))
        .filter_map(|f| hash_file(&git_root.join(f)).map(|h| (f.clone(), h)))
        .collect();
    let head = git(git_root, &["rev-parse", "HEAD"]).unwrap_or_default();
    let scip = git_root.join(&root.scip);
    let tmp = scip.with_extension("scip.tmp");
    let start = Instant::now();
    let result = run_indexer(git_root, root, &tmp).and_then(|()| {
        let bytes = std::fs::read(&tmp)?;
        Index::parse_from_bytes(&bytes).map_err(|e| GraphError::Decode {
            path: tmp.clone(),
            message: e.to_string(),
        })
    });
    let duration_ms = start.elapsed().as_millis() as u64;
    let index = match result {
        Ok(index) => index,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    for doc in &index.documents {
        let path = normalize(&root.dir, &doc.relative_path);
        if let Entry::Vacant(slot) = hashes.entry(path) {
            if let Some(h) = hash_file(&git_root.join(slot.key())) {
                slot.insert(h);
            }
        }
    }
    std::fs::rename(&tmp, &scip)?;
    Ok(RootEntry {
        dir: root.dir.clone(),
        scip: root.scip.to_string_lossy().into_owned(),
        built_at: now_secs(),
        duration_ms,
        head: head.trim().to_string(),
        files: hashes,
    })
}

fn run_indexer(git_root: &Path, root: &RootIndex, tmp: &Path) -> Result<(), GraphError> {
    let indexer = std::env::var_os("ECC_GRAPH_INDEXER").unwrap_or_else(|| "rust-analyzer".into());
    let out = match Command::new(indexer)
        .args(["scip", "."])
        .arg("--output")
        .arg(tmp)
        .current_dir(git_root.join(&root.dir))
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => out,
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(GraphError::IndexerMissing),
        Err(e) => return Err(e.into()),
    };
    let mut stderr = std::io::stderr();
    let _ = stderr.write_all(&out.stdout);
    let _ = stderr.write_all(&out.stderr);
    let text = String::from_utf8_lossy(&out.stderr);
    if text.contains("rust-analyzer")
        && (text.contains("Unknown binary") || text.contains("is not installed"))
    {
        return Err(GraphError::IndexerMissing);
    }
    if !out.status.success() {
        return Err(GraphError::Indexer {
            dir: root.dir.clone(),
            message: out.status.to_string(),
        });
    }
    Ok(())
}

fn add_exclude(git_root: &Path) -> Result<(), GraphError> {
    let Some(rel) = git(git_root, &["rev-parse", "--git-path", "info/exclude"]) else {
        return Err(GraphError::NotGitRepo);
    };
    let path = git_root.join(rel.trim());
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    if text.lines().any(|l| l.trim() == ".ecc-graph/") {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().append(true).create(true).open(&path)?;
    let sep = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    writeln!(file, "{sep}.ecc-graph/")?;
    Ok(())
}

pub(crate) fn lock_path(git_root: &Path) -> PathBuf {
    index_dir(git_root).join("rebuild.lock")
}

pub(crate) fn lock_holder(lock: &Path) -> Option<i32> {
    std::fs::read_to_string(lock).ok()?.trim().parse().ok()
}

pub(crate) fn alive(pid: i32) -> bool {
    pid > 0 && unsafe { libc::kill(pid, 0) == 0 }
}

fn write_pid_file(lock: &Path, pid: i32) -> std::io::Result<PathBuf> {
    let tmp = lock.with_extension(format!("lock.{}", std::process::id()));
    std::fs::write(&tmp, pid.to_string())?;
    Ok(tmp)
}

pub(crate) fn set_lock(lock: &Path, pid: i32) -> std::io::Result<()> {
    let tmp = write_pid_file(lock, pid)?;
    std::fs::rename(tmp, lock)
}

pub(crate) fn take_lock(lock: &Path, pid: i32) -> std::io::Result<Option<i32>> {
    let tmp = write_pid_file(lock, pid)?;
    let result = link_lock(&tmp, lock, pid);
    let _ = std::fs::remove_file(&tmp);
    result
}

fn link_lock(tmp: &Path, lock: &Path, pid: i32) -> std::io::Result<Option<i32>> {
    for _ in 0..2 {
        match std::fs::hard_link(tmp, lock) {
            Ok(()) => return Ok(None),
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
            Err(_) => {}
        }
        match lock_holder(lock) {
            Some(h) if h == pid => return Ok(None),
            Some(h) if alive(h) => return Ok(Some(h)),
            _ => {
                let _ = std::fs::remove_file(lock);
            }
        }
    }
    Ok(Some(lock_holder(lock).unwrap_or(0)))
}

struct Lock {
    path: PathBuf,
    pid: i32,
}

impl Lock {
    fn acquire(git_root: &Path) -> Result<Lock, GraphError> {
        let path = lock_path(git_root);
        let pid = std::process::id() as i32;
        let parent = unsafe { libc::getppid() };
        match take_lock(&path, pid)? {
            None => {}
            Some(h) if h == parent => set_lock(&path, pid)?,
            Some(h) => return Err(GraphError::Locked { pid: h }),
        }
        Ok(Lock { path, pid })
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if lock_holder(&self.path) == Some(self.pid) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}
