use std::path::{Path, PathBuf};

use crate::common::js::js_trim;
use crate::root;
use crate::Env;

pub fn state_dir(env: &Env) -> PathBuf {
    match env
        .get("ECC_PLAN_CANVAS_STATE_DIR")
        .map(|v| js_trim(v))
        .filter(|v| !v.is_empty())
    {
        Some(dir) => root::resolve(&root::cwd(), Path::new(dir)),
        None => root::claude_default(env).join("plan-canvas"),
    }
}

pub fn sessions_file(env: &Env) -> PathBuf {
    state_dir(env).join("sessions.json")
}
