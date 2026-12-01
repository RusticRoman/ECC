use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::node_fallback::{run_command, NodeOutcome};
use crate::Env;

pub fn run_captured(
    env: &Env,
    bin: &str,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
) -> NodeOutcome {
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
