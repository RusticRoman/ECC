use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use protobuf::Message;
use scip::types::Index;

use crate::fresh::check;
use crate::load::normalize;
use crate::lock::RebuildLock;
use crate::manifest::{hash_file, index_dir, now_secs, Failure, Manifest, RootEntry};
use crate::model::{Graph, GraphError, Kind, RootIndex};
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

pub const INDEXER_ENV: &str = "ECC_GRAPH_INDEXER";
pub const BIN_ENV: &str = "ECC_GRAPH_BIN";

#[derive(Debug, Clone, Default)]
pub struct Runner {
    pub indexer: Option<OsString>,
    pub bin: Option<PathBuf>,
    pub env: Vec<(String, String)>,
}

impl Runner {
    pub fn from_env() -> Runner {
        Runner {
            indexer: std::env::var_os(INDEXER_ENV),
            bin: std::env::var_os(BIN_ENV).map(PathBuf::from),
            env: Vec::new(),
        }
    }

    pub fn apply<'c>(&self, cmd: &'c mut Command) -> &'c mut Command {
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        if let Some(indexer) = &self.indexer {
            cmd.env(INDEXER_ENV, indexer);
        }
        if let Some(bin) = &self.bin {
            cmd.env(BIN_ENV, bin);
        }
        cmd
    }
}

pub fn index(
    git_root: &Path,
    only_stale: bool,
    runner: &Runner,
) -> Result<IndexReport, GraphError> {
    let roots = discover(git_root)?;
    let dir = index_dir(git_root);
    std::fs::create_dir_all(&dir)?;
    add_exclude(git_root)?;
    let _lock = match RebuildLock::inherited(git_root) {
        Some(lock) => lock,
        None => RebuildLock::try_take(git_root)?.ok_or_else(|| GraphError::Locked {
            pid: RebuildLock::holder(git_root),
        })?,
    };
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
            .is_some_and(|e| e.built_for(git_root, root));
        if only_stale && indexed && !fresh.changed.contains_key(&root.name) {
            continue;
        }
        match build(git_root, root, &files, &roots, runner) {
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
    let built = m.built(git_root, &roots);
    if !built.is_empty() && (!report.built.is_empty() || !dir.join(SYMBOLS).is_file()) {
        if let Err(e) = write_symbols(git_root, &dir, &built) {
            eprintln!("[ecc-graph] symbols.txt: {e}");
        }
    }
    if no_indexer {
        return Err(GraphError::IndexerMissing);
    }
    Ok(report)
}

const SYMBOLS: &str = "symbols.txt";

fn write_symbols(git_root: &Path, dir: &Path, roots: &[RootIndex]) -> Result<(), GraphError> {
    let g = Graph::load(git_root, roots)?;
    let names: BTreeSet<&str> = g
        .defs
        .iter()
        .filter(|d| {
            !d.is_test
                && matches!(
                    d.kind,
                    Kind::Function | Kind::Method | Kind::Struct | Kind::Enum | Kind::Trait
                )
        })
        .map(|d| d.name.as_str())
        .collect();
    let text: String = names.into_iter().flat_map(|n| [n, "\n"]).collect();
    let tmp = dir.join(format!("{SYMBOLS}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, dir.join(SYMBOLS))?;
    Ok(())
}

fn build(
    git_root: &Path,
    root: &RootIndex,
    files: &[String],
    roots: &[RootIndex],
    runner: &Runner,
) -> Result<RootEntry, GraphError> {
    let deps = crates(git_root, &root.dir)?.path_deps;
    let mut hashes: BTreeMap<String, String> = own_files(files, root, roots)
        .chain(deps.iter().flat_map(|d| rust_files_under(files, d)))
        .filter_map(|f| hash_file(&git_root.join(f)).map(|h| (f.clone(), h)))
        .collect();
    let head = git(git_root, &["rev-parse", "HEAD"]).unwrap_or_default();
    let scip = git_root.join(&root.scip);
    let tmp = scip.with_extension("scip.tmp");
    let start = Instant::now();
    let result = run_indexer(git_root, root, &tmp, runner).and_then(|()| {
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

fn run_indexer(
    git_root: &Path,
    root: &RootIndex,
    tmp: &Path,
    runner: &Runner,
) -> Result<(), GraphError> {
    let indexer = runner
        .indexer
        .clone()
        .unwrap_or_else(|| "rust-analyzer".into());
    let out = match runner
        .apply(&mut Command::new(indexer))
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

pub(crate) fn add_exclude(git_root: &Path) -> Result<(), GraphError> {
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
