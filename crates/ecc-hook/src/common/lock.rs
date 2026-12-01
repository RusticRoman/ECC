use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::common::fs::ensure_dir;
use crate::common::js::{is_safe_integer, random_hex, Json};
use crate::common::time::{iso_now, mtime_ms, now_ms};

const INVALID_LOCK_STALE_MS: f64 = 5.0 * 60.0 * 1000.0;

pub struct SettingsLock {
    path: PathBuf,
    label: String,
    identity: (u64, u64),
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut text = path.as_os_str().to_owned();
    text.push(suffix);
    PathBuf::from(text)
}

fn identity(meta: &fs::Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

fn create(lock_path: &Path, label: &str) -> io::Result<SettingsLock> {
    let temp = with_suffix(
        lock_path,
        &format!(".create-{}-{}", std::process::id(), random_hex(8)),
    );
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        let metadata = format!(
            "{{\"pid\":{},\"startedAt\":\"{}\",\"token\":\"{}\"}}\n",
            std::process::id(),
            iso_now(),
            random_hex(16)
        );
        file.write_all(metadata.as_bytes())?;
        file.sync_all()?;
        let owned = identity(&file.metadata()?);
        drop(file);
        fs::hard_link(&temp, lock_path)?;
        Ok(owned)
    })();
    let _ = fs::remove_file(&temp);
    result.map(|owned| SettingsLock {
        path: lock_path.to_path_buf(),
        label: label.to_string(),
        identity: owned,
    })
}

fn process_alive(pid: f64) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid as i64) else {
        return true;
    };
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

fn inspect(lock_path: &Path) -> io::Result<(Option<Json>, fs::Metadata)> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(lock_path)?;
    let stats = file.metadata()?;
    let path_stats = fs::symlink_metadata(lock_path)?;
    if !stats.is_file() || !path_stats.is_file() || identity(&stats) != identity(&path_stats) {
        return Ok((None, stats));
    }
    let mut text = String::new();
    let metadata = Read::by_ref(&mut file)
        .take(4097)
        .read_to_string(&mut text)
        .ok()
        .filter(|&read| read <= 4096)
        .and_then(|_| Json::parse(&text));
    Ok((metadata, stats))
}

fn clear_stale_guard(recovery: &Path) -> bool {
    let Ok(stats) = fs::symlink_metadata(recovery) else {
        return false;
    };
    if !stats.is_dir() || now_ms() - mtime_ms(&stats) < INVALID_LOCK_STALE_MS {
        return false;
    }
    let quarantine = with_suffix(
        recovery,
        &format!("-stale-{}-{}", std::process::id(), random_hex(8)),
    );
    if fs::rename(recovery, &quarantine).is_err() {
        return false;
    }
    if !fs::symlink_metadata(&quarantine).is_ok_and(|m| identity(&m) == identity(&stats)) {
        if recovery.exists() || fs::rename(&quarantine, recovery).is_err() {
            let _ = fs::remove_dir_all(&quarantine);
        }
        return false;
    }
    fs::remove_dir_all(&quarantine).is_ok()
}

fn recover(lock_path: &Path, label: &str) -> io::Result<Option<SettingsLock>> {
    let recovery = with_suffix(lock_path, ".recover");
    let guard = fs::DirBuilder::new().mode(0o700).create(&recovery);
    let guard = match guard {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && clear_stale_guard(&recovery) => {
            fs::DirBuilder::new().mode(0o700).create(&recovery)
        }
        other => other,
    };
    match guard {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(None),
        Err(e) => return Err(e),
        Ok(()) => {}
    }
    let quarantine = with_suffix(
        lock_path,
        &format!(".stale-{}-{}", std::process::id(), random_hex(8)),
    );
    let result = (|| {
        let (metadata, stats) = match inspect(lock_path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return create(lock_path, label).map(Some)
            }
            other => other?,
        };
        let pid = metadata
            .as_ref()
            .and_then(|m| m.get("pid"))
            .and_then(Json::as_num)
            .filter(|n| is_safe_integer(*n) && *n > 0.0);
        let stale = match pid {
            Some(pid) => !process_alive(pid),
            None => now_ms() - mtime_ms(&stats) >= INVALID_LOCK_STALE_MS,
        };
        if !stale {
            return Ok(None);
        }
        fs::rename(lock_path, &quarantine)?;
        let moved = fs::symlink_metadata(&quarantine)?;
        if identity(&moved) != identity(&stats) {
            if !lock_path.exists() {
                fs::rename(&quarantine, lock_path)?;
            }
            return Ok(None);
        }
        let _ = fs::remove_file(&quarantine);
        create(lock_path, label).map(Some)
    })();
    let _ = fs::remove_dir_all(&recovery);
    let _ = fs::remove_file(&quarantine);
    result
}

pub fn acquire_settings_lock(
    settings_path: &Path,
    label: &str,
    timeout_ms: u64,
) -> Result<SettingsLock, String> {
    let lock_path = with_suffix(settings_path, ".ecc.lock");
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    ensure_dir(settings_path.parent().unwrap_or(Path::new(".")))?;
    loop {
        match create(&lock_path, label) {
            Ok(lock) => return Ok(lock),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
        match recover(&lock_path, label) {
            Ok(Some(lock)) => return Ok(lock),
            Ok(None) => {}
            Err(e)
                if e.kind() == io::ErrorKind::AlreadyExists
                    || (timeout_ms > 0 && e.kind() == io::ErrorKind::NotFound) => {}
            Err(e) => return Err(e.to_string()),
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(format!(
                "Another ECC process is updating {label}: {}. If no ECC process is active, inspect and remove {}.",
                settings_path.display(),
                lock_path.display()
            ));
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(10)));
    }
}

impl SettingsLock {
    pub fn release(self) -> Result<(), String> {
        let quarantine = with_suffix(
            &self.path,
            &format!(".release-{}-{}", std::process::id(), random_hex(8)),
        );
        fs::rename(&self.path, &quarantine).map_err(|e| e.to_string())?;
        let moved = fs::symlink_metadata(&quarantine).map_err(|e| e.to_string())?;
        if identity(&moved) != self.identity {
            if !self.path.exists() {
                fs::rename(&quarantine, &self.path).map_err(|e| e.to_string())?;
            }
            return Err(format!(
                "Refusing to release a changed {} lock: {}",
                self.label,
                self.path.display()
            ));
        }
        let _ = fs::remove_file(&quarantine);
        Ok(())
    }
}

const LOG_LOCK_WAIT_MS: u64 = 500;

pub struct LogLock {
    path: PathBuf,
    identity: (u64, u64),
}

fn publish_log_lock(lock_path: &Path) -> io::Result<LogLock> {
    let temp = with_suffix(
        lock_path,
        &format!(".create-{}-{}", std::process::id(), random_hex(8)),
    );
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(format!("{{\"pid\":{}}}", std::process::id()).as_bytes())?;
        file.sync_all()?;
        let owned = identity(&file.metadata()?);
        drop(file);
        fs::hard_link(&temp, lock_path)?;
        Ok(owned)
    })();
    let _ = fs::remove_file(&temp);
    result.map(|owned| LogLock {
        path: lock_path.to_path_buf(),
        identity: owned,
    })
}

fn reserve_quarantine(lock_path: &Path, phase: &str) -> io::Result<PathBuf> {
    let quarantine = with_suffix(
        lock_path,
        &format!(".{phase}-{}-{}", std::process::id(), random_hex(8)),
    );
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&quarantine)?;
    Ok(quarantine)
}

fn take_if_same(lock_path: &Path, phase: &str, owned: (u64, u64)) -> io::Result<bool> {
    let quarantine = reserve_quarantine(lock_path, phase)?;
    fs::rename(lock_path, &quarantine)?;
    if identity(&fs::symlink_metadata(&quarantine)?) != owned {
        fs::hard_link(&quarantine, lock_path)?;
        fs::remove_file(&quarantine)?;
        return Ok(false);
    }
    fs::remove_file(&quarantine)?;
    Ok(true)
}

fn inspect_log_lock(lock_path: &Path) -> Option<(u64, u64)> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(lock_path)
        .ok()?;
    let stats = file.metadata().ok()?;
    let named = fs::symlink_metadata(lock_path).ok()?;
    if !stats.is_file()
        || named.file_type().is_symlink()
        || identity(&stats) != identity(&named)
        || stats.len() > 4096
    {
        return None;
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(4097)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    let owner = Json::parse(std::str::from_utf8(&bytes).ok()?)?;
    let pid = owner
        .get("pid")
        .and_then(Json::as_num)
        .filter(|n| is_safe_integer(*n) && *n > 0.0)?;
    (!process_alive(pid)).then(|| identity(&stats))
}

fn replace_stale_log_lock(lock_path: &Path) -> Option<LogLock> {
    let owned = inspect_log_lock(lock_path)?;
    take_if_same(lock_path, "stale", owned)
        .ok()?
        .then(|| publish_log_lock(lock_path).ok())
        .flatten()
}

fn recover_log_lock(lock_path: &Path) -> Option<LogLock> {
    let guard_path = with_suffix(lock_path, ".recover");
    let guard = publish_log_lock(&guard_path)
        .ok()
        .or_else(|| replace_stale_log_lock(&guard_path))?;
    let result = replace_stale_log_lock(lock_path);
    let _ = guard.release();
    result
}

pub fn acquire_log_lock(file_path: &Path) -> Option<LogLock> {
    let lock_path = with_suffix(file_path, ".lock");
    let deadline = Instant::now() + Duration::from_millis(LOG_LOCK_WAIT_MS);
    loop {
        match publish_log_lock(&lock_path) {
            Ok(lock) => return Some(lock),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
        if let Some(lock) = recover_log_lock(&lock_path) {
            return Some(lock);
        }
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(10)));
    }
}

impl LogLock {
    pub fn release(self) -> io::Result<()> {
        if take_if_same(&self.path, "release", self.identity)? {
            Ok(())
        } else {
            Err(io::Error::other(
                "Command log lock changed owner before release",
            ))
        }
    }
}
