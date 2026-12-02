use serde_json::{json, Value};

use super::posttooluse_dispatcher::{SubHook, ASYNC_HOOKS, SYNC_HOOKS};
use crate::registry::HOOKS;
use crate::{HookCtx, HookResult};

fn sub_hooks(hooks: &[SubHook], mode: &str) -> Vec<Value> {
    hooks
        .iter()
        .map(|h| json!({"id": h.id, "matcher": h.matcher, "profiles": h.profiles, "mode": mode}))
        .collect()
}

pub fn list() -> Value {
    let hooks: Vec<Value> = HOOKS
        .iter()
        .filter(|h| !h.id.starts_with("--"))
        .map(|h| json!({"id": h.id, "flagId": h.flag_id, "profiles": h.profiles}))
        .collect();
    let mut dispatcher = sub_hooks(&SYNC_HOOKS, "sync");
    dispatcher.extend(sub_hooks(&ASYNC_HOOKS, "async"));
    json!({"hooks": hooks, "dispatcher": dispatcher})
}

pub fn run(_ctx: &HookCtx) -> HookResult {
    HookResult::Text(format!("{}\n", list()))
}
