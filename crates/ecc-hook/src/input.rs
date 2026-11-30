use std::io::{self, Read, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub const DEFAULT_MAX_STDIN: usize = 1024 * 1024;
pub const DEFAULT_STDIN_IDLE_TIMEOUT_MS: u64 = 3000;
pub const MAX_STDIN_IDLE_TIMEOUT_MS: u64 = (1 << 31) - 1;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

const MAX_CONTEXT_TOKEN_UNITS: usize = 256;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookContext {
    pub hook_event_name: String,
    pub tool_name: String,
    pub stop_hook_active: Option<bool>,
}

impl HookContext {
    pub fn to_json(&self) -> String {
        serde_json::json!({
            "hookEventName": self.hook_event_name,
            "toolName": self.tool_name,
            "stopHookActive": self.stop_hook_active,
        })
        .to_string()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanState {
    Root,
    Key,
    Colon,
    Value,
    AfterValue,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StringRole {
    None,
    Key,
    Value,
}

pub struct ContextScanner {
    pub context: HookContext,
    depth: usize,
    in_string: bool,
    escaped: bool,
    role: StringRole,
    buffer: String,
    buffer_units: usize,
    current_key: String,
    state: ScanState,
    primitive: String,
    pending: Vec<u8>,
}

impl Default for ContextScanner {
    fn default() -> Self {
        Self {
            context: HookContext::default(),
            depth: 0,
            in_string: false,
            escaped: false,
            role: StringRole::None,
            buffer: String::new(),
            buffer_units: 0,
            current_key: String::new(),
            state: ScanState::Root,
            primitive: String::new(),
            pending: Vec::new(),
        }
    }
}

fn decode_json_string(raw: &str) -> String {
    serde_json::from_str::<String>(&format!("\"{raw}\"")).unwrap_or_default()
}

impl ContextScanner {
    pub fn push_bytes(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        let mut text = String::new();
        let mut rest: &[u8] = &self.pending;
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    rest = &[];
                    break;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    text.push_str(std::str::from_utf8(valid).unwrap_or_default());
                    match error.error_len() {
                        Some(len) => {
                            text.push('\u{FFFD}');
                            rest = &after[len..];
                        }
                        None => {
                            rest = after;
                            break;
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        self.push(&text);
    }

    pub fn finish(&mut self) {
        if !self.pending.is_empty() {
            self.pending.clear();
            self.push("\u{FFFD}");
        }
    }

    fn commit_primitive(&mut self) {
        if self.current_key == "stop_hook_active" {
            match self.primitive.as_str() {
                "true" => self.context.stop_hook_active = Some(true),
                "false" => self.context.stop_hook_active = Some(false),
                _ => {}
            }
        }
        self.primitive.clear();
    }

    fn buffer_char(&mut self, c: char) {
        if self.role != StringRole::None && self.buffer_units < MAX_CONTEXT_TOKEN_UNITS {
            self.buffer.push(c);
            self.buffer_units += c.len_utf16();
        }
    }

    pub fn push(&mut self, chunk: &str) {
        for c in chunk.chars() {
            if self.in_string {
                if self.escaped {
                    if self.role != StringRole::None && self.buffer_units < MAX_CONTEXT_TOKEN_UNITS
                    {
                        self.buffer.push('\\');
                        self.buffer.push(c);
                        self.buffer_units += 1 + c.len_utf16();
                    }
                    self.escaped = false;
                    continue;
                }
                if c == '\\' {
                    self.escaped = true;
                    continue;
                }
                if c == '"' {
                    let value = decode_json_string(&self.buffer);
                    match self.role {
                        StringRole::Key => {
                            self.current_key = value;
                            self.state = ScanState::Colon;
                        }
                        StringRole::Value => {
                            if self.current_key == "hook_event_name" {
                                self.context.hook_event_name = value;
                            } else if self.current_key == "tool_name" {
                                self.context.tool_name = value;
                            }
                            self.state = ScanState::AfterValue;
                        }
                        StringRole::None => {}
                    }
                    self.in_string = false;
                    self.role = StringRole::None;
                    self.buffer.clear();
                    self.buffer_units = 0;
                    continue;
                }
                self.buffer_char(c);
                continue;
            }
            if c == '"' {
                self.in_string = true;
                self.role = if self.depth == 1 && self.state == ScanState::Key {
                    StringRole::Key
                } else if self.depth == 1
                    && self.state == ScanState::Value
                    && (self.current_key == "hook_event_name" || self.current_key == "tool_name")
                {
                    StringRole::Value
                } else {
                    StringRole::None
                };
                self.buffer.clear();
                self.buffer_units = 0;
                continue;
            }
            if c == '{' || c == '[' {
                self.depth += 1;
                if self.depth == 1 {
                    self.state = ScanState::Key;
                }
                continue;
            }
            if c == '}' || c == ']' {
                if self.depth == 1 && !self.primitive.is_empty() {
                    self.commit_primitive();
                }
                self.depth = self.depth.saturating_sub(1);
                continue;
            }
            if self.depth != 1 || c.is_whitespace() || c == '\u{FEFF}' {
                continue;
            }
            if self.state == ScanState::Colon && c == ':' {
                self.state = ScanState::Value;
                self.primitive.clear();
                continue;
            }
            if matches!(self.state, ScanState::Value | ScanState::AfterValue) && c == ',' {
                if self.state == ScanState::Value {
                    self.commit_primitive();
                }
                self.current_key.clear();
                self.state = ScanState::Key;
                continue;
            }
            if self.state == ScanState::Value
                && self.current_key == "stop_hook_active"
                && self.primitive.encode_utf16().count() < 5
            {
                self.primitive.push(c);
            }
        }
    }
}

pub fn scan_context(text: &str) -> HookContext {
    let mut scanner = ContextScanner::default();
    scanner.push(text);
    scanner.context
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub raw: String,
    pub truncated: bool,
    pub context: HookContext,
}

fn parse_js_number(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(0.0);
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        return u64::from_str_radix(hex, 16).ok().map(|v| v as f64);
    }
    if trimmed
        .chars()
        .any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E')
    {
        return None;
    }
    trimmed.parse::<f64>().ok()
}

fn safe_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER
}

pub fn resolve_max_stdin(value: Option<&str>, diagnostic: &mut dyn FnMut(&str)) -> usize {
    let Some(value) = value else {
        return DEFAULT_MAX_STDIN;
    };
    if value.is_empty() {
        return DEFAULT_MAX_STDIN;
    }
    let parsed = parse_js_number(value);
    match parsed {
        Some(n) if safe_integer(n) && n > 0.0 => {
            if n > DEFAULT_MAX_STDIN as f64 {
                diagnostic("[Hook] ECC_HOOK_INPUT_MAX_BYTES exceeds the 1 MiB safety maximum; clamping to 1 MiB\n");
                DEFAULT_MAX_STDIN
            } else {
                n as usize
            }
        }
        _ => {
            diagnostic("[Hook] ECC_HOOK_INPUT_MAX_BYTES must be a positive safe integer; using the 1 MiB default\n");
            DEFAULT_MAX_STDIN
        }
    }
}

pub fn resolve_idle_timeout(value: Option<&str>, diagnostic: &mut dyn FnMut(&str)) -> u64 {
    let text = value.unwrap_or("").trim();
    if text.is_empty() {
        return DEFAULT_STDIN_IDLE_TIMEOUT_MS;
    }
    match parse_js_number(text) {
        Some(n) if safe_integer(n) && n >= 0.0 => {
            if n > MAX_STDIN_IDLE_TIMEOUT_MS as f64 {
                diagnostic(&format!(
                    "[Hook] ECC_HOOK_INPUT_IDLE_TIMEOUT_MS exceeds the {MAX_STDIN_IDLE_TIMEOUT_MS} ms timer maximum; clamping to it\n"
                ));
                MAX_STDIN_IDLE_TIMEOUT_MS
            } else {
                n as u64
            }
        }
        _ => {
            diagnostic("[Hook] ECC_HOOK_INPUT_IDLE_TIMEOUT_MS must be a non-negative safe integer; using the 3000 ms default\n");
            DEFAULT_STDIN_IDLE_TIMEOUT_MS
        }
    }
}

pub fn is_truthy_flag(value: Option<&str>) -> bool {
    matches!(
        value.map(|v| v.to_ascii_lowercase()).as_deref(),
        Some("1") | Some("true") | Some("yes")
    )
}

pub fn decode(bytes: &[u8], drop_incomplete_tail: bool) -> String {
    if drop_incomplete_tail {
        let mut end = bytes.len();
        let start = end.saturating_sub(3);
        for i in (start..end).rev() {
            let b = bytes[i];
            if b & 0xC0 == 0x80 {
                continue;
            }
            let need = if b >= 0xF0 {
                4
            } else if b >= 0xE0 {
                3
            } else if b >= 0xC0 {
                2
            } else {
                1
            };
            if need > end - i {
                end = i;
            }
            break;
        }
        return String::from_utf8_lossy(&bytes[..end]).into_owned();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn is_complete_json_object(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .map(|v| v.is_object())
        .unwrap_or(false)
}

pub fn read_bounded<R: Read + Send + 'static>(
    mut reader: R,
    max_stdin: usize,
    upstream_truncated: bool,
    idle_timeout_ms: u64,
    diagnostic: &mut dyn FnMut(&str),
) -> Input {
    let (tx, rx) = mpsc::channel::<io::Result<Vec<u8>>>();
    thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(Ok(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
        }
    });

    let mut accepted: Vec<u8> = Vec::new();
    let mut truncated = upstream_truncated;
    let mut scanner = ContextScanner::default();
    loop {
        let next = if idle_timeout_ms > 0 {
            match rx.recv_timeout(Duration::from_millis(idle_timeout_ms)) {
                Ok(chunk) => Some(chunk),
                Err(mpsc::RecvTimeoutError::Disconnected) => None,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    scanner.finish();
                    let context = scanner.context;
                    let raw = if truncated {
                        decode(&accepted, true)
                    } else {
                        let pending = decode(&accepted, false);
                        if is_complete_json_object(&pending) {
                            return Input {
                                raw: pending,
                                truncated: false,
                                context,
                            };
                        }
                        pending
                    };
                    diagnostic(&format!(
                        "[Hook] stdin stayed open without EOF for {idle_timeout_ms} ms; treating the hook input as incomplete\n"
                    ));
                    return Input {
                        raw,
                        truncated: true,
                        context,
                    };
                }
            }
        } else {
            rx.recv().ok()
        };
        match next {
            None => break,
            Some(Err(_)) => {
                truncated = true;
                break;
            }
            Some(Ok(chunk)) => {
                scanner.push_bytes(&chunk);
                let remaining = max_stdin.saturating_sub(accepted.len());
                let take = remaining.min(chunk.len());
                accepted.extend_from_slice(&chunk[..take]);
                if take < chunk.len() {
                    truncated = true;
                }
            }
        }
    }
    scanner.finish();
    Input {
        raw: decode(&accepted, truncated),
        truncated,
        context: scanner.context,
    }
}

pub fn stderr_diagnostic(message: &str) {
    let _ = io::stderr().write_all(message.as_bytes());
}
