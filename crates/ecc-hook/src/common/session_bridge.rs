use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::common::fs::node_tmpdir;
use crate::common::js::{random_hex, Json};
use crate::Env;

pub fn sanitize_bridge_session_id(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.contains('/') || raw.contains('\\') || raw.contains("..") {
        return None;
    }
    let mut safe = String::new();
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            safe.push(c);
        } else {
            safe.push_str(&"_".repeat(c.len_utf16()));
        }
    }
    safe.truncate(64);
    (!safe.is_empty()).then_some(safe)
}

pub fn resolve_session_id(input: &Json, env: &Env) -> Option<String> {
    input
        .get("session_id")
        .and_then(Json::as_str)
        .and_then(sanitize_bridge_session_id)
        .or_else(|| {
            env.get("ECC_SESSION_ID")
                .and_then(|v| sanitize_bridge_session_id(v))
        })
        .or_else(|| {
            env.get("CLAUDE_SESSION_ID")
                .and_then(|v| sanitize_bridge_session_id(v))
        })
}

pub fn bridge_path(session_id: &str, env: &Env) -> PathBuf {
    node_tmpdir(env).join(format!("ecc-metrics-{session_id}.json"))
}

pub fn read_json(path: &Path) -> Option<Json> {
    let text = fs::read(path).ok()?;
    Json::parse(&String::from_utf8_lossy(&text))
}

pub fn read_bridge(session_id: &str, env: &Env) -> Option<Json> {
    read_json(&bridge_path(session_id, env))
}

pub fn read_context_observation(session_id: &str, env: &Env) -> Option<(f64, f64)> {
    let path = node_tmpdir(env).join(format!("ecc-metrics-{session_id}.context.json"));
    let observation = read_json(&path)?;
    let remaining = observation
        .get("remaining")
        .and_then(Json::as_num)
        .filter(|r| (0.0..=100.0).contains(r))?;
    let observed_at = observation
        .get("observedAt")
        .and_then(Json::as_num)
        .filter(|n| n.is_finite())?;
    Some((remaining, observed_at))
}

pub fn rename_with_retry(tmp: &Path, target: &Path) -> io::Result<()> {
    let mut attempt = 0;
    loop {
        match fs::rename(tmp, target) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let retry = matches!(
                    e.raw_os_error(),
                    Some(libc::EPERM | libc::EACCES | libc::EBUSY)
                );
                if attempt + 1 >= 5 || !retry {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(20 << attempt));
                attempt += 1;
            }
        }
    }
}

pub fn write_bridge_atomic(session_id: &str, data: &Json, env: &Env) -> io::Result<()> {
    write_json_atomic(&bridge_path(session_id, env), data)
}

pub fn write_json_atomic(target: &Path, data: &Json) -> io::Result<()> {
    let mut tmp = target.as_os_str().to_owned();
    tmp.push(format!(".{}.{}.tmp", std::process::id(), random_hex(4)));
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, data.stringify())?;
    rename_with_retry(&tmp, target).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}
