use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::common::fs::read_file;
use crate::common::git::git;
use crate::output::write_stderr_line;
use crate::{Env, HookCtx, HookResult};

fn excluded() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"\.test\.[jt]sx?$|\.spec\.[jt]sx?$|\.config\.[jt]s$|scripts/|__tests__/|__mocks__/",
        )
        .expect("excluded")
    })
}

fn source_file() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\.tsx?$|\.jsx?$").expect("source"))
}

fn session_git_env(env: &Env) -> Env {
    env.iter()
        .filter(|(k, _)| !k.to_uppercase().starts_with("GIT_"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let env = session_git_env(ctx.env);
    if git(&["rev-parse", "--git-dir"], None, &env).is_none() {
        return HookResult::Text(ctx.raw.to_string());
    }
    let root = git(&["rev-parse", "--show-toplevel"], None, &env).unwrap_or_default();
    let modified = git(
        &["-c", "diff.relative=false", "diff", "--name-only", "HEAD"],
        None,
        &env,
    )
    .unwrap_or_default();
    let mut has_console = false;
    for file in modified.split('\n').filter(|f| !f.is_empty()) {
        if !source_file().is_match(file) || excluded().is_match(file) {
            continue;
        }
        let full = Path::new(&root).join(file);
        if !full.exists() {
            continue;
        }
        if read_file(&full).is_some_and(|content| content.contains("console.log")) {
            write_stderr_line(&format!("[Hook] WARNING: console.log found in {file}"));
            has_console = true;
        }
    }
    if has_console {
        write_stderr_line("[Hook] Remove console.log statements before committing");
    }
    HookResult::Text(ctx.raw.to_string())
}
