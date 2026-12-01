pub mod common;
pub mod dispatch;
pub mod flags;
pub mod hooks;
pub mod input;
pub mod node_fallback;
pub mod output;
pub mod registry;
pub mod root;
pub mod watchdog;

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;

pub type Env = HashMap<String, String>;

pub struct HookCtx<'a> {
    pub hook_id: &'a str,
    pub raw: &'a str,
    pub truncated: bool,
    pub max_stdin: usize,
    pub plugin_root: PathBuf,
    pub env: &'a Env,
    pub context: &'a input::HookContext,
}

#[derive(Debug, Default, Clone)]
pub enum HookResult {
    #[default]
    Empty,
    Text(String),
    Object {
        stdout: Option<String>,
        stderr: Option<String>,
        exit_code: Option<i32>,
        additional_context: Option<Value>,
    },
}

pub fn env_snapshot() -> Env {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}
pub mod gateguard;
