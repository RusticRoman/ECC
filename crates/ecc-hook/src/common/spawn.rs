use std::io::{self, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::Env;

const KILL_GRACE: Duration = Duration::from_secs(1);
pub const MAX_CAPTURE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct Outcome {
    pub status: Option<i32>,
    pub signal: Option<i32>,
    pub error: Option<String>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Outcome {
    pub fn failure_reason(&self, signal_prefix: &str) -> Option<String> {
        if let Some(error) = &self.error {
            return Some(error.clone());
        }
        if let Some(signal) = self.signal {
            let name = signal_name(signal).map_or_else(|| format!("signal {signal}"), String::from);
            return Some(format!("{signal_prefix}{name}"));
        }
        if self.status.is_none() {
            return Some("missing exit status".to_string());
        }
        None
    }
}

pub fn signal_name(signal: i32) -> Option<&'static str> {
    Some(match signal {
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGILL => "SIGILL",
        libc::SIGTRAP => "SIGTRAP",
        libc::SIGABRT => "SIGABRT",
        libc::SIGBUS => "SIGBUS",
        libc::SIGFPE => "SIGFPE",
        libc::SIGKILL => "SIGKILL",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGUSR2 => "SIGUSR2",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGALRM => "SIGALRM",
        libc::SIGTERM => "SIGTERM",
        _ => return None,
    })
}

pub fn spawn_error(syscall: &str, command: &str, error: &io::Error) -> String {
    let code = match error.raw_os_error() {
        Some(libc::ENOENT) => "ENOENT",
        Some(libc::EACCES) => "EACCES",
        Some(libc::EPERM) => "EPERM",
        Some(libc::ENOTDIR) => "ENOTDIR",
        Some(libc::E2BIG) => "E2BIG",
        Some(libc::ENOEXEC) => "ENOEXEC",
        _ => return format!("{syscall} {command} {error}"),
    };
    format!("{syscall} {command} {code}")
}

pub fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = (&mut pipe).take(MAX_CAPTURE_BYTES).read_to_end(&mut buf);
            let _ = io::copy(&mut pipe, &mut io::sink());
        }
        let _ = tx.send(buf);
    });
    rx
}

pub fn wait_in_background(child: Child) -> (libc::pid_t, mpsc::Receiver<io::Result<ExitStatus>>) {
    let pid = child.id() as libc::pid_t;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut child = child;
        let _ = tx.send(child.wait());
    });
    (pid, rx)
}

pub fn terminate(pid: libc::pid_t, signal: libc::c_int) {
    unsafe {
        libc::kill(pid, signal);
    }
}

pub fn run_command(
    mut command: Command,
    label: &str,
    stdin: &[u8],
    timeout: Option<Duration>,
) -> Outcome {
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return Outcome {
                error: Some(spawn_error("spawnSync", label, &error)),
                ..Outcome::default()
            }
        }
    };
    let input = stdin.to_vec();
    let mut pipe = child.stdin.take();
    let writer = thread::spawn(move || {
        if let Some(pipe) = pipe.as_mut() {
            let _ = pipe.write_all(&input);
        }
        drop(pipe);
    });
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let (pid, rx) = wait_in_background(child);
    let wait_failed = || Err(io::Error::other("wait failed"));
    let mut timed_out = false;
    let status = match timeout {
        Some(limit) => match rx.recv_timeout(limit).ok().or_else(|| rx.try_recv().ok()) {
            Some(status) => status,
            None => {
                timed_out = true;
                terminate(pid, libc::SIGTERM);
                rx.recv_timeout(KILL_GRACE).unwrap_or_else(|_| {
                    terminate(pid, libc::SIGKILL);
                    rx.recv().unwrap_or_else(|_| wait_failed())
                })
            }
        },
        None => rx.recv().unwrap_or_else(|_| wait_failed()),
    };
    if !timed_out {
        let _ = writer.join();
    }
    let collect = |rx: mpsc::Receiver<Vec<u8>>| match timeout {
        Some(_) => rx.recv_timeout(KILL_GRACE).unwrap_or_default(),
        None => rx.recv().unwrap_or_default(),
    };
    let mut outcome = Outcome {
        stdout: collect(stdout),
        stderr: collect(stderr),
        ..Outcome::default()
    };
    match status {
        Ok(status) => {
            outcome.status = status.code();
            outcome.signal = status.signal();
        }
        Err(error) => outcome.error = Some(error.to_string()),
    }
    if timed_out {
        outcome.status = None;
        outcome.error = Some(format!("spawnSync {label} ETIMEDOUT"));
    }
    outcome
}

pub fn run_captured(
    env: &Env,
    bin: &str,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
) -> Outcome {
    let mut command = Command::new(bin);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    run_command(command, bin, b"", Some(timeout))
}
