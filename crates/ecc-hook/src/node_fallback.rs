use std::io::{Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::Env;

pub struct NodeCall<'a> {
    pub script: PathBuf,
    pub args: Vec<String>,
    pub stdin: &'a [u8],
    pub env: &'a Env,
    pub timeout: Option<Duration>,
    pub capture_stdout: bool,
    pub capture_stderr: bool,
}

#[derive(Debug, Default)]
pub struct NodeOutcome {
    pub status: Option<i32>,
    pub signal: Option<i32>,
    pub error: Option<String>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl NodeOutcome {
    pub fn failure_reason(&self, signal_prefix: &str) -> Option<String> {
        if let Some(error) = &self.error {
            return Some(error.clone());
        }
        if let Some(signal) = self.signal {
            return Some(format!("{signal_prefix}{}", signal_name(signal)));
        }
        if self.status.is_none() {
            return Some("missing exit status".to_string());
        }
        None
    }
}

pub fn signal_name(signal: i32) -> String {
    match signal {
        libc::SIGTERM => "SIGTERM".to_string(),
        libc::SIGKILL => "SIGKILL".to_string(),
        libc::SIGINT => "SIGINT".to_string(),
        libc::SIGHUP => "SIGHUP".to_string(),
        libc::SIGPIPE => "SIGPIPE".to_string(),
        libc::SIGABRT => "SIGABRT".to_string(),
        libc::SIGSEGV => "SIGSEGV".to_string(),
        other => format!("signal {other}"),
    }
}

const NODE: &str = "node";
const KILL_GRACE: Duration = Duration::from_secs(1);

pub fn run(call: NodeCall<'_>) -> NodeOutcome {
    let mut command = Command::new(NODE);
    command
        .arg(&call.script)
        .args(&call.args)
        .env_clear()
        .envs(call.env)
        .stdin(Stdio::piped())
        .stdout(if call.capture_stdout {
            Stdio::piped()
        } else {
            Stdio::inherit()
        })
        .stderr(if call.capture_stderr {
            Stdio::piped()
        } else {
            Stdio::inherit()
        });
    run_command(command, NODE, call.stdin, call.timeout)
}

pub fn run_command(
    mut command: Command,
    label: &str,
    stdin: &[u8],
    timeout: Option<Duration>,
) -> NodeOutcome {
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return NodeOutcome {
                error: Some(format!("spawnSync {label} {}", error_code(&error))),
                ..NodeOutcome::default()
            }
        }
    };
    let pid = child.id() as libc::pid_t;
    let input = stdin.to_vec();
    let mut stdin = child.stdin.take();
    let writer = thread::spawn(move || {
        if let Some(pipe) = stdin.as_mut() {
            let _ = pipe.write_all(&input);
        }
        drop(stdin);
    });
    let stdout_reader = drain(child.stdout.take());
    let stderr_reader = drain(child.stderr.take());
    let (tx, rx) = mpsc::channel();
    let waiter = thread::spawn(move || {
        let _ = tx.send(child.wait());
    });
    let mut timed_out = false;
    let status = match timeout {
        Some(limit) => match rx.recv_timeout(limit) {
            Ok(status) => status,
            Err(_) => {
                timed_out = true;
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
                rx.recv_timeout(KILL_GRACE).unwrap_or_else(|_| {
                    unsafe {
                        libc::kill(pid, libc::SIGKILL);
                    }
                    rx.recv()
                        .unwrap_or_else(|_| Err(std::io::Error::other("wait failed")))
                })
            }
        },
        None => rx
            .recv()
            .unwrap_or_else(|_| Err(std::io::Error::other("wait failed"))),
    };
    let _ = waiter.join();
    let _ = writer.join();
    let mut outcome = NodeOutcome {
        stdout: stdout_reader.join().unwrap_or_default(),
        stderr: stderr_reader.join().unwrap_or_default(),
        ..NodeOutcome::default()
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

fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    })
}

pub fn exec(script: PathBuf, args: &[&str], env: &Env) -> String {
    let error = Command::new(NODE)
        .arg(script)
        .args(args)
        .env_clear()
        .envs(env)
        .exec();
    format!("spawn {NODE} {}", error_code(&error))
}

fn error_code(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "ENOENT".to_string(),
        std::io::ErrorKind::PermissionDenied => "EACCES".to_string(),
        _ => error.to_string(),
    }
}
