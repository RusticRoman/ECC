use std::io::Write;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::Env;

pub const DEFAULT_HARD_DEADLINE_MS: u64 = 330_000;
pub const PARENT_POLL_MS: u64 = 2000;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn resolve_deadline(now: u64, env: &Env) -> u64 {
    let hard = now + DEFAULT_HARD_DEADLINE_MS;
    let inherited = env
        .get("ECC_HOOK_DEADLINE_MS")
        .and_then(|v| v.trim().parse::<u64>().ok());
    match inherited {
        Some(d) if d > now => hard.min(d),
        _ => hard,
    }
}

fn fire(reason: &str, label: &str) -> ! {
    let _ = std::io::stderr()
        .write_all(format!("[Hook] watchdog: {reason}; exiting {label}\n").as_bytes());
    std::process::exit(0);
}

pub fn install(label: &'static str, env: &Env) {
    let start = now_ms();
    let delay = resolve_deadline(start, env).saturating_sub(start);
    let start_ppid = std::os::unix::process::parent_id();
    thread::spawn(move || {
        let deadline = start + delay;
        loop {
            let now = now_ms();
            if now >= deadline {
                fire(&format!("deadline of {delay}ms passed"), label);
            }
            let wait = (deadline - now).min(PARENT_POLL_MS);
            thread::sleep(Duration::from_millis(wait));
            if start_ppid > 1 {
                let gone = std::os::unix::process::parent_id() != start_ppid
                    || unsafe { libc::kill(start_ppid as libc::pid_t, 0) } != 0
                        && std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM);
                if gone {
                    fire(&format!("parent process {start_ppid} is gone"), label);
                }
            }
        }
    });
}
