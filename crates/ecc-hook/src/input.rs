use std::io::{self, Read, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub const DEFAULT_MAX_STDIN: usize = 1024 * 1024;
pub const DEFAULT_STDIN_IDLE_TIMEOUT_MS: u64 = 3000;
pub const MAX_STDIN_IDLE_TIMEOUT_MS: u64 = (1 << 31) - 1;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub raw: String,
    pub truncated: bool,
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
    }
}

pub fn stderr_diagnostic(message: &str) {
    let _ = io::stderr().write_all(message.as_bytes());
}
