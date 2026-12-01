use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::common::edit_accumulator::{accumulator_file, JS_TS_EXT};
use crate::common::formatter::{
    detect_formatter, find_project_root, resolve_formatter_bin, Formatter,
};
use crate::common::fs::{posix_basename, read_file};
use crate::common::js::{is_safe_integer, js_trim};
use crate::common::spawn::run_captured;
use crate::output::write_stderr;
use crate::{root, Env, HookCtx, HookResult};

const DEFAULT_TOTAL_BUDGET_MS: u64 = 270_000;
const MAX_TOTAL_BUDGET_MS: u64 = 270_000;
const TSC_ARGS: [&str; 5] = ["--no-install", "tsc", "--noEmit", "--pretty", "false"];

static TS_EXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.(?:[cm]?ts|tsx)$").unwrap());
static DIAGNOSTIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([^\r\n\x{2028}\x{2029}]+?)\([0-9]+,[0-9]+\): ").unwrap());

pub fn total_budget_ms(env: &Env) -> u64 {
    let raw = js_trim(
        env.get("ECC_STOP_FORMAT_TYPECHECK_BUDGET_MS")
            .map(String::as_str)
            .unwrap_or(""),
    );
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return DEFAULT_TOTAL_BUDGET_MS;
    }
    match raw.parse::<f64>() {
        Ok(n) if is_safe_integer(n) && n > 0.0 => (n as u64).min(MAX_TOTAL_BUDGET_MS),
        _ => DEFAULT_TOTAL_BUDGET_MS,
    }
}

pub fn per_batch_budget_ms(total_ms: u64, batches: usize) -> u64 {
    if batches > 0 {
        (total_ms / batches as u64).max(1)
    } else {
        60_000
    }
}

pub fn parse_accumulator(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    raw.split('\n')
        .map(js_trim)
        .filter(|l| !l.is_empty() && seen.insert(*l))
        .map(str::to_string)
        .collect()
}

pub fn is_plugin_clone_path(file: &str, cwd: &Path, home: &Path) -> bool {
    let resolved = root::resolve(cwd, Path::new(file));
    let mut roots = vec![cwd.join(".claude").join("plugins")];
    if !home.as_os_str().is_empty() {
        roots.push(home.join(".claude").join("plugins"));
    }
    roots.iter().any(|r| {
        resolved.strip_prefix(root::normalize(r)).is_ok_and(|rel| {
            !rel.as_os_str().is_empty() && !rel.to_string_lossy().starts_with("..")
        })
    })
}

pub fn diagnostic_matches_file(line: &str, paths: &[String]) -> bool {
    let Some(caps) = DIAGNOSTIC.captures(line) else {
        return false;
    };
    let file = caps[1].replace('\\', "/");
    paths.iter().any(|c| file == c.replace('\\', "/"))
}

fn group(batches: &mut Vec<(PathBuf, Vec<PathBuf>)>, key: PathBuf, file: PathBuf) {
    match batches.iter_mut().find(|(k, _)| *k == key) {
        Some((_, files)) => files.push(file),
        None => batches.push((key, vec![file])),
    }
}

fn format_batch(env: &Env, project_root: &Path, files: &[PathBuf], timeout_ms: u64) {
    let Some(formatter) = detect_formatter(project_root) else {
        return;
    };
    let resolved = resolve_formatter_bin(project_root, formatter, env);
    let existing: Vec<String> = files
        .iter()
        .filter(|f| f.exists())
        .map(|f| f.display().to_string())
        .collect();
    if existing.is_empty() {
        return;
    }
    let mut args = resolved.prefix;
    if formatter == Formatter::Biome {
        args.push("check".to_string());
    }
    args.push("--write".to_string());
    args.extend(existing);
    run_captured(
        env,
        &resolved.bin,
        &args,
        project_root,
        Duration::from_millis(timeout_ms),
    );
}

fn find_tsconfig_dir(file: &Path) -> Option<PathBuf> {
    let mut dir = file.parent()?.to_path_buf();
    let mut depth = 0;
    while dir.parent().is_some() && depth < 20 {
        if dir.join("tsconfig.json").exists() {
            return Some(dir);
        }
        dir = dir.parent()?.to_path_buf();
        depth += 1;
    }
    None
}

fn typecheck_batch(env: &Env, ts_dir: &Path, files: &[PathBuf], timeout_ms: u64) {
    let args: Vec<String> = TSC_ARGS.iter().map(|a| a.to_string()).collect();
    let outcome = run_captured(env, "npx", &args, ts_dir, Duration::from_millis(timeout_ms));
    if outcome.status == Some(0) {
        return;
    }
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&outcome.stdout),
        String::from_utf8_lossy(&outcome.stderr)
    );
    let lines: Vec<&str> = output.split('\n').collect();
    for file in files {
        let absolute = file.display().to_string();
        let relative = file
            .strip_prefix(ts_dir)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| absolute.clone());
        let candidates = [absolute, relative];
        let relevant: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|line| diagnostic_matches_file(line, &candidates))
            .take(10)
            .collect();
        if !relevant.is_empty() {
            let mut message = format!(
                "[Hook] TypeScript errors in {}:\n",
                posix_basename(&candidates[0])
            );
            for line in relevant {
                message.push_str(line);
                message.push('\n');
            }
            write_stderr(&message);
        }
    }
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let passthrough = HookResult::Text(ctx.raw.to_string());
    let accum = accumulator_file(ctx.raw, ctx.env);
    let Some(raw) = read_file(&accum) else {
        return passthrough;
    };
    let _ = std::fs::remove_file(&accum);
    let files = parse_accumulator(&raw);
    let cwd = root::cwd();
    let home = root::os_home(ctx.env);
    let eligible = |file: &String, ext: &Regex| -> Option<PathBuf> {
        if !ext.is_match(file) || is_plugin_clone_path(file, &cwd, &home) {
            return None;
        }
        let resolved = root::resolve(&cwd, Path::new(file));
        resolved.exists().then_some(resolved)
    };
    let mut by_root: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for resolved in files.iter().filter_map(|f| eligible(f, &JS_TS_EXT)) {
        let dir = resolved.parent().unwrap_or(Path::new("/")).to_path_buf();
        group(&mut by_root, find_project_root(&dir, ctx.env), resolved);
    }
    let mut by_tsconfig: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for resolved in files.iter().filter_map(|f| eligible(f, &TS_EXT)) {
        if let Some(dir) = find_tsconfig_dir(&resolved) {
            group(&mut by_tsconfig, dir, resolved);
        }
    }
    let per_batch =
        per_batch_budget_ms(total_budget_ms(ctx.env), by_root.len() + by_tsconfig.len());
    for (project_root, batch) in &by_root {
        format_batch(ctx.env, project_root, batch, per_batch);
    }
    for (ts_dir, batch) in &by_tsconfig {
        typecheck_batch(ctx.env, ts_dir, batch, per_batch);
    }
    passthrough
}
