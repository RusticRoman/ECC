use std::path::Path;
use std::time::Duration;

use super::{block_no_verify, dev_command};
use crate::common::edit_accumulator::JS_TS_EXT;
use crate::common::formatter::{
    detect_formatter, find_project_root, resolve_formatter_bin, Formatter,
};
use crate::common::js::Json;
use crate::common::spawn::run_captured;
use crate::{root, Env, HookCtx, HookResult};

const FORMAT_TIMEOUT: Duration = Duration::from_millis(15_000);

const DEV_SERVER_BLOCK: &str = "[Hook] BLOCKED: Dev server must run in tmux for log access\n\
[Hook] Use: tmux new-session -d -s dev \"npm run dev\"\n\
[Hook] Then: tmux attach -t dev\n";

fn tool_input_field(raw: &str, key: &str) -> Option<String> {
    Json::parse(raw)?
        .get("tool_input")?
        .get(key)
        .filter(|v| v.truthy())
        .map(Json::to_js_string)
}

pub fn block_no_verify(ctx: &HookCtx) -> HookResult {
    block_no_verify::run(ctx.raw, ctx.env)
}

pub fn dev_server_block(ctx: &HookCtx) -> HookResult {
    let command = tool_input_field(ctx.raw, "command").unwrap_or_default();
    if !cfg!(windows) && dev_command::is_dev_server_command(&command) {
        return HookResult::Object {
            stdout: None,
            stderr: Some(DEV_SERVER_BLOCK.to_string()),
            exit_code: Some(2),
            additional_context: None,
        };
    }
    HookResult::Empty
}

fn format_file(env: &Env, file_path: &str) {
    let resolved = root::resolve(&root::cwd(), Path::new(file_path));
    let project_root = find_project_root(resolved.parent().unwrap_or(Path::new("/")), env);
    let Some(formatter) = detect_formatter(&project_root) else {
        return;
    };
    let bin = resolve_formatter_bin(&project_root, formatter, env);
    let mut args = bin.prefix;
    if formatter == Formatter::Biome {
        args.push("check".to_string());
    }
    args.push("--write".to_string());
    args.push(resolved.display().to_string());
    run_captured(env, &bin.bin, &args, &project_root, FORMAT_TIMEOUT);
}

pub fn post_edit_format(ctx: &HookCtx) -> HookResult {
    if let Some(file_path) = tool_input_field(ctx.raw, "file_path") {
        if JS_TS_EXT.is_match(&file_path) {
            format_file(ctx.env, &file_path);
        }
    }
    HookResult::Empty
}
