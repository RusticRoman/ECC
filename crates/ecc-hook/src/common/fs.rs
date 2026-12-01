use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::common::js::JsError;
use crate::Env;

pub fn ensure_dir(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        return Ok(());
    }
    match fs::create_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(format!(
            "Failed to create directory '{}': {}",
            dir.display(),
            JsError::io(&e, "mkdir", dir).message
        )),
        _ => Ok(()),
    }
}

pub fn read_text_lossy(path: &Path) -> io::Result<String> {
    fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

pub fn read_file(path: &Path) -> Option<String> {
    read_text_lossy(path).ok()
}

pub fn realpath_or(path: &str) -> String {
    fs::canonicalize(path)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.to_string())
}

pub fn relative(from: &Path, to: &Path) -> String {
    let from: Vec<_> = from.components().collect();
    let to: Vec<_> = to.components().collect();
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = vec!["..".to_string(); from.len() - shared];
    parts.extend(
        to[shared..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

pub fn normalize_for_match(value: &str) -> String {
    value.replace('\\', "/").to_lowercase()
}

pub fn last_segment(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or("")
}

pub fn posix_basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or("")
}

pub fn node_tmpdir(env: &Env) -> PathBuf {
    let raw = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(|k| env.get(*k))
        .find(|v| !v.is_empty())
        .cloned()
        .unwrap_or_else(|| "/tmp".to_string());
    match raw.strip_suffix('/') {
        Some(stripped) if raw.len() > 1 => PathBuf::from(stripped),
        _ => PathBuf::from(raw),
    }
}
