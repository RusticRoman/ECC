mod support;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use ecc_hook::common::lock::{acquire_log_lock, acquire_settings_lock};
use support::temp_dir;

fn dead_pid() -> u32 {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", path.display()))
}

fn write_owner(path: &Path) {
    std::fs::write(path, format!("{{\"pid\":{}}}", dead_pid())).unwrap();
}

#[test]
fn stale_recovery_guard_is_removed() {
    //! A recovery guard orphaned by a crashed process no longer blocks lock recovery forever.
    let dir = temp_dir("lock-recover");
    let settings = dir.join("settings.json");
    let lock = suffixed(&settings, ".ecc.lock");
    let guard = suffixed(&lock, ".recover");
    write_owner(&lock);
    std::fs::create_dir(&guard).unwrap();
    std::fs::File::open(&guard)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(600))
        .unwrap();
    let held =
        acquire_settings_lock(&settings, "settings", 0).expect("stale guard blocks recovery");
    assert!(!guard.exists());
    held.release().unwrap();

    let log = dir.join("commands.log");
    let log_lock = suffixed(&log, ".lock");
    let log_guard = suffixed(&log_lock, ".recover");
    write_owner(&log_lock);
    write_owner(&log_guard);
    let held = acquire_log_lock(&log).expect("stale log guard blocks recovery");
    assert!(!log_guard.exists());
    held.release().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
