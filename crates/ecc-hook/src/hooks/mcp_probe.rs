use std::io::{self, Read};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::common::js::{js_trim, utf16_prefix, Json};
use crate::Env;

const HEALTHY_HTTP_CODES: [u16; 16] = [
    200, 201, 202, 204, 301, 302, 303, 304, 307, 308, 400, 401, 403, 404, 405, 406,
];
const BLOCKED_ENV_PREFIXES: [&str; 8] = [
    "LD_",
    "DYLD_",
    "NODE_OPTIONS",
    "NODE_PATH",
    "PATH",
    "PYTHONPATH",
    "RUBYLIB",
    "PERL5LIB",
];
const STDERR_LIMIT: usize = 4000;
const POLL: Duration = Duration::from_millis(5);

pub struct Probe {
    pub ok: bool,
    pub status: Option<i64>,
    pub reason: String,
}

fn fail(reason: String) -> Probe {
    Probe {
        ok: false,
        status: None,
        reason,
    }
}

fn timeout(ms: f64) -> Option<Duration> {
    (ms > 0.0 && ms.is_finite()).then(|| Duration::from_millis(ms as u64))
}

fn url_scheme(url: &str) -> Option<String> {
    let re = Regex::new(r"^\s*([A-Za-z][A-Za-z0-9+.\-]*):").expect("scheme");
    re.captures(url).map(|c| c[1].to_ascii_lowercase())
}

fn url_host_port(url: &str, https: bool) -> (String, u16) {
    let rest = url.split_once("//").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let default = if https { 443 } else { 80 };
    if let Some(stripped) = authority.strip_prefix('[') {
        let (host, tail) = stripped.split_once(']').unwrap_or((stripped, ""));
        let port = tail.strip_prefix(':').and_then(|p| p.parse().ok());
        return (host.to_string(), port.unwrap_or(default));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => (host.to_string(), port.parse().unwrap_or(default)),
        None => (authority.to_string(), default),
    }
}

fn http_error_reason(error: &ureq::Error, url: &str, https: bool) -> String {
    let (host, port) = url_host_port(url, https);
    match error {
        ureq::Error::Timeout(_) => "request timed out".to_string(),
        ureq::Error::HostNotFound => format!("getaddrinfo ENOTFOUND {host}"),
        ureq::Error::Io(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
            format!("connect ECONNREFUSED {host}:{port}")
        }
        ureq::Error::Io(e) if e.kind() == io::ErrorKind::ConnectionReset => {
            "socket hang up".to_string()
        }
        ureq::Error::Io(e) if e.kind() == io::ErrorKind::TimedOut => {
            "request timed out".to_string()
        }
        other => other.to_string(),
    }
}

fn header_values(value: &Json) -> Vec<String> {
    match value {
        Json::Null => Vec::new(),
        Json::Arr(items) => items.iter().map(Json::to_js_string).collect(),
        other => vec![other.to_js_string()],
    }
}

pub fn http(url: &Json, headers: Option<&Json>, timeout_ms: f64) -> Result<Probe, String> {
    let url = url.to_js_string();
    let scheme = url_scheme(&url).ok_or_else(|| "Invalid URL".to_string())?;
    if scheme != "http" && scheme != "https" {
        return Err(format!(
            "Protocol \"{scheme}:\" not supported. Expected \"http:\""
        ));
    }
    let https = scheme == "https";
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .user_agent(ureq::config::AutoHeaderValue::None)
        .accept(ureq::config::AutoHeaderValue::None)
        .accept_encoding(ureq::config::AutoHeaderValue::None)
        .timeout_global(timeout(timeout_ms))
        .build()
        .into();
    let mut request = agent.get(url.trim());
    if let Some(Json::Obj(entries)) = headers {
        for (name, value) in entries {
            for item in header_values(value) {
                request = request.header(name.as_str(), item.as_str());
            }
        }
    }
    match request.call() {
        Ok(response) => {
            let code = response.status().as_u16();
            Ok(Probe {
                ok: HEALTHY_HTTP_CODES.contains(&code),
                status: Some(i64::from(code)),
                reason: format!("HTTP {code}"),
            })
        }
        Err(ureq::Error::BadUri(_) | ureq::Error::Http(_)) => Err("Invalid URL".to_string()),
        Err(error) => Ok(fail(http_error_reason(&error, &url, https))),
    }
}

fn signal_name(signal: i32) -> String {
    let name = match signal {
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGILL => "SIGILL",
        libc::SIGTRAP => "SIGTRAP",
        libc::SIGABRT => "SIGABRT",
        libc::SIGBUS => "SIGBUS",
        libc::SIGFPE => "SIGFPE",
        libc::SIGKILL => "SIGKILL",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGUSR2 => "SIGUSR2",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGALRM => "SIGALRM",
        libc::SIGTERM => "SIGTERM",
        _ => return signal.to_string(),
    };
    name.to_string()
}

pub fn spawn_error(syscall: &str, command: &str, error: &io::Error) -> String {
    let code = match error.raw_os_error() {
        Some(libc::ENOENT) => "ENOENT",
        Some(libc::EACCES) => "EACCES",
        Some(libc::EPERM) => "EPERM",
        Some(libc::ENOTDIR) => "ENOTDIR",
        Some(libc::E2BIG) => "E2BIG",
        Some(libc::ENOEXEC) => "ENOEXEC",
        _ => return format!("{syscall} {command} {error}"),
    };
    format!("{syscall} {command} {code}")
}

fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        let _ = tx.send(buf);
    });
    rx
}

fn collect(rx: &mpsc::Receiver<Vec<u8>>, wait: Duration) -> String {
    rx.recv_timeout(wait)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

fn wait_until(child: &mut Child, deadline: Option<Instant>) -> Option<ExitStatus> {
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return None;
        }
        thread::sleep(POLL);
    }
}

fn exited(stderr: &str, status: ExitStatus) -> Probe {
    let code = status.code().map(i64::from);
    let detail = match (status.signal(), code) {
        (Some(signal), _) => signal_name(signal),
        (None, Some(code)) if code != 0 => code.to_string(),
        _ => "unknown".to_string(),
    };
    let trimmed = js_trim(stderr);
    Probe {
        ok: false,
        status: code,
        reason: if trimmed.is_empty() {
            format!("process exited before handshake ({detail})")
        } else {
            trimmed.to_string()
        },
    }
}

fn describe_non_string(value: &Json) -> String {
    match value {
        Json::Num(_) => format!("type number ({})", value.to_js_string()),
        Json::Bool(b) => format!("type boolean ({b})"),
        Json::Arr(_) => "an instance of Array".to_string(),
        _ => "an instance of Object".to_string(),
    }
}

pub fn command(server: &str, config: &Json, env: &Env, timeout_ms: f64) -> Probe {
    let command = match config.get("command") {
        Some(Json::Str(s)) => s.clone(),
        Some(other) => {
            return fail(format!(
                "The \"file\" argument must be of type string. Received {}",
                describe_non_string(other)
            ))
        }
        None => return fail("unsupported MCP server config".to_string()),
    };
    let args: Vec<String> = match config.get("args") {
        Some(Json::Arr(items)) => items.iter().map(Json::to_js_string).collect(),
        _ => Vec::new(),
    };
    let mut merged = env.clone();
    if let Some(Json::Obj(entries)) = config.get("env") {
        for (key, value) in entries {
            let upper = key.to_uppercase();
            if BLOCKED_ENV_PREFIXES.iter().any(|p| upper.starts_with(p)) {
                continue;
            }
            merged.insert(key.clone(), value.to_js_string());
        }
    }
    let spawned = Command::new(&command)
        .args(&args)
        .env_clear()
        .envs(&merged)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => return fail(spawn_error("spawn", &command, &error)),
    };
    let stdin = child.stdin.take();
    let stderr_rx = drain(child.stderr.take());
    let deadline = Instant::now() + timeout(timeout_ms).unwrap_or(Duration::ZERO);
    let status = wait_until(&mut child, Some(deadline));
    let result = match status {
        Some(status) => exited(
            &utf16_prefix(
                &collect(&stderr_rx, Duration::from_millis(200)),
                STDERR_LIMIT,
            ),
            status,
        ),
        None => {
            unsafe {
                libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
            }
            Probe {
                ok: true,
                status: None,
                reason: format!("{server} accepted a new stdio process"),
            }
        }
    };
    drop(stdin);
    result
}

pub struct SyncResult {
    pub error: Option<String>,
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

pub fn spawn_sync(bin: &str, argv: &[String], env: &Env, timeout_ms: f64) -> SyncResult {
    let spawned = Command::new(bin)
        .args(argv)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            return SyncResult {
                error: Some(spawn_error("spawnSync", bin, &error)),
                status: None,
                stdout: String::new(),
                stderr: String::new(),
            }
        }
    };
    let stdout_rx = drain(child.stdout.take());
    let stderr_rx = drain(child.stderr.take());
    let deadline = timeout(timeout_ms).map(|t| Instant::now() + t);
    let status = wait_until(&mut child, deadline);
    let error = if status.is_none() {
        unsafe {
            libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
        }
        let _ = child.wait();
        Some(format!("spawnSync {bin} ETIMEDOUT"))
    } else {
        None
    };
    let wait = Duration::from_millis(200);
    SyncResult {
        error,
        status: status.and_then(|s| s.code()),
        stdout: collect(&stdout_rx, wait),
        stderr: collect(&stderr_rx, wait),
    }
}
