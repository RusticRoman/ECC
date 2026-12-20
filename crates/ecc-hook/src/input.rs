use std::io::{self, Read, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::common::js::{from_json_str, is_safe_integer};

pub const DEFAULT_MAX_STDIN: usize = 1024 * 1024;
pub const DEFAULT_STDIN_IDLE_TIMEOUT_MS: u64 = 3000;
pub const MAX_STDIN_IDLE_TIMEOUT_MS: u64 = (1 << 31) - 1;

const MAX_CONTEXT_TOKEN_UNITS: usize = 256;
const CONTEXT_KEYS: [&str; 4] = ["hook_event_name", "tool_name", "cwd", "session_id"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookContext {
    pub hook_event_name: String,
    pub tool_name: String,
    pub stop_hook_active: Option<bool>,
    pub cwd: String,
    pub session_id: String,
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
    overflow: bool,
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
            overflow: false,
            current_key: String::new(),
            state: ScanState::Root,
            primitive: String::new(),
            pending: Vec::new(),
        }
    }
}

fn decode_json_string(raw: &str) -> String {
    from_json_str::<String>(&format!("\"{raw}\"")).unwrap_or_default()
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
        if self.role == StringRole::None {
            return;
        }
        if self.buffer_units < MAX_CONTEXT_TOKEN_UNITS {
            self.buffer.push(c);
            self.buffer_units += c.len_utf16();
        } else {
            self.overflow = true;
        }
    }

    fn reset_buffer(&mut self) {
        self.buffer.clear();
        self.buffer_units = 0;
        self.overflow = false;
    }

    fn context_for(mut self, truncated: bool) -> HookContext {
        self.finish();
        if truncated {
            self.context.cwd.clear();
            self.context.session_id.clear();
        }
        self.context
    }

    pub fn push(&mut self, chunk: &str) {
        for c in chunk.chars() {
            if self.in_string {
                if self.escaped {
                    if self.role != StringRole::None {
                        if self.buffer_units < MAX_CONTEXT_TOKEN_UNITS {
                            self.buffer.push('\\');
                            self.buffer.push(c);
                            self.buffer_units += 1 + c.len_utf16();
                        } else {
                            self.overflow = true;
                        }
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
                            let key = self.current_key.as_str();
                            let capped = self.overflow && matches!(key, "cwd" | "session_id");
                            let value = if capped { String::new() } else { value };
                            match key {
                                "hook_event_name" => self.context.hook_event_name = value,
                                "tool_name" => self.context.tool_name = value,
                                "cwd" => self.context.cwd = value,
                                "session_id" => self.context.session_id = value,
                                _ => {}
                            }
                            self.state = ScanState::AfterValue;
                        }
                        StringRole::None => {}
                    }
                    self.in_string = false;
                    self.role = StringRole::None;
                    self.reset_buffer();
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
                    && CONTEXT_KEYS.contains(&self.current_key.as_str())
                {
                    StringRole::Value
                } else {
                    StringRole::None
                };
                self.reset_buffer();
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

pub fn resolve_max_stdin(value: Option<&str>, diagnostic: &mut dyn FnMut(&str)) -> usize {
    let Some(value) = value else {
        return DEFAULT_MAX_STDIN;
    };
    if value.is_empty() {
        return DEFAULT_MAX_STDIN;
    }
    let parsed = parse_js_number(value);
    match parsed {
        Some(n) if is_safe_integer(n) && n > 0.0 => {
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
        Some(n) if is_safe_integer(n) && n >= 0.0 => {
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

fn complete_len(bytes: &[u8]) -> usize {
    let end = bytes.len();
    for i in (end.saturating_sub(3)..end).rev() {
        let need = match bytes[i] {
            b if b & 0xC0 == 0x80 => continue,
            b if b >= 0xF0 => 4,
            b if b >= 0xE0 => 3,
            b if b >= 0xC0 => 2,
            _ => 1,
        };
        return if need > end - i { i } else { end };
    }
    end
}

pub fn decode(bytes: &[u8], drop_incomplete_tail: bool) -> String {
    let end = if drop_incomplete_tail {
        complete_len(bytes)
    } else {
        bytes.len()
    };
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn is_complete_json_object(text: &str) -> bool {
    from_json_str::<serde_json::Value>(text)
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
                    let raw = if truncated {
                        decode(&accepted, true)
                    } else {
                        let pending = decode(&accepted, false);
                        if is_complete_json_object(&pending) {
                            return Input {
                                raw: pending,
                                truncated: false,
                                context: scanner.context_for(false),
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
                        context: scanner.context_for(true),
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
    Input {
        raw: decode(&accepted, truncated),
        truncated,
        context: scanner.context_for(truncated),
    }
}

pub fn stderr_diagnostic(message: &str) {
    let _ = io::stderr().write_all(message.as_bytes());
}

#[cfg(kani)]
mod proofs {
    use super::complete_len;

    /// Any bytes: the index stays in bounds and at most three bytes are dropped.
    #[kani::proof]
    #[kani::unwind(6)]
    fn at_most_three_bytes_are_dropped() {
        let bytes: [u8; 5] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        let end = complete_len(&bytes[..len]);
        assert!(end <= len && len - end <= 3);
    }

    /// Text cut inside its last character is cut back to the character before it.
    #[kani::proof]
    #[kani::unwind(6)]
    fn a_cut_character_is_dropped_whole() {
        let (first, last): (char, char) = (kani::any(), kani::any());
        let mut bytes = [0u8; 8];
        let start = first.encode_utf8(&mut bytes).len();
        let full = last.encode_utf8(&mut bytes[start..]).len();
        let kept: usize = kani::any();
        kani::assume(kept <= full);
        let expected = if kept == full { start + full } else { start };
        assert_eq!(complete_len(&bytes[..start + kept]), expected);
    }
}
