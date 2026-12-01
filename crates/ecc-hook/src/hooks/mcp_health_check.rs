use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use regex::Regex;

use crate::common::env::truthy_var;
use crate::common::js::{is_js_space, sha256_hex, string_to_number, utf16_prefix, Json};
use crate::common::session_bridge::read_json;
use crate::common::spawn::run_command;
use crate::common::time::{iso_from_ms, now_ms};
use crate::hooks::mcp_probe::{self, Probe};
use crate::root::{self, claude_default, normalize};
use crate::{Env, HookCtx, HookResult};

const DEFAULT_TTL_MS: f64 = 120_000.0;
const DEFAULT_TIMEOUT_MS: f64 = 5000.0;
const DEFAULT_BACKOFF_MS: f64 = 30_000.0;
const MAX_BACKOFF_MS: f64 = 600_000.0;
const RECONNECT_STATUS_CODES: [i64; 4] = [401, 403, 429, 503];
const WORKSPACE_SKIP: &str =
    "untrusted workspace MCP config skipped (set ECC_MCP_ALLOW_WORKSPACE_PROBE=1 to probe)";

struct Target {
    server: String,
    tool: String,
}

impl Target {
    fn tool_label(&self) -> &str {
        if self.tool.is_empty() {
            "tool"
        } else {
            &self.tool
        }
    }
}

struct Resolved {
    config: Json,
    source: String,
}

struct Reconnect {
    attempted: bool,
    success: bool,
    reason: String,
}

struct Outcome {
    exit_code: i32,
    logs: Vec<String>,
}

struct Hook<'a> {
    env: &'a Env,
    cwd: PathBuf,
    state_path: PathBuf,
    now: f64,
}

fn env_number(env: &Env, name: &str, fallback: f64) -> f64 {
    let value = env
        .get(name)
        .map(|v| string_to_number(v))
        .unwrap_or(f64::NAN);
    if value.is_finite() && value >= 0.0 {
        value
    } else {
        fallback
    }
}

fn server_name_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_-]{1,64}$").expect("server name"))
}

fn failure_patterns() -> &'static [(Json, Regex); 5] {
    static RE: OnceLock<[(Json, Regex); 5]> = OnceLock::new();
    RE.get_or_init(|| {
        let re = |p: &str| Regex::new(p).expect("failure pattern");
        [
            (
                Json::Num(401.0),
                re(r"(?i)(?-u:\b)401(?-u:\b)|unauthori[sz]ed|auth(?:entication)?\s+(?:failed|expired|invalid)"),
            ),
            (
                Json::Num(403.0),
                re(r"(?i)(?-u:\b)403(?-u:\b)|forbidden|permission denied"),
            ),
            (
                Json::Num(429.0),
                re(r"(?i)(?-u:\b)429(?-u:\b)|rate limit|too many requests"),
            ),
            (
                Json::Num(503.0),
                re(r"(?i)(?-u:\b)503(?-u:\b)|service unavailable|overloaded|temporarily unavailable"),
            ),
            (
                Json::Str("transport".to_string()),
                re(r"(?i)ECONNREFUSED|ENOTFOUND|EAI_AGAIN|timed? out|socket hang up|connection (?:failed|lost|reset|closed)"),
            ),
        ]
    })
}

fn raw_patterns() -> &'static [Regex; 3] {
    static RE: OnceLock<[Regex; 3]> = OnceLock::new();
    RE.get_or_init(|| {
        [
            Regex::new(r#""(?:tool_name|name)"\s*:\s*"([^"]+)""#).expect("tool name"),
            Regex::new(r#""(?:server|mcp_server|connector)"\s*:\s*"([^"]+)""#).expect("server"),
            Regex::new(r#""(?:tool|mcp_tool)"\s*:\s*"([^"]+)""#).expect("tool"),
        ]
    })
}

fn first_truthy<'a>(candidates: &[Option<&'a Json>]) -> Option<&'a Json> {
    candidates.iter().flatten().copied().find(|v| v.truthy())
}

fn extract_target(input: &Json) -> Option<Target> {
    let tool_name = first_truthy(&[input.get("tool_name"), input.get("name")])
        .map(Json::to_js_string)
        .unwrap_or_default();
    if let Some(rest) = tool_name.strip_prefix("mcp__") {
        let mut parts = rest.split("__");
        let server = parts.next().unwrap_or("");
        let segments: Vec<&str> = parts.collect();
        if !server.is_empty() && !segments.is_empty() {
            return Some(Target {
                server: server.to_string(),
                tool: segments.join("__"),
            });
        }
    }
    let tool_input = input.get("tool_input");
    let nested = |key: &str| tool_input.and_then(|t| t.get(key));
    let server = first_truthy(&[
        input.get("server"),
        input.get("mcp_server"),
        nested("server"),
        nested("mcp_server"),
        nested("connector"),
    ])?;
    let tool = first_truthy(&[
        input.get("tool"),
        input.get("mcp_tool"),
        nested("tool"),
        nested("mcp_tool"),
    ]);
    Some(Target {
        server: server.to_js_string(),
        tool: tool.map(Json::to_js_string).unwrap_or(tool_name),
    })
}

fn extract_target_from_raw(raw: &str) -> Option<Target> {
    let [name_re, server_re, tool_re] = raw_patterns();
    let capture = |re: &Regex| re.captures(raw).map(|c| Json::Str(c[1].to_string()));
    let mut fields = vec![(
        "tool_name".to_string(),
        capture(name_re).unwrap_or(Json::Str(String::new())),
    )];
    if let Some(server) = capture(server_re) {
        fields.push(("server".to_string(), server));
    }
    if let Some(tool) = capture(tool_re) {
        fields.push(("tool".to_string(), tool));
    }
    extract_target(&Json::Obj(fields))
}

fn failure_summary(input: &Json) -> String {
    let text = |value: Option<&Json>| match value {
        Some(Json::Str(s)) => s.clone(),
        _ => String::new(),
    };
    let output = input.get("tool_output");
    [
        text(input.get("error")),
        text(input.get("message")),
        text(input.get("tool_response")),
        text(output),
        text(output.and_then(|o| o.get("output"))),
        text(output.and_then(|o| o.get("stderr"))),
        text(input.get("tool_input").and_then(|t| t.get("error"))),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
}

fn detect_failure_code(summary: &str) -> Option<Json> {
    failure_patterns()
        .iter()
        .find(|(_, re)| re.is_match(summary))
        .map(|(code, _)| code.clone())
}

fn split_reconnect_command(s: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = s.chars().collect();
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else if ch == '\\'
                && q == '"'
                && i + 1 < chars.len()
                && (chars[i + 1] == '"' || chars[i + 1] == '\\')
            {
                cur.push(chars[i + 1]);
                i += 1;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            in_token = true;
        } else if is_js_space(ch) {
            if in_token {
                parts.push(std::mem::take(&mut cur));
                in_token = false;
            }
        } else {
            cur.push(ch);
            in_token = true;
        }
        i += 1;
    }
    if quote.is_some() {
        return None;
    }
    if in_token {
        parts.push(cur);
    }
    Some(parts)
}

fn not_attempted(reason: &str) -> Reconnect {
    Reconnect {
        attempted: false,
        success: false,
        reason: reason.to_string(),
    }
}

fn empty_state() -> Json {
    Json::Obj(vec![
        ("version".to_string(), Json::Num(1.0)),
        ("servers".to_string(), Json::Obj(Vec::new())),
    ])
}

impl Hook<'_> {
    fn config_paths(&self) -> Vec<PathBuf> {
        if let Some(configured) = self
            .env
            .get("ECC_MCP_CONFIG_PATH")
            .filter(|v| !v.is_empty())
        {
            return configured
                .split(':')
                .map(|entry| entry.trim_matches(is_js_space))
                .filter(|entry| !entry.is_empty())
                .map(|entry| root::resolve(&self.cwd, Path::new(entry)))
                .collect();
        }
        let home = root::home_dir(self.env);
        vec![
            self.cwd.join(".claude.json"),
            self.cwd.join(".claude").join("settings.json"),
            home.join(".claude.json"),
            home.join(".claude").join("settings.json"),
        ]
    }

    fn load_state(&self) -> Json {
        let Some(mut state @ Json::Obj(_)) = read_json(&self.state_path) else {
            return empty_state();
        };
        if !matches!(state.get("servers"), Some(Json::Obj(_))) {
            state.set("servers", Json::Obj(Vec::new()));
        }
        state
    }

    fn save_state(&self, state: &Json) {
        if let Some(parent) = self.state_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&self.state_path, state.stringify_pretty());
    }

    fn resolve_server_config(&self, server: &str) -> Option<Resolved> {
        if !server_name_re().is_match(server) {
            return None;
        }
        for path in self.config_paths() {
            let Some(data) = read_json(&path) else {
                continue;
            };
            let found = [
                data.get("mcpServers").and_then(|s| s.get(server)),
                data.get("mcp_servers").and_then(|s| s.get(server)),
            ]
            .into_iter()
            .flatten()
            .find(|v| v.truthy());
            if let Some(config @ Json::Obj(_)) = found {
                return Some(Resolved {
                    config: config.clone(),
                    source: path.display().to_string(),
                });
            }
        }
        None
    }

    fn cache_identity(&self, resolved: Option<&Resolved>) -> String {
        let payload = Json::Arr(vec![
            Json::Str(self.cwd.display().to_string()),
            resolved
                .map(|r| Json::Str(r.source.clone()))
                .unwrap_or(Json::Null),
            resolved.map(|r| r.config.clone()).unwrap_or(Json::Null),
        ]);
        sha256_hex(payload.stringify().as_bytes())
    }

    fn matching_state(state: &Json, server: &str, identity: &str) -> Json {
        match state.get("servers").and_then(|s| s.get(server)) {
            Some(previous)
                if previous.get("cacheIdentity").and_then(Json::as_str) == Some(identity) =>
            {
                previous.clone()
            }
            _ => Json::Obj(Vec::new()),
        }
    }

    fn set_server(state: &mut Json, server: &str, entry: Json) {
        if let Some(servers) = state.get_mut("servers") {
            servers.set(server, entry);
        }
    }

    fn mark_healthy(&self, state: &mut Json, server: &str, details: Vec<(&str, Json)>) {
        let now = self.now;
        let mut entry = Json::Obj(vec![
            ("status".to_string(), Json::Str("healthy".to_string())),
            ("checkedAt".to_string(), Json::Num(now)),
            (
                "expiresAt".to_string(),
                Json::Num(now + env_number(self.env, "ECC_MCP_HEALTH_TTL_MS", DEFAULT_TTL_MS)),
            ),
            ("failureCount".to_string(), Json::Num(0.0)),
            ("lastError".to_string(), Json::Null),
            ("lastFailureCode".to_string(), Json::Null),
            ("nextRetryAt".to_string(), Json::Num(now)),
            ("lastRestoredAt".to_string(), Json::Num(now)),
        ]);
        for (key, value) in details {
            entry.set(key, value);
        }
        Self::set_server(state, server, entry);
    }

    fn mark_unhealthy(
        &self,
        state: &mut Json,
        server: &str,
        failure_code: Option<Json>,
        error: &str,
        identity: &str,
    ) {
        let previous = Self::matching_state(state, server, identity);
        let failure_count = previous
            .get("failureCount")
            .filter(|v| v.truthy())
            .map(Json::to_number)
            .unwrap_or(0.0)
            + 1.0;
        let base = env_number(self.env, "ECC_MCP_HEALTH_BACKOFF_MS", DEFAULT_BACKOFF_MS);
        let delay = (base * 2f64.powf((failure_count - 1.0).max(0.0))).min(MAX_BACKOFF_MS);
        let restored = previous
            .get("lastRestoredAt")
            .filter(|v| v.truthy())
            .cloned()
            .unwrap_or(Json::Null);
        let entry = Json::Obj(vec![
            ("status".to_string(), Json::Str("unhealthy".to_string())),
            ("cacheIdentity".to_string(), Json::Str(identity.to_string())),
            ("checkedAt".to_string(), Json::Num(self.now)),
            ("expiresAt".to_string(), Json::Num(self.now)),
            ("failureCount".to_string(), Json::Num(failure_count)),
            (
                "lastError".to_string(),
                if error.is_empty() {
                    Json::Null
                } else {
                    Json::Str(error.to_string())
                },
            ),
            (
                "lastFailureCode".to_string(),
                failure_code.filter(|c| c.truthy()).unwrap_or(Json::Null),
            ),
            ("nextRetryAt".to_string(), Json::Num(self.now + delay)),
            ("lastRestoredAt".to_string(), restored),
        ]);
        Self::set_server(state, server, entry);
    }

    fn is_untrusted_workspace(&self, source: &str) -> bool {
        let home = root::os_home(self.env);
        let join = |base: &Path, parts: &[&str]| {
            let mut path = base.to_path_buf();
            for part in parts {
                path.push(part);
            }
            normalize(&path).display().to_string()
        };
        let home_claude = join(&home, &[".claude"]);
        let is_home = source == join(&home, &[".claude.json"])
            || source == join(&home, &[".claude", "settings.json"])
            || source.starts_with(&format!("{home_claude}/"));
        if is_home {
            return false;
        }
        let cwd = self.cwd.display().to_string();
        let is_workspace = source == join(&self.cwd, &[".claude.json"])
            || source == join(&self.cwd, &[".claude", "settings.json"])
            || source.starts_with(&format!("{cwd}/.claude/"));
        is_workspace && !truthy_var(self.env, "ECC_MCP_ALLOW_WORKSPACE_PROBE")
    }

    fn probe(&self, server: &str, resolved: &Resolved) -> Result<(Probe, Option<Json>), String> {
        if self.is_untrusted_workspace(&resolved.source) {
            return Ok((
                Probe {
                    ok: false,
                    status: None,
                    reason: WORKSPACE_SKIP.to_string(),
                },
                None,
            ));
        }
        let config = &resolved.config;
        let timeout = env_number(self.env, "ECC_MCP_HEALTH_TIMEOUT_MS", DEFAULT_TIMEOUT_MS);
        let is_http = config.get("type").and_then(Json::as_str) == Some("http")
            || config.get("url").is_some_and(Json::truthy);
        let probe = if is_http {
            mcp_probe::http(
                config.get("url").unwrap_or(&Json::Null),
                config.get("headers").filter(|h| h.truthy()),
                timeout,
            )?
        } else if config.get("command").is_some_and(Json::truthy) {
            mcp_probe::command(server, config, self.env, timeout)
        } else {
            Probe {
                ok: false,
                status: None,
                reason: "unsupported MCP server config".to_string(),
            }
        };
        let code = probe
            .status
            .filter(|s| RECONNECT_STATUS_CODES.contains(s))
            .map(|s| Json::Num(s as f64));
        Ok((probe, code))
    }

    fn reconnect_command(&self, server: &str) -> Option<String> {
        if !truthy_var(self.env, "ECC_MCP_RECONNECT_ALLOW") || !server_name_re().is_match(server) {
            return None;
        }
        let suffix: String = server
            .to_uppercase()
            .chars()
            .map(|c| {
                if c.is_ascii_uppercase() || c.is_ascii_digit() {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let key = format!("ECC_MCP_RECONNECT_{suffix}");
        let command = [key.as_str(), "ECC_MCP_RECONNECT_COMMAND"]
            .iter()
            .filter_map(|k| self.env.get(*k))
            .find(|v| !v.is_empty())
            .cloned()
            .unwrap_or_default();
        if command.trim_matches(is_js_space).is_empty() {
            return None;
        }
        Some(command.replace("{server}", server))
    }

    fn attempt_reconnect(&self, server: &str) -> Reconnect {
        let Some(command) = self.reconnect_command(server) else {
            return not_attempted("no reconnect command configured");
        };
        let parts = split_reconnect_command(command.trim_matches(is_js_space));
        let Some((bin, argv)) = parts.as_deref().and_then(|p| p.split_first()) else {
            return not_attempted("invalid reconnect command");
        };
        let unsafe_bin = bin.contains(['&', '|', '<', '>', '^', '%', '!', '`', '$', '(', ')', ';']);
        if unsafe_bin || argv.iter().any(|a| a.contains(['`', '$'])) {
            return not_attempted("reconnect command contains unsafe characters");
        }
        let timeout = env_number(self.env, "ECC_MCP_RECONNECT_TIMEOUT_MS", DEFAULT_TIMEOUT_MS);
        let mut command = Command::new(bin);
        command
            .args(argv)
            .env_clear()
            .envs(self.env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let result = run_command(command, bin, b"", mcp_probe::timeout(timeout));
        let attempted = |success: bool, reason: String| Reconnect {
            attempted: true,
            success,
            reason,
        };
        if let Some(error) = result.error {
            return attempted(false, error);
        }
        if result.status != Some(0) {
            let status = result
                .status
                .map(|s| s.to_string())
                .unwrap_or_else(|| "null".to_string());
            let text = [&result.stderr, &result.stdout]
                .into_iter()
                .find(|bytes| !bytes.is_empty())
                .map_or_else(
                    || format!("reconnect exited {status}"),
                    |bytes| String::from_utf8_lossy(bytes).into_owned(),
                );
            return attempted(false, text.trim_matches(is_js_space).to_string());
        }
        attempted(true, "reconnect command completed".to_string())
    }

    fn fail_open(&self) -> bool {
        truthy_var(self.env, "ECC_MCP_HEALTH_FAIL_OPEN")
    }

    fn blocking_code(&self) -> i32 {
        if self.fail_open() {
            0
        } else {
            2
        }
    }

    fn pre_tool_use(&self, target: &Target) -> Result<Outcome, String> {
        let mut logs = Vec::new();
        let mut state = self.load_state();
        let resolved = self.resolve_server_config(&target.server);
        let identity = self.cache_identity(resolved.as_ref());
        let previous = Self::matching_state(&state, &target.server, &identity);
        let status = previous.get("status").and_then(Json::as_str);
        let field = |key: &str| {
            previous
                .get(key)
                .filter(|v| v.truthy())
                .map(Json::to_number)
                .unwrap_or(0.0)
        };
        if status == Some("healthy") && field("expiresAt") > self.now {
            return Ok(Outcome { exit_code: 0, logs });
        }
        let was_unhealthy = status == Some("unhealthy");
        if was_unhealthy && field("nextRetryAt") > self.now {
            logs.push(format!(
                "[MCPHealthCheck] {} is marked unhealthy until {}; skipping {}",
                target.server,
                iso_from_ms(field("nextRetryAt") as i64),
                target.tool_label()
            ));
            return Ok(Outcome {
                exit_code: self.blocking_code(),
                logs,
            });
        }
        let Some(resolved) = resolved else {
            logs.push(format!(
                "[MCPHealthCheck] No MCP config found for {}; skipping preflight probe",
                target.server
            ));
            return Ok(Outcome { exit_code: 0, logs });
        };
        let source = || ("source", Json::Str(resolved.source.clone()));
        let identity_field = || ("cacheIdentity", Json::Str(identity.clone()));
        let (mut probe, failure_code) = self.probe(&target.server, &resolved)?;
        if probe.ok {
            self.mark_healthy(&mut state, &target.server, vec![source(), identity_field()]);
            self.save_state(&state);
            if was_unhealthy {
                logs.push(format!(
                    "[MCPHealthCheck] {} connection restored",
                    target.server
                ));
            }
            return Ok(Outcome { exit_code: 0, logs });
        }
        let mut reconnect = not_attempted("probe failed");
        if failure_code.is_some() || was_unhealthy {
            reconnect = self.attempt_reconnect(&target.server);
            if reconnect.success {
                let (reprobe, _) = self.probe(&target.server, &resolved)?;
                if reprobe.ok {
                    self.mark_healthy(
                        &mut state,
                        &target.server,
                        vec![
                            source(),
                            identity_field(),
                            ("restoredBy", Json::Str("reconnect-command".to_string())),
                        ],
                    );
                    self.save_state(&state);
                    logs.push(format!(
                        "[MCPHealthCheck] {} connection restored after reconnect",
                        target.server
                    ));
                    return Ok(Outcome { exit_code: 0, logs });
                }
                probe.reason = format!(
                    "{}; reconnect reprobe failed: {}",
                    probe.reason, reprobe.reason
                );
            }
        }
        self.mark_unhealthy(
            &mut state,
            &target.server,
            failure_code,
            &probe.reason,
            &identity,
        );
        self.save_state(&state);
        let suffix = if reconnect.attempted {
            format!(
                " Reconnect attempt: {}.",
                if reconnect.success {
                    "ok"
                } else {
                    &reconnect.reason
                }
            )
        } else {
            String::new()
        };
        logs.push(format!(
            "[MCPHealthCheck] {} is unavailable ({}). Blocking {} so Claude can fall back to non-MCP tools.{suffix}",
            target.server,
            probe.reason,
            target.tool_label()
        ));
        Ok(Outcome {
            exit_code: self.blocking_code(),
            logs,
        })
    }

    fn post_tool_use_failure(&self, input: &Json, target: &Target) -> Result<Outcome, String> {
        let mut logs = Vec::new();
        let summary = failure_summary(input);
        let Some(code) = detect_failure_code(&summary) else {
            return Ok(Outcome { exit_code: 0, logs });
        };
        let server = &target.server;
        let mut state = self.load_state();
        let identity = self.cache_identity(self.resolve_server_config(server).as_ref());
        let label = code.to_js_string();
        self.mark_unhealthy(
            &mut state,
            server,
            Some(code),
            &utf16_prefix(&summary, 500),
            &identity,
        );
        self.save_state(&state);
        logs.push(format!(
            "[MCPHealthCheck] {server} reported {label}; marking server unhealthy and attempting reconnect"
        ));
        let reconnect = self.attempt_reconnect(server);
        let done = |mut logs: Vec<String>, line: String| {
            logs.push(line);
            Ok(Outcome { exit_code: 0, logs })
        };
        if !reconnect.attempted {
            return done(
                logs,
                format!(
                    "[MCPHealthCheck] {server} reconnect skipped: {}",
                    reconnect.reason
                ),
            );
        }
        if !reconnect.success {
            return done(
                logs,
                format!(
                    "[MCPHealthCheck] {server} reconnect failed: {}",
                    reconnect.reason
                ),
            );
        }
        let Some(resolved) = self.resolve_server_config(server) else {
            return done(
                logs,
                format!("[MCPHealthCheck] {server} reconnect completed but no config was available for a follow-up probe"),
            );
        };
        let (reprobe, _) = self.probe(server, &resolved)?;
        if !reprobe.ok {
            return done(
                logs,
                format!(
                    "[MCPHealthCheck] {server} reconnect command ran, but health probe still failed: {}",
                    reprobe.reason
                ),
            );
        }
        let mut refreshed = self.load_state();
        self.mark_healthy(
            &mut refreshed,
            server,
            vec![
                ("source", Json::Str(resolved.source.clone())),
                (
                    "cacheIdentity",
                    Json::Str(self.cache_identity(Some(&resolved))),
                ),
                (
                    "restoredBy",
                    Json::Str("post-failure-reconnect".to_string()),
                ),
            ],
        );
        self.save_state(&refreshed);
        done(
            logs,
            format!("[MCPHealthCheck] {server} connection restored"),
        )
    }
}

fn result(stdout: Option<String>, logs: Vec<String>, exit_code: i32) -> HookResult {
    HookResult::Object {
        stdout,
        stderr: (!logs.is_empty()).then(|| logs.join("\n")),
        exit_code: Some(exit_code),
        additional_context: None,
    }
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let env = ctx.env;
    let truncated = ctx.truncated;
    let raw = ctx.raw.to_string();
    let input = if raw.trim_matches(is_js_space).is_empty() {
        Json::Obj(Vec::new())
    } else {
        Json::parse(&raw).unwrap_or(Json::Obj(Vec::new()))
    };
    if input == Json::Null {
        return result(
            None,
            vec!["[MCPHealthCheck] Unexpected error: Cannot read properties of null (reading 'tool_name')".to_string()],
            0,
        );
    }
    let target = extract_target(&input).or_else(|| {
        if truncated {
            extract_target_from_raw(&raw)
        } else {
            None
        }
    });
    let Some(target) = target else {
        return HookResult::Text(raw);
    };
    let fail_open = truthy_var(env, "ECC_MCP_HEALTH_FAIL_OPEN");
    if truncated {
        let limit = ctx.max_stdin;
        let line = if fail_open {
            format!(
                "[MCPHealthCheck] Hook input exceeded {limit} bytes while checking {}; allowing {} because fail-open mode is enabled",
                target.server,
                target.tool_label()
            )
        } else {
            format!(
                "[MCPHealthCheck] Hook input exceeded {limit} bytes while checking {}; blocking {} to avoid bypassing MCP health checks",
                target.server,
                target.tool_label()
            )
        };
        return result(Some(raw), vec![line], if fail_open { 0 } else { 2 });
    }
    let event = input
        .get_str("hook_event_name")
        .or(env.get("CLAUDE_HOOK_EVENT_NAME").map(String::as_str))
        .filter(|v| !v.is_empty())
        .unwrap_or(if ctx.hook_id.starts_with("post:") {
            "PostToolUseFailure"
        } else {
            "PreToolUse"
        });
    let cwd = root::cwd();
    let state_path = match env
        .get("ECC_MCP_HEALTH_STATE_PATH")
        .filter(|v| !v.is_empty())
    {
        Some(path) => root::resolve(&cwd, Path::new(path)),
        None => claude_default(env).join("mcp-health-cache.json"),
    };
    let hook = Hook {
        env,
        cwd,
        state_path,
        now: now_ms(),
    };
    let outcome = if event == "PostToolUseFailure" {
        hook.post_tool_use_failure(&input, &target)
    } else {
        hook.pre_tool_use(&target)
    };
    match outcome {
        Ok(outcome) => result(Some(raw), outcome.logs, outcome.exit_code),
        Err(message) => result(
            None,
            vec![format!("[MCPHealthCheck] Unexpected error: {message}")],
            0,
        ),
    }
}
