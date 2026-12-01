use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::project_detect::ext_name;
use crate::common::formatter::{
    detect_formatter, find_project_root, resolve_formatter_bin, Formatter,
};
use crate::common::fs::posix_basename;
use crate::common::js::{js_trim, Json};
use crate::node_fallback::{run_command, NodeOutcome};
use crate::output::write_stderr;
use crate::{root, Env, HookCtx, HookResult};

const TIMEOUT: Duration = Duration::from_millis(15_000);

fn exec(env: &Env, bin: &str, args: &[String], cwd: &Path) -> NodeOutcome {
    let mut command = Command::new(bin);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    run_command(command, bin, b"", Some(TIMEOUT))
}

fn log(message: &str) {
    write_stderr(&format!("{message}\n"));
}

fn flag(env: &Env, key: &str) -> bool {
    env.get(key).is_some_and(|v| v.to_lowercase() == "true")
}

fn run_formatter(env: &Env, file: &str, ext: &str, fix: bool, strict: bool) {
    let project_root = find_project_root(Path::new(file).parent().unwrap_or(Path::new("/")), env);
    let Some(formatter) = detect_formatter(&project_root) else {
        return;
    };
    if formatter == Formatter::Biome && [".ts", ".tsx", ".js", ".jsx"].contains(&ext) {
        return;
    }
    let resolved = resolve_formatter_bin(&project_root, formatter, env);
    let mut args = resolved.prefix;
    let label = match formatter {
        Formatter::Biome => {
            args.extend(["check".to_string(), file.to_string()]);
            if fix {
                args.push("--write".to_string());
            }
            "Biome"
        }
        Formatter::Prettier => {
            args.push(if fix { "--write" } else { "--check" }.to_string());
            args.push(file.to_string());
            "Prettier"
        }
    };
    let result = exec(env, &resolved.bin, &args, &project_root);
    if result.status != Some(0) && strict {
        log(&format!("[QualityGate] {label} check failed for {file}"));
    }
}

fn maybe_run(env: &Env, file_path: &str) {
    let Ok(real) = fs::canonicalize(root::resolve(&root::cwd(), Path::new(file_path))) else {
        return;
    };
    let file = real.display().to_string();
    let ext = ext_name(posix_basename(&file)).to_lowercase();
    let fix = flag(env, "ECC_QUALITY_GATE_FIX");
    let strict = flag(env, "ECC_QUALITY_GATE_STRICT");
    let cwd = root::cwd();
    if [".ts", ".tsx", ".js", ".jsx", ".json", ".md"].contains(&ext.as_str()) {
        run_formatter(env, &file, &ext, fix, strict);
        return;
    }
    if ext == ".go" {
        if fix {
            let result = exec(env, "gofmt", &["-w".to_string(), file.clone()], &cwd);
            if result.status != Some(0) && strict {
                log(&format!("[QualityGate] gofmt failed for {file}"));
            }
        } else if strict {
            let result = exec(env, "gofmt", &["-l".to_string(), file.clone()], &cwd);
            if result.status != Some(0) {
                log(&format!("[QualityGate] gofmt failed for {file}"));
            } else if !js_trim(&String::from_utf8_lossy(&result.stdout)).is_empty() {
                log(&format!("[QualityGate] gofmt check failed for {file}"));
            }
        }
        return;
    }
    if ext == ".py" {
        let mut args = vec!["format".to_string()];
        if !fix {
            args.push("--check".to_string());
        }
        args.push(file.clone());
        let result = exec(env, "ruff", &args, &cwd);
        if result.status != Some(0) && strict {
            log(&format!("[QualityGate] Ruff check failed for {file}"));
        }
    }
}

pub fn run(ctx: &HookCtx) -> HookResult {
    if let Some(input) = Json::parse(ctx.raw).filter(|i| *i != Json::Null) {
        let file_path = input
            .get("tool_input")
            .and_then(|t| t.get("file_path"))
            .filter(|v| v.truthy())
            .map(Json::to_js_string)
            .unwrap_or_default();
        if !file_path.is_empty() {
            maybe_run(ctx.env, &file_path);
        }
    }
    HookResult::Text(ctx.raw.to_string())
}
