use crate::common::canvas::sessions_file;
use crate::common::fs::read_file;
use crate::common::js::{utf16_len, Json};
use crate::{HookCtx, HookResult};

fn open_sessions(ctx: &HookCtx) -> Option<Vec<Json>> {
    let parsed = Json::parse(&read_file(&sessions_file(ctx.env))?)?;
    if parsed == Json::Null {
        return None;
    }
    let values = match parsed.get("sessions") {
        Some(Json::Obj(entries)) => entries.iter().map(|(_, v)| v.clone()).collect(),
        Some(Json::Arr(items)) => items.clone(),
        _ => Vec::new(),
    };
    let mut open = Vec::new();
    for session in values {
        if session == Json::Null {
            return None;
        }
        if session.get("status").and_then(Json::as_str) != Some("ended") {
            open.push(session);
        }
    }
    Some(open)
}

fn pending_count(session: &Json) -> usize {
    match session.get("pendingFeedback") {
        Some(Json::Arr(items)) => items.len(),
        Some(Json::Str(text)) => utf16_len(text),
        _ => 0,
    }
}

fn is_ui(session: &Json) -> bool {
    session.get("mode").and_then(Json::as_str) == Some("ui")
}

pub fn build_context(sessions: &[Json]) -> String {
    let mut lines =
        vec!["[PlanCanvas] Open browser review sessions from a previous run:".to_string()];
    for session in sessions.iter().take(5) {
        let file = session
            .get("file")
            .map_or_else(|| "undefined".to_string(), Json::to_js_string);
        let tag = if is_ui(session) { " [ui canvas]" } else { "" };
        let pending = match pending_count(session) {
            0 => String::new(),
            n => format!(
                " ({n} undelivered feedback item{})",
                if n == 1 { "" } else { "s" }
            ),
        };
        lines.push(format!("  - {file}{tag}{pending}"));
    }
    lines.push("Resume with `node scripts/plan-canvas.js await <file>` (plan-canvas skill), or `end <file>` if the review is obsolete.".to_string());
    if sessions.iter().any(is_ui) {
        lines.push("Sessions tagged [ui canvas] resume with `node scripts/ui-canvas.js await <file>` (ui-canvas skill) instead.".to_string());
    }
    lines.join("\n")
}

pub fn run(ctx: &HookCtx) -> HookResult {
    match open_sessions(ctx) {
        Some(sessions) if !sessions.is_empty() => {
            HookResult::Text(format!("{}\n", build_context(&sessions)))
        }
        _ => HookResult::Empty,
    }
}
