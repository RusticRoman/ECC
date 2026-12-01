use crate::{HookCtx, HookResult};

pub enum Route {
    Node(&'static str),
    Native(fn(&HookCtx) -> HookResult),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    Flags,
    Bootstrap,
    Lifecycle(u64),
    Direct,
}

pub struct Hook {
    pub id: &'static str,
    pub route: Route,
    pub launch: Launch,
    pub flag_id: &'static str,
    pub profiles: &'static str,
    pub fail_closed: bool,
    pub args: &'static [&'static str],
}

const STD: &str = "standard,strict";
const ALL: &str = "minimal,standard,strict";

const fn flags(id: &'static str, route: Route, profiles: &'static str, fail_closed: bool) -> Hook {
    Hook {
        id,
        route,
        launch: Launch::Flags,
        flag_id: id,
        profiles,
        fail_closed,
        args: &[],
    }
}

const fn lifecycle(id: &'static str, route: Route, profiles: &'static str, budget_ms: u64) -> Hook {
    Hook {
        id,
        route,
        launch: Launch::Lifecycle(budget_ms),
        flag_id: id,
        profiles,
        fail_closed: false,
        args: &[],
    }
}

pub static HOOKS: &[Hook] = &[
    Hook {
        id: "pre:bash:dispatcher",
        route: Route::Node("scripts/hooks/pre-bash-dispatcher.js"),
        launch: Launch::Bootstrap,
        flag_id: "pre:bash:dispatcher",
        profiles: ALL,
        fail_closed: true,
        args: &[],
    },
    flags(
        "pre:powershell:gateguard-fact-force",
        Route::Node("scripts/hooks/gateguard-fact-force.js"),
        STD,
        true,
    ),
    flags(
        "pre:write:doc-file-warning",
        Route::Native(crate::hooks::doc_file_warning::run),
        STD,
        false,
    ),
    flags(
        "pre:edit-write:suggest-compact",
        Route::Native(crate::hooks::suggest_compact::run),
        STD,
        false,
    ),
    Hook {
        id: "pre:observe:continuous-learning",
        route: Route::Native(crate::hooks::observe_runner::run),
        launch: Launch::Flags,
        flag_id: "pre:observe",
        profiles: STD,
        fail_closed: false,
        args: &[],
    },
    flags(
        "pre:governance-capture",
        Route::Native(crate::hooks::governance_capture::run),
        STD,
        false,
    ),
    flags(
        "pre:config-protection",
        Route::Native(crate::hooks::config_protection::run),
        STD,
        false,
    ),
    flags(
        "pre:mcp-health-check",
        Route::Native(crate::hooks::mcp_health_check::run),
        STD,
        true,
    ),
    flags(
        "pre:edit-write:gateguard-fact-force",
        Route::Node("scripts/hooks/gateguard-fact-force.js"),
        STD,
        true,
    ),
    flags(
        "pre:hookify-runtime",
        Route::Node("scripts/hooks/hookify-runtime.js"),
        ALL,
        false,
    ),
    flags(
        "prompt:hookify-runtime",
        Route::Node("scripts/hooks/hookify-runtime.js"),
        ALL,
        false,
    ),
    flags(
        "user-prompt:context-gate",
        Route::Native(crate::hooks::context_gate::run),
        STD,
        false,
    ),
    flags(
        "pre:compact",
        Route::Native(crate::hooks::pre_compact::run),
        STD,
        false,
    ),
    Hook {
        id: "session:start",
        route: Route::Native(crate::hooks::session_start::run),
        launch: Launch::Bootstrap,
        flag_id: "session:start",
        profiles: ALL,
        fail_closed: false,
        args: &[],
    },
    flags(
        "session-start:plan-canvas-sessions",
        Route::Native(crate::hooks::plan_canvas_sessions::run),
        STD,
        false,
    ),
    Hook {
        id: "post:dispatcher:sync",
        route: Route::Native(crate::hooks::posttooluse_dispatcher::run),
        launch: Launch::Direct,
        flag_id: "post:dispatcher:sync",
        profiles: ALL,
        fail_closed: false,
        args: &["sync"],
    },
    Hook {
        id: "post:dispatcher:async",
        route: Route::Native(crate::hooks::posttooluse_dispatcher::run),
        launch: Launch::Direct,
        flag_id: "post:dispatcher:async",
        profiles: ALL,
        fail_closed: false,
        args: &["async"],
    },
    flags(
        "post:mcp-health-check",
        Route::Native(crate::hooks::mcp_health_check::run),
        STD,
        false,
    ),
    flags(
        "post:skill:track",
        Route::Native(crate::hooks::skill_run_tracker::run),
        STD,
        false,
    ),
    lifecycle(
        "stop:hookify-runtime",
        Route::Node("scripts/hooks/hookify-runtime.js"),
        ALL,
        10_000,
    ),
    lifecycle(
        "stop:plan-canvas-pending",
        Route::Native(crate::hooks::plan_canvas_pending::run),
        ALL,
        30_000,
    ),
    lifecycle(
        "stop:format-typecheck",
        Route::Native(crate::hooks::stop_format_typecheck::run),
        STD,
        300_000,
    ),
    lifecycle(
        "stop:check-console-log",
        Route::Native(crate::hooks::check_console_log::run),
        STD,
        30_000,
    ),
    lifecycle(
        "stop:session-end",
        Route::Native(crate::hooks::session_end::run),
        ALL,
        30_000,
    ),
    lifecycle(
        "stop:evaluate-session",
        Route::Native(crate::hooks::evaluate_session::run),
        ALL,
        30_000,
    ),
    lifecycle(
        "stop:cost-tracker",
        Route::Native(crate::hooks::cost_tracker::run),
        ALL,
        30_000,
    ),
    lifecycle(
        "stop:desktop-notify",
        Route::Native(crate::hooks::desktop_notify::run),
        STD,
        30_000,
    ),
    lifecycle(
        "session:end:marker",
        Route::Native(crate::hooks::session_end_marker::run),
        ALL,
        30_000,
    ),
];

pub fn find(id: &str) -> Option<&'static Hook> {
    HOOKS.iter().find(|hook| hook.id == id)
}
