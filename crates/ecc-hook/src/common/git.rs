use std::path::Path;
use std::process::{Command, Stdio};

use crate::common::fs::realpath_or;
use crate::common::js::js_trim;
use crate::common::spawn::run_command;
use crate::{root, Env};

pub fn git(args: &[&str], cwd: Option<&Path>, env: &Env) -> Option<String> {
    git_timeout(args, cwd, env, None)
}

pub fn git_timeout(
    args: &[&str],
    cwd: Option<&Path>,
    env: &Env,
    timeout: Option<std::time::Duration>,
) -> Option<String> {
    let mut command = Command::new("git");
    command
        .args(args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let outcome = run_command(command, "git", b"", timeout);
    if outcome.error.is_some() || outcome.status != Some(0) {
        return None;
    }
    if timeout.is_some() && outcome.stdout.len().max(outcome.stderr.len()) > 1024 * 1024 {
        return None;
    }
    Some(js_trim(&String::from_utf8_lossy(&outcome.stdout)).to_string())
}

pub fn repo_identity(dir: &Path, env: &Env) -> Option<String> {
    let target = root::resolve(&root::cwd(), dir);
    let output = git(&["rev-parse", "--git-common-dir"], Some(&target), env)?;
    if output.is_empty() {
        return None;
    }
    let common = root::resolve(&target, Path::new(&output));
    Some(realpath_or(&common.display().to_string()))
}

pub fn project_name(cwd: Option<&Path>, env: &Env) -> Option<String> {
    let base = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
    };
    git(&["rev-parse", "--show-toplevel"], cwd, env)
        .and_then(|top| base(Path::new(&top)))
        .or_else(|| base(&cwd.map_or_else(root::cwd, Path::to_path_buf)))
}
