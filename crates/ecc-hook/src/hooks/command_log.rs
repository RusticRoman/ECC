use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::common::js::{base64url_decode, is_js_space, parse_hook_input, Json, JS_SPACE_CLASS};
use crate::common::lock::acquire_log_lock;
use crate::common::time::iso_now;
use crate::{root, Env};

pub const LOG_MAX_BYTES: u64 = 10 * 1024 * 1024;
const MAX_HEADER_DECODES: usize = 8;

static NEWLINE: LazyLock<Regex> = LazyLock::new(|| Regex::new("\n").unwrap());
static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----(?s:.)*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)",
    )
    .unwrap()
});
static SK_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u:\b)sk-[A-Za-z0-9_-]{20,}").unwrap());
static CHAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9_.-]+").unwrap());
static ASSIGNMENT_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?:(?-u:\b)|_)(?i-u:secret|api[_-]?key){s}*[:=]{s}*",
        s = JS_SPACE_CLASS
    ))
    .unwrap()
});
static TAIL_RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"--token[= ][^ ]*", "--token=<REDACTED>"),
        (
            r"(?i-u:authorization):[: ]*[^ ]*[: ]*[^ ]*",
            "Authorization:<REDACTED>",
        ),
        (r"(?-u:\b)AKIA[A-Z0-9]{16}(?-u:\b)", "<REDACTED>"),
        (r"(?-u:\b)ASIA[A-Z0-9]{16}(?-u:\b)", "<REDACTED>"),
        (r"(?i-u:password)[= ][^ ]*", "password=<REDACTED>"),
        (r"(?-u:\b)ghp_[A-Za-z0-9_]+(?-u:\b)", "<REDACTED>"),
        (r"(?-u:\b)gho_[A-Za-z0-9_]+(?-u:\b)", "<REDACTED>"),
        (r"(?-u:\b)ghs_[A-Za-z0-9_]+(?-u:\b)", "<REDACTED>"),
        (r"(?-u:\b)github_pat_[A-Za-z0-9_]+(?-u:\b)", "<REDACTED>"),
    ]
    .into_iter()
    .map(|(p, r)| (Regex::new(p).unwrap(), r))
    .collect()
});

fn is_jwt_header(header: &str) -> bool {
    if header.starts_with("eyJ") {
        return true;
    }
    let decoded = String::from_utf8_lossy(&base64url_decode(header)).into_owned();
    matches!(Json::parse(&decoded), Some(obj @ Json::Obj(_)) if matches!(obj.get("alg"), Some(Json::Str(_))))
}

fn may_be_jwt_header(seg: &str, j: usize) -> bool {
    let bytes = base64url_decode(&seg[j..(j + 4).min(seg.len())]);
    bytes.len() >= 2 && matches!(bytes[1], 0x22 | 0x20 | 0x09 | 0x0a | 0x0d)
}

fn find_jwt_header(seg: &str) -> Option<usize> {
    let b = seg.as_bytes();
    let mut decodes = 0;
    let mut j = 0;
    while j + 10 <= b.len() {
        let candidate = (j == 0 || b[j - 1] == b'-' || b[j - 1] == b'_')
            && b[j] == b'e'
            && (b[j + 1] == b'y' || b[j + 1] == b'w');
        if candidate {
            if seg[j..].starts_with("eyJ") {
                return Some(j);
            }
            if may_be_jwt_header(seg, j) {
                if decodes >= MAX_HEADER_DECODES {
                    return Some(j);
                }
                decodes += 1;
                if is_jwt_header(&seg[j..]) {
                    return Some(j);
                }
            }
        }
        j += 1;
    }
    None
}

fn redact_jwts_in_chain(chain: &str) -> String {
    if !chain.contains('.') {
        return chain.to_string();
    }
    let segs: Vec<&str> = chain.split('.').collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < segs.len() {
        let seg = segs[i];
        if i + 2 < segs.len() && !segs[i + 1].is_empty() {
            if let Some(start) = find_jwt_header(seg) {
                out.push(format!("{}<REDACTED>", &seg[..start]));
                i += 3;
                continue;
            }
        }
        out.push(seg.to_string());
        i += 1;
    }
    out.join(".")
}

fn byte(text: &[u8], i: usize) -> Option<u8> {
    text.get(i).copied()
}

fn is_space_at(text: &str, i: usize) -> bool {
    text.is_char_boundary(i) && text[i..].chars().next().is_some_and(is_js_space)
}

fn is_quote_start(text: &[u8], i: usize) -> bool {
    matches!(byte(text, i), Some(b'"' | b'\''))
        || (byte(text, i) == Some(b'$') && byte(text, i + 1) == Some(b'\''))
}

fn skip_quoted(text: &[u8], start: usize) -> usize {
    let ansi = text[start] == b'$';
    let quote = if ansi { b'\'' } else { text[start] };
    let escapes = ansi || quote == b'"';
    let mut i = start + if ansi { 2 } else { 1 };
    while i < text.len() {
        if escapes && text[i] == b'\\' {
            i += 2;
        } else if text[i] == quote {
            return i + 1;
        } else {
            i += 1;
        }
    }
    text.len()
}

fn word_end(text: &str, start: usize) -> usize {
    let b = text.as_bytes();
    let mut i = start;
    while i < b.len() && !is_space_at(text, i) {
        if is_quote_start(b, i) {
            i = skip_quoted(b, i);
        } else if b[i] == b'\\' {
            i += 2;
        } else {
            i += 1;
        }
    }
    i.min(b.len())
}

fn enclosed_end(text: &str, start: usize, open: &[u8]) -> usize {
    let b = text.as_bytes();
    let close = if open == b"\"" { b'"' } else { b'\'' };
    let escapes = open != b"'";
    if byte(b, start) == Some(close) {
        return if start + 1 >= b.len() || is_space_at(text, start + 1) {
            start
        } else {
            word_end(text, start)
        };
    }
    let mut i = start;
    while i < b.len() && b[i] != close {
        i += if escapes && b[i] == b'\\' { 2 } else { 1 };
    }
    i.min(b.len())
}

fn redact_assignments(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut scan = 0;
    let mut open: Option<&[u8]> = None;
    let mut last = 0;
    while last <= text.len() {
        let Some(found) = ASSIGNMENT_KEY.find_at(text, last) else {
            break;
        };
        let value_start = found.end();
        last = value_start;
        while scan < value_start {
            match open {
                None => {
                    if is_quote_start(b, scan) {
                        let quote: &[u8] = if b[scan] == b'$' {
                            b"$'"
                        } else {
                            &b[scan..=scan]
                        };
                        scan += quote.len();
                        open = Some(quote);
                    } else {
                        scan += if b[scan] == b'\\' { 2 } else { 1 };
                    }
                }
                Some(quote) if quote != b"'" && b[scan] == b'\\' => scan += 2,
                Some(quote) => {
                    let close = if quote == b"\"" { b'"' } else { b'\'' };
                    if b[scan] == close {
                        open = None;
                    }
                    scan += 1;
                }
            }
        }
        let end = match open {
            None => word_end(text, value_start),
            Some(quote) => enclosed_end(text, value_start, quote),
        };
        if end > value_start {
            out.push_str(&text[copied..value_start]);
            out.push_str("<REDACTED>");
            copied = end;
            last = end;
        }
    }
    out.push_str(&text[copied..]);
    out
}

pub fn sanitize_command(command: &str) -> String {
    let masked = NEWLINE.replace_all(command, " ");
    let masked = PRIVATE_KEY.replace_all(&masked, "<REDACTED>");
    let masked = SK_KEY.replace_all(&masked, "<REDACTED>");
    let masked = CHAIN.replace_all(&masked, |c: &Captures| redact_jwts_in_chain(&c[0]));
    let mut text = redact_assignments(&masked);
    for (pattern, replacement) in TAIL_RULES.iter() {
        text = pattern.replace_all(&text, *replacement).into_owned();
    }
    text
}

fn append_only(file_path: &Path, data: &str) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(file_path)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(data.as_bytes())
}

fn append_line(file_path: &Path, line: &str) -> io::Result<()> {
    let data = format!("{line}\n");
    if let Some(parent) = file_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let Some(lock) = acquire_log_lock(file_path) else {
        return append_only(file_path, &data);
    };
    let result = (|| {
        let stat = fs::metadata(file_path).ok().filter(fs::Metadata::is_file);
        if let Some(stat) = &stat {
            if stat.permissions().mode() & 0o077 != 0 {
                fs::set_permissions(file_path, fs::Permissions::from_mode(0o600))?;
            }
            if stat.len() > 0 && stat.len() + data.len() as u64 > LOG_MAX_BYTES {
                let mut rotated = file_path.as_os_str().to_owned();
                rotated.push(".1");
                let _ = fs::rename(file_path, rotated);
            }
        }
        append_only(file_path, &data)
    })();
    let _ = lock.release();
    result
}

pub fn run(raw: &str, mode: &str, env: &Env) {
    let (file_name, prefix) = match mode {
        "audit" => ("bash-commands.log", ""),
        "cost" => ("cost-tracker.log", "tool=Bash command="),
        _ => return,
    };
    let Some(input) = parse_hook_input(raw) else {
        return;
    };
    let command = input
        .get("tool_input")
        .and_then(|t| t.get("command"))
        .filter(|c| c.truthy())
        .map(Json::to_js_string)
        .unwrap_or_else(|| "?".to_string());
    let line = format!("[{}] {prefix}{}", iso_now(), sanitize_command(&command));
    let _ = append_line(&root::claude_default(env).join(file_name), &line);
}
