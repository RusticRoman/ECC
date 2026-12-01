use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::common::spawn::{run_command, spawn_error, Outcome};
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

const NODE: &str = "node";

pub fn run(call: NodeCall<'_>) -> Outcome {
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

pub fn exec(script: PathBuf, args: &[&str], env: &Env) -> String {
    let error = Command::new(NODE)
        .arg(script)
        .args(args)
        .env_clear()
        .envs(env)
        .exec();
    spawn_error("spawn", NODE, &error)
}
