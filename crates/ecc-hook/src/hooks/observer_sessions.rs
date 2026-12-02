use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::common::fs::ensure_dir;
use crate::common::js::{js_trim, JsError};
use crate::common::project::ProjectContext;
use crate::common::session::sanitize_session_id;
use crate::common::time::iso_now;

fn lease_dir(context: &ProjectContext) -> PathBuf {
    context.project_dir.join(".observer-sessions")
}

pub fn remove_session_lease(context: &ProjectContext, session_id: &str) {
    if let Some(id) = sanitize_session_id(session_id) {
        let _ = fs::remove_file(lease_dir(context).join(format!("{id}.json")));
    }
}

pub fn count_session_leases(context: &ProjectContext) -> Result<usize, JsError> {
    let dir = lease_dir(context);
    if !dir.exists() {
        return Ok(0);
    }
    let listing = fs::read_dir(&dir).map_err(|e| JsError::io(&e, "scandir", &dir))?;
    Ok(listing
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".json"))
        .count())
}

fn rm_force(path: &Path) -> Result<(), JsError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(JsError::io(&e, "rm", path)),
    }
}

fn signal(pid: &str, sig: libc::c_int) -> bool {
    match pid.parse::<i32>() {
        Ok(pid) if pid > 0 => unsafe { libc::kill(pid, sig) == 0 },
        _ => false,
    }
}

pub fn stop_observer(context: &ProjectContext) -> Result<bool, JsError> {
    let pid_file = context.project_dir.join(".observer.pid");
    if !pid_file.exists() {
        return Ok(false);
    }
    let bytes = fs::read(&pid_file).map_err(|e| JsError::io(&e, "read", &pid_file))?;
    let text = String::from_utf8_lossy(&bytes);
    let pid = js_trim(&text);
    let numeric = !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit());
    if !numeric || pid == "0" || pid == "1" {
        rm_force(&pid_file)?;
        return Ok(false);
    }
    let pid = pid.trim_start_matches('0');
    if !signal(pid, 0) {
        rm_force(&pid_file)?;
        return Ok(false);
    }
    if !signal(pid, libc::SIGTERM) {
        return Ok(false);
    }
    rm_force(&pid_file)?;
    rm_force(&context.project_dir.join(".observer-signal-counter"))?;
    Ok(true)
}

pub fn write_session_lease(
    context: &ProjectContext,
    session_id: &str,
    cwd: &Path,
) -> Result<(), String> {
    let lease_dir = lease_dir(context);
    let lease_file = lease_dir.join(format!("{session_id}.json"));
    ensure_dir(&lease_dir)?;
    let payload = format!(
        "{{\n  \"sessionId\": {},\n  \"cwd\": {},\n  \"pid\": {},\n  \"updatedAt\": {},\n  \"hook\": \"SessionStart\",\n  \"projectRoot\": {}\n}}\n",
        Value::from(session_id),
        Value::from(cwd.display().to_string()),
        std::process::id(),
        Value::from(iso_now()),
        Value::from(context.project_root.clone())
    );
    fs::write(&lease_file, payload).map_err(|e| JsError::io(&e, "open", &lease_file).message)
}
