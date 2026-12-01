use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;

use crate::common::js::{
    js_number, js_trim, random_hex, sha256_hex, utf16_prefix, Json, JS_SPACE_CLASS,
};
use crate::common::time::now_ms;
use crate::node_fallback::run_command;
use crate::output::write_stderr;
use crate::{HookCtx, HookResult};

const BRIDGE_TIMEOUT: Duration = Duration::from_secs(10);
const POWERSHELL_BRIDGE: &str = "const path=require('path');const root=process.argv[1];let d='';process.stdin.setEncoding('utf8');process.stdin.on('data',c=>{d+=c;});process.stdin.on('end',()=>{const c=JSON.parse(d).command;const g=require(path.join(root,'scripts','hooks','gateguard-fact-force.js'));const p=require(path.join(root,'scripts','lib','powershell-destructive-command.js'));process.stdout.write(JSON.stringify({patterns:g.classifyDestructiveCommand('PowerShell',c),elevated:p.isElevatedPowerShellCommand(c)}));});";

const JS_DOT: &str = r"[^\n\r\x{2028}\x{2029}]";

pub const APPROVAL_SOURCES: [&str; 5] = [
    r"git\s+push\s+.*--force",
    r"git\s+reset\s+--hard",
    r"rm\s+-rf?\s",
    r"DROP\s+(?:TABLE|DATABASE)",
    r"DELETE\s+FROM\s+\w+\s*(?:;|$)",
];

struct Patterns {
    secrets: Vec<(&'static str, Regex)>,
    approvals: Vec<Regex>,
    sensitive: Vec<Regex>,
    elevated_bash: Regex,
    static_method: Regex,
    plain_command: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| {
        let sp = JS_SPACE_CLASS;
        let re = |p: &str| Regex::new(p).expect("governance pattern");
        Patterns {
            secrets: vec![
                ("aws_key", re(r"(?i-u:(?:AKIA|ASIA)[A-Z0-9]{16})")),
                (
                    "generic_secret",
                    re(&format!(
                        r#"(?i-u:secret|password|token|api[_-]?key){sp}*[:=]{sp}*["'][^"']{{8,}}"#
                    )),
                ),
                ("private_key", re(r"-----BEGIN (?:RSA |EC |DSA )?PRIVATE KEY-----")),
                (
                    "jwt",
                    re(r"eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"),
                ),
                ("github_token", re(r"gh[pousr]_[A-Za-z0-9_]{36,}")),
            ],
            approvals: vec![
                re(&format!(r"git{sp}+push{sp}+{JS_DOT}*--force")),
                re(&format!(r"git{sp}+reset{sp}+--hard")),
                re(&format!(r"rm{sp}+-rf?{sp}")),
                re(&format!(r"(?i-u:DROP){sp}+(?i-u:TABLE|DATABASE)")),
                re(&format!(r"(?i-u:DELETE){sp}+(?i-u:FROM){sp}+[A-Za-z0-9_]+{sp}*(?:;|$)")),
            ],
            sensitive: vec![
                re(r"\.env(?:\.|$)"),
                re(r"(?i-u:credentials)"),
                re(r"(?i-u:secrets?)\."),
                re(r"\.pem$"),
                re(r"\.key$"),
                re(r"id_rsa"),
            ],
            elevated_bash: re(&format!(r"sudo{sp}|chmod{sp}|chown{sp}")),
            static_method: re(r"^\[(?:[A-Za-z_][A-Za-z0-9_]*\.)*[A-Za-z_][A-Za-z0-9_]*\]::[A-Za-z_][A-Za-z0-9_-]*$"),
            plain_command: re(r"^[A-Za-z_][A-Za-z0-9_.:\\/-]*$"),
        }
    })
}

fn obj(entries: Vec<(&str, Json)>) -> Json {
    Json::Obj(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn str_or_null(value: Option<String>) -> Json {
    value.map_or(Json::Null, Json::Str)
}

fn event_id() -> String {
    format!("gov-{}-{}", js_number(now_ms().floor()), random_hex(4))
}

fn event(session_id: &Json, event_type: &str, payload: Json) -> Json {
    obj(vec![
        ("id", Json::Str(event_id())),
        ("sessionId", session_id.clone()),
        ("eventType", Json::Str(event_type.to_string())),
        ("payload", payload),
        ("resolvedAt", Json::Null),
        ("resolution", Json::Null),
    ])
}

fn detect_secrets(text: &str) -> Vec<&'static str> {
    if text.is_empty() {
        return Vec::new();
    }
    patterns()
        .secrets
        .iter()
        .filter(|(_, re)| re.is_match(text))
        .map(|(name, _)| *name)
        .collect()
}

pub fn tool_result_text(input: &Json) -> String {
    let result = match input.get("tool_response") {
        Some(Json::Null) | None => input.get("tool_output"),
        some => some,
    };
    match result {
        Some(Json::Str(s)) => s.clone(),
        Some(result @ (Json::Obj(_) | Json::Arr(_))) => {
            if let Some(Json::Str(output)) = result.get("output") {
                return output.clone();
            }
            ["stdout", "stderr"]
                .iter()
                .filter_map(|k| result.get(k).and_then(Json::as_str))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        }
        _ => String::new(),
    }
}

pub struct CommandSummary {
    pub name: Option<String>,
    pub fingerprint: Option<String>,
}

pub fn summarize_command(command: &Json) -> CommandSummary {
    let none = CommandSummary {
        name: None,
        fingerprint: None,
    };
    let Some(command) = command.as_str() else {
        return none;
    };
    let trimmed = js_trim(command);
    if trimmed.is_empty() {
        return none;
    }
    let fingerprint = Some(sha256_hex(trimmed)[..12].to_string());
    if trimmed.starts_with('\'') || trimmed.starts_with('"') {
        return CommandSummary {
            name: None,
            fingerprint,
        };
    }
    let first_token = trimmed
        .split(crate::common::js::is_js_space)
        .next()
        .unwrap_or("");
    let before_paren = first_token.split('(').next().unwrap_or("");
    let unquoted = before_paren
        .strip_prefix(['\'', '"'])
        .unwrap_or(before_paren);
    let operation = unquoted.strip_suffix(['\'', '"']).unwrap_or(unquoted);
    let p = patterns();
    let name = if p.static_method.is_match(operation) {
        Some(operation.to_string())
    } else if p.plain_command.is_match(operation) {
        operation
            .rsplit(['\\', '/'])
            .next()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    } else {
        None
    };
    CommandSummary { name, fingerprint }
}

pub struct PowerShellVerdict {
    pub patterns: Vec<Json>,
    pub elevated: bool,
}

pub fn classify_powershell(command: &Json, plugin_root: &Path) -> PowerShellVerdict {
    let mut cmd = Command::new("node");
    cmd.arg("-e")
        .arg(POWERSHELL_BRIDGE)
        .arg(plugin_root)
        .current_dir(plugin_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let stdin = obj(vec![("command", command.clone())]).stringify();
    let outcome = run_command(cmd, "node", stdin.as_bytes(), Some(BRIDGE_TIMEOUT));
    let parsed = if outcome.status == Some(0) {
        Json::parse(&String::from_utf8_lossy(&outcome.stdout))
    } else {
        None
    };
    let patterns = match parsed.as_ref().and_then(|p| p.get("patterns")) {
        Some(Json::Arr(items)) => items.clone(),
        _ => Vec::new(),
    };
    let elevated = parsed
        .as_ref()
        .and_then(|p| p.get("elevated"))
        .is_some_and(|v| *v == Json::Bool(true));
    PowerShellVerdict { patterns, elevated }
}

fn command_payload(
    tool_name: &Json,
    phase: &str,
    summary: &CommandSummary,
) -> Vec<(&'static str, Json)> {
    vec![
        ("toolName", tool_name.clone()),
        ("hookPhase", Json::Str(phase.to_string())),
        ("commandName", str_or_null(summary.name.clone())),
        (
            "commandFingerprint",
            str_or_null(summary.fingerprint.clone()),
        ),
    ]
}

pub fn analyze(input: &Json, session_id: &Json, phase: &str, plugin_root: &Path) -> Vec<Json> {
    let mut events = Vec::new();
    let raw_tool_name = input
        .get("tool_name")
        .filter(|v| v.truthy())
        .cloned()
        .unwrap_or(Json::Str(String::new()));
    let tool_name = match raw_tool_name.to_js_string().to_lowercase().as_str() {
        "powershell" => Json::Str("PowerShell".to_string()),
        "bash" => Json::Str("Bash".to_string()),
        _ => raw_tool_name,
    };
    let shell = match tool_name.as_str() {
        Some("Bash") => Some(false),
        Some("PowerShell") => Some(true),
        _ => None,
    };
    let tool_input = input
        .get("tool_input")
        .filter(|v| v.truthy())
        .cloned()
        .unwrap_or(Json::Obj(Vec::new()));
    let input_text = match &tool_input {
        Json::Obj(_) | Json::Arr(_) => tool_input.stringify(),
        other => other.to_js_string(),
    };
    let input_secrets = detect_secrets(&input_text);
    let output_secrets = detect_secrets(&tool_result_text(input));
    if !input_secrets.is_empty() || !output_secrets.is_empty() {
        let location = if input_secrets.is_empty() {
            "output"
        } else {
            "input"
        };
        let secret_types = input_secrets
            .iter()
            .chain(&output_secrets)
            .map(|name| Json::Str((*name).to_string()))
            .collect();
        events.push(event(
            session_id,
            "secret_detected",
            obj(vec![
                ("toolName", tool_name.clone()),
                ("hookPhase", Json::Str(phase.to_string())),
                ("secretTypes", Json::Arr(secret_types)),
                ("location", Json::Str(location.to_string())),
                ("severity", Json::Str("critical".to_string())),
            ]),
        ));
    }

    let command = tool_input
        .get("command")
        .filter(|v| v.truthy())
        .cloned()
        .unwrap_or(Json::Str(String::new()));
    let verdict = match shell {
        Some(true) => Some(classify_powershell(&command, plugin_root)),
        _ => None,
    };

    if let Some(is_powershell) = shell {
        let matched: Vec<Json> = match (&verdict, command.as_str()) {
            (Some(v), _) if is_powershell => v.patterns.clone(),
            (_, Some(text)) if !text.is_empty() => patterns()
                .approvals
                .iter()
                .zip(APPROVAL_SOURCES)
                .filter(|(re, _)| re.is_match(text))
                .map(|(_, source)| Json::Str(source.to_string()))
                .collect(),
            _ => Vec::new(),
        };
        if !matched.is_empty() {
            let mut payload = command_payload(&tool_name, phase, &summarize_command(&command));
            payload.push(("matchedPatterns", Json::Arr(matched)));
            payload.push(("severity", Json::Str("high".to_string())));
            events.push(event(session_id, "approval_requested", obj(payload)));
        }
    }

    let file_path = tool_input
        .get("file_path")
        .filter(|v| v.truthy())
        .or_else(|| tool_input.get("path").filter(|v| v.truthy()));
    if let Some(Json::Str(path)) = file_path {
        if patterns().sensitive.iter().any(|re| re.is_match(path)) {
            events.push(event(
                session_id,
                "policy_violation",
                obj(vec![
                    ("toolName", tool_name.clone()),
                    ("hookPhase", Json::Str(phase.to_string())),
                    ("filePath", Json::Str(utf16_prefix(path, 200))),
                    ("reason", Json::Str("sensitive_file_access".to_string())),
                    ("severity", Json::Str("warning".to_string())),
                ]),
            ));
        }
    }

    if let (Some(is_powershell), "post") = (shell, phase) {
        let elevated = if is_powershell {
            verdict.as_ref().is_some_and(|v| v.elevated)
        } else {
            patterns().elevated_bash.is_match(&command.to_js_string())
        };
        if elevated {
            let mut payload = command_payload(&tool_name, phase, &summarize_command(&command));
            payload.push((
                "reason",
                Json::Str("elevated_privilege_command".to_string()),
            ));
            payload.push(("severity", Json::Str("medium".to_string())));
            events.push(event(session_id, "security_finding", obj(payload)));
        }
    }
    events
}

fn emit(event: &Json) {
    write_stderr(&format!("[governance] {}\n", event.stringify()));
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let env = ctx.env;
    let enabled = env
        .get("ECC_GOVERNANCE_CAPTURE")
        .is_some_and(|v| v.to_lowercase() == "1");
    if !enabled {
        return HookResult::Text(ctx.raw.to_string());
    }
    let session_id = env
        .get("ECC_SESSION_ID")
        .filter(|v| !v.is_empty())
        .map_or(Json::Null, |v| Json::Str(v.clone()));
    let event_name = env
        .get("CLAUDE_HOOK_EVENT_NAME")
        .filter(|v| !v.is_empty())
        .map_or("unknown", String::as_str);
    let phase = if event_name.starts_with("Pre") {
        "pre"
    } else {
        "post"
    };

    if ctx.truncated {
        emit(&event(
            &session_id,
            "hook_input_truncated",
            obj(vec![
                ("hookPhase", Json::Str(phase.to_string())),
                ("sizeLimitBytes", Json::Num(ctx.max_stdin as f64)),
                ("severity", Json::Str("warning".to_string())),
            ]),
        ));
    }

    if let Some(input) = Json::parse(ctx.raw).filter(|i| *i != Json::Null) {
        for event in analyze(&input, &session_id, phase, &ctx.plugin_root) {
            emit(&event);
        }
    }
    HookResult::Text(ctx.raw.to_string())
}
