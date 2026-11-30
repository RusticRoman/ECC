use crate::hooks::js_json::{js_trim, JsError, Json};
use crate::hooks::observer_sessions::{
    alias_contexts, count_session_leases, remove_session_lease, resolve_project_context,
    sanitize_session_id, stop_observer,
};
use crate::output::write_stderr;
use crate::{Env, HookCtx, HookResult};

fn log(message: &str) {
    write_stderr(&format!("[SessionEnd] {message}\n"));
}

fn hook_session_id(raw: &str, env: &Env) -> String {
    let parsed = Json::parse(raw);
    let from_input = match &parsed {
        Some(input @ Json::Obj(_)) => input.get("session_id").and_then(Json::as_str),
        _ => None,
    };
    let id = [
        from_input,
        env.get("ECC_SESSION_ID").map(String::as_str),
        env.get("CLAUDE_SESSION_ID").map(String::as_str),
    ]
    .into_iter()
    .flatten()
    .find(|value| !js_trim(value).is_empty())
    .unwrap_or_default()
    .to_string();
    id
}

fn cleanup(session_id: &str, env: &Env) -> Result<(), JsError> {
    let observer = resolve_project_context(env)?;
    let aliases = alias_contexts(&observer, env);
    let contexts: Vec<_> = std::iter::once(&observer).chain(aliases.iter()).collect();
    for context in &contexts {
        remove_session_lease(context, session_id);
    }
    let mut remaining = 0;
    for context in &contexts {
        remaining += count_session_leases(context)?;
    }
    if remaining > 0 {
        log(&format!(
            "Retained observer for project {}; {remaining} session lease(s) remain",
            observer.project_id
        ));
        return Ok(());
    }
    for (index, context) in contexts.iter().enumerate() {
        if stop_observer(context)? {
            log(&format!(
                "Stopped observer for project {} after final session lease ended",
                context.project_id
            ));
        } else if index == 0 {
            log(&format!(
                "No running observer to stop for project {}",
                context.project_id
            ));
        }
    }
    Ok(())
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let Some(session_id) = sanitize_session_id(&hook_session_id(ctx.raw, ctx.env)) else {
        log("No session ID available; skipping observer cleanup");
        return HookResult::Text(ctx.raw.to_string());
    };
    if let Err(error) = cleanup(&session_id, ctx.env) {
        log(&format!("Observer cleanup skipped: {}", error.message));
    }
    HookResult::Text(ctx.raw.to_string())
}
