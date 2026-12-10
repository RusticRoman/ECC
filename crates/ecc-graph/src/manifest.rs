use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::model::{GraphError, RootIndex};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub roots: BTreeMap<String, RootEntry>,
    #[serde(default)]
    pub last_failure: Option<Failure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootEntry {
    pub dir: String,
    pub scip: String,
    pub built_at: u64,
    pub duration_ms: u64,
    pub head: String,
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub at: u64,
    pub fingerprint: String,
}

pub(crate) const INDEX_DIR: &str = ".ecc-graph";

pub fn index_dir(git_root: &Path) -> PathBuf {
    git_root.join(INDEX_DIR)
}

impl Manifest {
    pub fn read(dir: &Path) -> Result<Option<Manifest>, GraphError> {
        let path = dir.join("manifest.json");
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| GraphError::Decode {
                path,
                message: e.to_string(),
            })
    }

    pub fn write_atomic(&self, dir: &Path) -> Result<(), GraphError> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("manifest.json.{}.tmp", std::process::id()));
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(tmp, dir.join("manifest.json"))?;
        Ok(())
    }

    pub fn built(&self, git_root: &Path, roots: &[RootIndex]) -> Vec<RootIndex> {
        roots
            .iter()
            .filter(|r| {
                git_root.join(&r.scip).is_file()
                    && self.roots.get(&r.name).is_some_and(|e| e.dir == r.dir)
            })
            .cloned()
            .collect()
    }
}

impl RootEntry {
    pub(crate) fn built_for(&self, git_root: &Path, root: &RootIndex) -> bool {
        self.dir == root.dir && git_root.join(&self.scip).is_file()
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn hash_file(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| sha256_hex(&b))
}

pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
