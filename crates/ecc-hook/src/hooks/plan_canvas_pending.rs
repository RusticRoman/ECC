use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::common::canvas::{sessions_file, state_dir};
use crate::common::js::{js_number, js_trim, random_hex, Json};
use crate::common::lock::acquire_settings_lock;
use crate::common::time::iso_now;
use crate::root;
use crate::{Env, HookCtx, HookResult};

const SERVER_TIMEOUT: Duration = Duration::from_millis(1000);
const MAX_ITEMS_REPORTED: usize = 20;
const SESSIONS_LOCK_MS: u64 = 1000;

pub struct Delivery {
    pub key: String,
    pub file: String,
    pub ui: bool,
    pub messages: Vec<String>,
    pub session_ended: bool,
}

enum Port {
    Listening(u16),
    Missing,
    Invalid,
}

fn valid_session_key(key: &str) -> bool {
    key.len() == 12
        && key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn when_truthy(value: Option<&Json>) -> Option<&Json> {
    value.filter(|v| v.truthy())
}

fn object_values(value: Option<&Json>) -> Vec<&Json> {
    match value {
        Some(Json::Obj(entries)) => entries.iter().map(|(_, v)| v).collect(),
        Some(Json::Arr(items)) => items.iter().collect(),
        _ => Vec::new(),
    }
}

fn read_state(env: &Env) -> Option<Json> {
    let parsed = Json::parse(&fs::read_to_string(sessions_file(env)).ok()?)?;
    match &parsed {
        Json::Obj(_) | Json::Arr(_) if when_truthy(parsed.get("sessions")).is_some() => {
            Some(parsed)
        }
        _ => None,
    }
}

fn read_server_port(env: &Env) -> Port {
    let text = match fs::read_to_string(state_dir(env).join("server.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Port::Missing,
        Err(_) => return Port::Invalid,
    };
    match Json::parse(&text).as_ref().and_then(|info| match info {
        Json::Obj(_) => info.get("port").and_then(Json::as_num),
        _ => None,
    }) {
        Some(port) if port.fract() == 0.0 && (1.0..=65535.0).contains(&port) => {
            Port::Listening(port as u16)
        }
        _ => Port::Invalid,
    }
}

fn is_inside(dir: &str, file: &str) -> bool {
    let cwd = root::cwd();
    let base = root::resolve(&cwd, Path::new(dir)).display().to_string();
    let target = root::resolve(&cwd, Path::new(file)).display().to_string();
    target == base || target.starts_with(&format!("{base}/"))
}

fn deliverable(session: &Json) -> bool {
    if session.get_str("status") != Some("ended") {
        return true;
    }
    session.get_str("mode") == Some("ui")
        && object_values(session.get("pendingFeedback"))
            .iter()
            .any(|item| item.get_str("kind") == Some("finish"))
}

fn pending_sessions<'a>(state: &'a Json, cwd: &str, env: &Env) -> Vec<&'a Json> {
    let scope_all = env
        .get("ECC_PLAN_CANVAS_STOP_SCOPE")
        .is_some_and(|v| js_trim(v).to_lowercase() == "all");
    let mut sessions: Vec<&Json> = object_values(state.get("sessions"))
        .into_iter()
        .filter(|s| s.get_str("key").is_some_and(valid_session_key))
        .filter(|s| s.get_str("file").is_some_and(|f| !f.is_empty()))
        .filter(|s| matches!(s.get("pendingFeedback"), Some(Json::Arr(items)) if !items.is_empty()))
        .filter(|s| deliverable(s))
        .filter(|s| scope_all || s.get_str("file").is_some_and(|f| is_inside(cwd, f)))
        .collect();
    let updated = |s: &Json| {
        when_truthy(s.get("updatedAt"))
            .map(Json::to_js_string)
            .unwrap_or_default()
    };
    sessions.sort_by_cached_key(|s| updated(s));
    sessions
}

fn decode_chunked(body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let line_end = rest.windows(2).position(|w| w == b"\r\n")?;
        let size_text = String::from_utf8_lossy(&rest[..line_end]);
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(rest.get(..size)?);
        rest = rest.get(size + 2..)?;
    }
}

fn http_get(port: u16, path: &str) -> Option<(u16, Vec<u8>)> {
    let deadline = Instant::now() + SERVER_TIMEOUT;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, SERVER_TIMEOUT).ok()?;
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.set_write_timeout(Some(SERVER_TIMEOUT)).ok()?;
    stream.write_all(request.as_bytes()).ok()?;
    let mut response = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        stream
            .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))
            .ok()?;
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => response.extend_from_slice(&buf[..n]),
            Err(_) => return None,
        }
        if let Some(done) = complete_response(&response) {
            return Some(done);
        }
    }
    complete_response(&response).or_else(|| {
        let head_end = response.windows(4).position(|w| w == b"\r\n\r\n")?;
        Some((
            status_code(&response[..head_end])?,
            response[head_end + 4..].to_vec(),
        ))
    })
}

fn status_code(head: &[u8]) -> Option<u16> {
    String::from_utf8_lossy(head)
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

fn complete_response(response: &[u8]) -> Option<(u16, Vec<u8>)> {
    let head_end = response.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&response[..head_end]).to_ascii_lowercase();
    let body = &response[head_end + 4..];
    let status = status_code(&response[..head_end])?;
    let header = |name: &str| {
        head.lines()
            .skip(1)
            .find_map(|line| line.strip_prefix(name).map(|v| v.trim().to_string()))
    };
    if header("transfer-encoding:").is_some_and(|v| v.contains("chunked")) {
        return decode_chunked(body).map(|b| (status, b));
    }
    let length: usize = header("content-length:")?.parse().ok()?;
    (body.len() >= length).then(|| (status, body[..length].to_vec()))
}

fn drain_via_server(port: u16, key: &str) -> Option<(Vec<Json>, bool)> {
    if !valid_session_key(key) {
        return None;
    }
    let (status, body) = http_get(port, &format!("/api/await?key={key}&timeoutMs=0"))?;
    if status != 200 {
        return None;
    }
    let text = String::from_utf8_lossy(&body);
    let trimmed = js_trim(&text);
    let parsed = Json::parse(if trimmed.is_empty() { "{}" } else { trimmed })?;
    if parsed.get_str("status") != Some("feedback") {
        return None;
    }
    let Some(Json::Arr(items)) = parsed.get("items") else {
        return None;
    };
    let ended = parsed.get("sessionEnded").is_some_and(Json::truthy);
    Some((items.clone(), ended))
}

fn drain_via_file(env: &Env, key: &str) -> Option<(Vec<Json>, bool)> {
    let file = sessions_file(env);
    if !file.is_file() {
        return None;
    }
    let lock = acquire_settings_lock(&file, "plan canvas sessions", SESSIONS_LOCK_MS).ok()?;
    let drained = take_pending(&file, key);
    let _ = lock.release();
    drained
}

fn take_pending(file: &Path, key: &str) -> Option<(Vec<Json>, bool)> {
    let mut state = Json::parse(&fs::read_to_string(file).ok()?)?;
    let session = state.get_mut("sessions")?.get_mut(key)?;
    let items = match session.get("pendingFeedback") {
        Some(Json::Arr(items)) if !items.is_empty() => items.clone(),
        _ => return None,
    };
    let ended = session.get_str("status") == Some("ended");
    session.set("pendingFeedback", Json::Arr(Vec::new()));
    if !ended {
        session.set("status", Json::Str("open".to_string()));
    }
    session.set("updatedAt", Json::Str(iso_now()));
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(format!(".{}.{}.tmp", std::process::id(), random_hex(4)));
    fs::write(&tmp, state.stringify_pretty()).ok()?;
    if fs::rename(&tmp, file).is_err() {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    Some((items, ended))
}

fn text_of(value: &Json) -> String {
    value.to_js_string()
}

pub fn describe_item(item: &Json) -> Option<String> {
    if !matches!(item, Json::Obj(_) | Json::Arr(_)) {
        return None;
    }
    let text = when_truthy(item.get("text")).map(text_of);
    match item.get_str("kind") {
        Some("verdict") => {
            let label = if item.get_str("verdict") == Some("approve") {
                "APPROVED the plan"
            } else {
                "REQUESTED CHANGES"
            };
            Some(match text {
                Some(text) => format!("{label}: {text}"),
                None => label.to_string(),
            })
        }
        Some("annotation") => {
            let anchor = when_truthy(item.get("anchor"));
            let field = |name| anchor.and_then(|a| when_truthy(a.get(name)));
            let place = field("snippet")
                .or_else(|| field("selector"))
                .map_or_else(|| "the artifact".to_string(), text_of);
            text.map(|text| format!("on \"{place}\": {text}"))
        }
        Some(kind @ ("finish" | "edits")) => {
            let number = item.get("editCount").map_or(f64::NAN, Json::to_number);
            let count = if number != 0.0 && !number.is_nan() {
                number
            } else {
                match item.get("edits") {
                    Some(Json::Arr(edits)) => edits.len() as f64,
                    _ => 0.0,
                }
            };
            let label = if kind == "finish" {
                "SAVED AND FINISHED"
            } else {
                "APPLIED EDITS TO THE PREVIEW"
            };
            let place = [
                when_truthy(item.get("exportPath"))
                    .map(|p| format!("final markup: {}", text_of(p))),
                when_truthy(item.get("editsPath")).map(|p| format!("edit log: {}", text_of(p))),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
            Some(format!(
                "{label} ({} edit{}){}{}",
                js_number(count),
                if count == 1.0 { "" } else { "s" },
                if place.is_empty() {
                    String::new()
                } else {
                    format!(" - {place}")
                },
                text.map(|t| format!(": {t}")).unwrap_or_default()
            ))
        }
        Some("chat") if when_truthy(item.get("anchor")).is_some() && text.is_some() => {
            let anchor = item.get("anchor")?;
            let place =
                when_truthy(anchor.get("snippet")).or_else(|| when_truthy(anchor.get("selector")));
            let text = text?;
            Some(match place {
                Some(place) => format!("on \"{}\": {text}", text_of(place)),
                None => text,
            })
        }
        _ => text,
    }
}

pub fn build_reason(delivered: &[Delivery]) -> String {
    let all_ui = !delivered.is_empty() && delivered.iter().all(|d| d.ui);
    let mut lines = vec![
        format!(
            "{}: the human sent feedback in the browser that was never delivered to you.",
            if all_ui { "UI Canvas" } else { "Plan Canvas" }
        ),
        "Handle it now instead of ending the turn.".to_string(),
        String::new(),
    ];
    for entry in delivered {
        let bin = if entry.ui {
            "ecc-ui-canvas"
        } else {
            "ecc-plan-canvas"
        };
        lines.push(format!("Artifact: {}", entry.file));
        for text in entry.messages.iter().take(MAX_ITEMS_REPORTED) {
            lines.push(format!("  - {text}"));
        }
        if entry.messages.len() > MAX_ITEMS_REPORTED {
            lines.push(format!(
                "  - (+{} more)",
                entry.messages.len() - MAX_ITEMS_REPORTED
            ));
        }
        if entry.session_ended && entry.ui {
            lines.push("  The user saved and finished (or ended) this preview after sending. Read the exported markup".to_string());
            lines.push("  named above, reproduce that exact design in the real component, and report back in your".to_string());
            lines.push("  normal reply; do not reopen the canvas.".to_string());
        } else if entry.session_ended {
            lines.push("  The user ended this review after sending. Address the feedback and report back in".to_string());
            lines.push("  your normal reply; do not reopen the canvas.".to_string());
        } else {
            lines.push(
                "  Reply IN THE CANVAS so the human sees it, and keep listening, with one command:"
                    .to_string(),
            );
            if valid_session_key(&entry.key) {
                lines.push(format!(
                    "    {bin} await --session-key {} --reply \"<what you did>\"",
                    entry.key
                ));
            } else {
                lines.push("  Resume information is unavailable; inspect canvas pending sessions for a valid session key.".to_string());
            }
        }
        lines.push(String::new());
    }
    lines.push(
        "Run that await in the background so the next message reaches you without another Stop."
            .to_string(),
    );
    lines.join("\n")
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let pass = || HookResult::Text(ctx.raw.to_string());
    let payload = match Json::parse(if ctx.raw.is_empty() { "{}" } else { ctx.raw }) {
        Some(Json::Null) | None => return pass(),
        Some(payload) => payload,
    };
    if payload.get("stop_hook_active").is_some_and(Json::truthy) {
        return pass();
    }
    let Some(state) = read_state(ctx.env) else {
        return pass();
    };
    let cwd = match when_truthy(payload.get("cwd")) {
        Some(Json::Str(cwd)) => cwd.clone(),
        Some(_) => return pass(),
        None => root::cwd().display().to_string(),
    };
    let sessions = pending_sessions(&state, &cwd, ctx.env);
    if sessions.is_empty() {
        return pass();
    }
    let port = match read_server_port(ctx.env) {
        Port::Invalid => return pass(),
        Port::Listening(port) => Some(port),
        Port::Missing => None,
    };
    let delivered: Vec<Delivery> = sessions
        .into_iter()
        .filter_map(|session| {
            let key = session.get_str("key")?;
            let (items, session_ended) = match port {
                Some(port) => drain_via_server(port, key)?,
                None => drain_via_file(ctx.env, key)?,
            };
            let messages: Vec<String> = items.iter().filter_map(describe_item).collect();
            (!messages.is_empty()).then(|| Delivery {
                key: key.to_string(),
                file: session.get_str("file").unwrap_or_default().to_string(),
                ui: session.get_str("mode") == Some("ui"),
                messages,
                session_ended,
            })
        })
        .collect();
    if delivered.is_empty() {
        return pass();
    }
    let output = Json::Obj(vec![
        ("decision".to_string(), Json::Str("block".to_string())),
        ("reason".to_string(), Json::Str(build_reason(&delivered))),
    ]);
    HookResult::Text(output.stringify())
}
