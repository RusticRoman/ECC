use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;

use crate::common::git::git;
use crate::common::js::{is_js_space, js_trim, quote, utf16_len, Json, JS_DOT, JS_SPACE_CLASS};
use crate::common::spawn::run_command;
use crate::output::write_stderr;
use crate::{root, Env, HookResult};

pub const LINTER_TIMEOUT_MS: u64 = 30000;
const CMD_TOKEN_ENV_PREFIX: &str = "ECC_LINTER_TOKEN_";
const CHECKABLE_EXTENSIONS: [&str; 7] = [".js", ".jsx", ".ts", ".tsx", ".py", ".go", ".rs"];

#[derive(Debug, Clone, PartialEq)]
pub struct Evaluation {
    pub output: String,
    pub exit_code: i32,
    pub stderr: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileIssue {
    pub kind: &'static str,
    pub message: String,
    pub line: usize,
    pub severity: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MessageIssue {
    pub kind: &'static str,
    pub message: String,
    pub suggestion: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MessageValidation {
    pub message: Option<String>,
    pub issues: Vec<MessageIssue>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LinterInvocation {
    pub command: String,
    pub args: Vec<String>,
    pub env: Option<Env>,
    pub timeout_ms: u64,
    pub shell: bool,
    pub windows_verbatim_arguments: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommandRun {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LintOutcome {
    pub success: bool,
    pub output: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LintResults {
    pub eslint: Option<LintOutcome>,
    pub pylint: Option<LintOutcome>,
    pub golint: Option<LintOutcome>,
}

struct Heredoc {
    body: String,
    expands: bool,
    bash32_body: Option<String>,
    end: usize,
}

fn cached(cell: &'static OnceLock<Regex>, pattern: impl FnOnce() -> String) -> &'static Regex {
    cell.get_or_init(|| Regex::new(&pattern()).unwrap())
}

fn non_space() -> String {
    format!("[^{}]", &JS_SPACE_CLASS[1..JS_SPACE_CLASS.len() - 1])
}

fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_js_space)
}

fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
}

fn staged_files(cwd: &Path, env: &Env) -> Vec<String> {
    git(
        &["diff", "--cached", "--name-only", "--diff-filter=ACMR"],
        Some(cwd),
        env,
    )
    .map(|out| {
        out.split('\n')
            .filter(|f| !f.is_empty())
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default()
}

fn staged_file_content(file: &str, cwd: &Path, env: &Env) -> Option<String> {
    let mut command = Command::new("git");
    command
        .arg("show")
        .arg(format!(":{file}"))
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let outcome = run_command(command, "git", b"", None);
    if outcome.error.is_some() || outcome.status != Some(0) {
        return None;
    }
    Some(String::from_utf8_lossy(&outcome.stdout).into_owned())
}

pub fn should_check_file(file: &str) -> bool {
    CHECKABLE_EXTENSIONS.iter().any(|ext| file.ends_with(ext))
}

pub fn is_placeholder_secret(value: &str) -> bool {
    static PATTERNS: OnceLock<[Regex; 4]> = OnceLock::new();
    let v = js_trim(value);
    if v.is_empty() {
        return true;
    }
    PATTERNS
        .get_or_init(|| {
            [
                Regex::new(r"^process\.env\.[A-Za-z0-9_]+$").unwrap(),
                Regex::new(r"^\$\{[^}]*\}$").unwrap(),
                Regex::new(r"^<[^<>]*>$").unwrap(),
                Regex::new(r"^(?i-u:REPLACE_ME|CHANGE_?ME|YOUR[_-]?API[_-]?KEY|YOUR[_-]?KEY[_-]?HERE|API[_-]?KEY|SECRET|TOKEN|KEY|TODO|TBD|FIXME|XXX+)$").unwrap(),
            ]
        })
        .iter()
        .any(|re| re.is_match(v))
}

fn has_debugger(line: &str) -> bool {
    let word = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    let bytes = line.as_bytes();
    line.match_indices("debugger").any(|(i, m)| {
        !word(i.checked_sub(1).and_then(|p| bytes.get(p))) && !word(bytes.get(i + m.len()))
    })
}

fn todo_text(line: &str) -> Option<&str> {
    static RE: OnceLock<Regex> = OnceLock::new();
    static ISSUE: OnceLock<Regex> = OnceLock::new();
    let re = cached(&RE, || {
        let s = JS_SPACE_CLASS;
        format!(
            r"(?://|#){s}*(?:TODO|FIXME):?{s}*({}{JS_DOT}*)",
            non_space()
        )
    });
    let text = re.captures(line)?.get(1)?.as_str();
    let issue = cached(&ISSUE, || r"#[0-9]+|(?i-u:issue)".to_string());
    (!issue.is_match(text)).then_some(text)
}

fn quoted_api_key(line: &str) -> Option<&str> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = cached(&RE, || {
        let s = JS_SPACE_CLASS;
        format!(r#"(?i-u:api[_-]?key){s}*[=:]{s}*['"]([^'"]+)['"]"#)
    });
    Some(re.captures(line)?.get(1)?.as_str())
}

fn unquoted_api_key(line: &str) -> Option<&str> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = cached(&RE, || {
        let s = JS_SPACE_CLASS;
        format!(r"(?i-u:api[_-]?key){s}*[=:]{s}*([A-Za-z0-9_-]+)")
    });
    let mut pos = 0;
    while pos <= line.len() {
        let caps = re.captures_at(line, pos)?;
        let token = caps.get(1)?.as_str();
        if token.len() >= 12 && token.bytes().any(|b| b.is_ascii_digit()) {
            return Some(token);
        }
        pos = caps.get(0)?.start() + 1;
    }
    None
}

fn secret_names(line: &str) -> Vec<&'static str> {
    static RES: OnceLock<[Regex; 4]> = OnceLock::new();
    let fixed = RES.get_or_init(|| {
        [
            Regex::new(r"sk-ant-[a-zA-Z0-9_-]{20,}").unwrap(),
            Regex::new(r"sk-[a-zA-Z0-9]{20,}").unwrap(),
            Regex::new(r"ghp_[a-zA-Z0-9]{36}").unwrap(),
            Regex::new(r"AKIA[A-Z0-9]{16}").unwrap(),
        ]
    });
    let names = [
        "Anthropic API key",
        "OpenAI API key",
        "GitHub PAT",
        "AWS Access Key",
    ];
    let mut found: Vec<&'static str> = fixed
        .iter()
        .zip(names)
        .filter(|(re, _)| re.is_match(line))
        .map(|(_, name)| name)
        .collect();
    for value in [quoted_api_key(line), unquoted_api_key(line)] {
        if value.is_some_and(|v| !is_placeholder_secret(v)) {
            found.push("API key");
        }
    }
    found
}

pub fn find_file_issues_in(file: &str, cwd: &Path, env: &Env) -> Vec<FileIssue> {
    let mut issues = Vec::new();
    let Some(content) = staged_file_content(file, cwd, env) else {
        return issues;
    };
    for (index, line) in content.split('\n').enumerate() {
        let line_num = index + 1;
        let trimmed = js_trim(line);
        if line.contains("console.log")
            && !trimmed.starts_with("//")
            && !trimmed.starts_with('*')
            && !trimmed.starts_with('#')
        {
            issues.push(FileIssue {
                kind: "console.log",
                message: format!("console.log found at line {line_num}"),
                line: line_num,
                severity: "warning",
            });
        }
        if has_debugger(line) && !trimmed.starts_with("//") && !trimmed.starts_with('#') {
            issues.push(FileIssue {
                kind: "debugger",
                message: format!("debugger statement at line {line_num}"),
                line: line_num,
                severity: "error",
            });
        }
        if let Some(text) = todo_text(line) {
            issues.push(FileIssue {
                kind: "todo",
                message: format!(
                    "TODO/FIXME without issue reference at line {line_num}: \"{}\"",
                    js_trim(text)
                ),
                line: line_num,
                severity: "info",
            });
        }
        for name in secret_names(line) {
            issues.push(FileIssue {
                kind: "secret",
                message: format!("Potential {name} exposed at line {line_num}"),
                line: line_num,
                severity: "error",
            });
        }
    }
    issues
}

pub fn find_file_issues(file: &str, env: &Env) -> Vec<FileIssue> {
    find_file_issues_in(file, &root::cwd(), env)
}

fn ends_with_odd_backslashes(text: &str) -> bool {
    text.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1
}

fn heredoc_body(value: &str) -> Option<Heredoc> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = cached(&RE, || {
        let s = JS_SPACE_CLASS;
        let name = r"[A-Za-z_][A-Za-z0-9_.-]*";
        format!(r#"^\$\({s}*cat{s}+<<(-?){s}*(?:'({name})'|"({name})"|({name}))[ \t]*\r?\n"#)
    });
    let caps = re.captures(value)?;
    let strip_tabs = !caps.get(1)?.as_str().is_empty();
    let expands = caps.get(4).is_some();
    let delimiter = caps.get(2).or(caps.get(3)).or(caps.get(4))?.as_str();
    let start = caps.get(0)?.end();
    let raw: Vec<&str> = value[start..].split('\n').collect();
    let lines: Vec<&str> = raw
        .iter()
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let read = |join_lines: bool| -> Option<(String, usize)> {
        let mut body: Vec<String> = Vec::new();
        let mut joined = String::new();
        let mut offset = start;
        for (index, line) in lines.iter().enumerate() {
            offset += raw[index].len() + 1;
            let mut text = joined.clone();
            if strip_tabs && joined.is_empty() {
                text.push_str(line.trim_start_matches('\t'));
            } else {
                text.push_str(line);
            }
            if join_lines && ends_with_odd_backslashes(&text) {
                text.pop();
                joined = text;
                continue;
            }
            joined.clear();
            if text == delimiter {
                return Some((body.join("\n"), offset.min(value.len())));
            }
            body.push(text);
        }
        None
    };
    let (body, end) = read(expands)?;
    let bash32_body = if expands {
        None
    } else {
        read(true).map(|(b, _)| b)
    };
    Some(Heredoc {
        body,
        expands,
        bash32_body,
        end,
    })
}

fn subject_of(message: &str) -> &str {
    trim_end(
        message
            .split('\n')
            .find(|line| !js_trim(line).is_empty())
            .unwrap_or(""),
    )
}

fn has_heredoc_expansion(body: &str) -> bool {
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();
        if ch == '\\' && next.is_some_and(|n| "$`\\\n".contains(n)) {
            i += 2;
            continue;
        }
        if ch == '`'
            || (ch == '$'
                && next.is_some_and(|n| {
                    n.is_ascii_alphanumeric() || n == '_' || "$@*#?!-({[".contains(n)
                }))
        {
            return true;
        }
        i += 1;
    }
    false
}

fn unescape_double_quoted(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&next) = chars.peek() {
                if "\n$`\"\\".contains(next) {
                    chars.next();
                    if next != '\n' {
                        out.push(next);
                    }
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
}

fn drop_line_continuations(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                if next != '\n' {
                    out.push(c);
                    out.push(next);
                }
                continue;
            }
        }
        out.push(c);
    }
    out
}

fn unescape_heredoc(body: &str) -> String {
    let mut out = String::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&next) = chars.peek() {
                if "$`\\".contains(next) {
                    chars.next();
                    out.push(next);
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
}

fn unverifiable(message: &str, suggestion: &'static str) -> MessageIssue {
    MessageIssue {
        kind: "unverifiable",
        message: message.to_string(),
        suggestion: Some(suggestion),
    }
}

fn read_heredoc_message(
    value: &str,
    heredoc: &Heredoc,
) -> Result<(String, Option<MessageIssue>), MessageIssue> {
    static AFTER: OnceLock<Regex> = OnceLock::new();
    if heredoc.expands && has_heredoc_expansion(&heredoc.body) {
        return Err(unverifiable(
            "Cannot validate a commit message with unquoted here-document expansions",
            "Quote the here-document delimiter to keep the message literal",
        ));
    }
    let after = cached(&AFTER, || {
        r#"^[ \t\r\n]*\)((?:\\(?s:.)|[^"\\])*)""#.to_string()
    })
    .captures(&value[heredoc.end..])
    .and_then(|c| c.get(1))
    .map(|m| m.as_str());
    let Some(after) = after.filter(|a| !has_heredoc_expansion(&drop_line_continuations(a))) else {
        return Err(unverifiable(
            "Cannot validate a commit message that adds commands or expansions to its here-document",
            "Write the whole message inside the here-document",
        ));
    };
    let tail = unescape_double_quoted(after);
    let with_tail = |body: &str| {
        if tail.is_empty() {
            body.to_string()
        } else {
            format!("{}{tail}", body.trim_end_matches('\n'))
        }
    };
    let body = if heredoc.expands {
        unescape_heredoc(&heredoc.body)
    } else {
        heredoc.body.clone()
    };
    let message = with_tail(&body);
    let note = heredoc
        .bash32_body
        .as_deref()
        .map(with_tail)
        .filter(|bash32| subject_of(bash32) != subject_of(&message))
        .map(|_| MessageIssue {
            kind: "shell-dependent",
            message: "Bash 3.2 joins a subject line that ends in a backslash with the next line, even with a quoted delimiter".to_string(),
            suggestion: Some("Do not end the subject line with a backslash"),
        });
    Ok((message, note))
}

fn conventional(subject: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached(&RE, || {
        format!(
            r"^(?:feat|fix|docs|style|refactor|test|chore|build|ci|perf|revert)(?:\({JS_DOT}+\))?!?:{}*{JS_DOT}+",
            JS_SPACE_CLASS
        )
    })
    .is_match(subject)
}

pub fn validate_commit_message(command: &str) -> Option<MessageValidation> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = cached(&RE, || {
        let s = JS_SPACE_CLASS;
        let inner = &s[1..s.len() - 1];
        format!(
            r#"(?:-m|--message)[={inner}]+(?:"((?:\\(?s:.)|[^"\\])*)"|'([^']*)'|([^"']+?){s}*$)"#
        )
    });
    let caps = re.captures(command)?;
    let whole = caps.get(0)?;
    let quote_at = whole.as_str().find('"').map_or(0, |i| i + 1);
    let value = &command[whole.start() + quote_at..];
    let double = caps.get(1).map(|m| m.as_str());
    let heredoc = double
        .filter(|d| d.starts_with("$("))
        .and_then(|_| heredoc_body(value));
    let from_heredoc = match heredoc.as_ref().map(|h| read_heredoc_message(value, h)) {
        Some(Err(issue)) => {
            return Some(MessageValidation {
                message: None,
                issues: vec![issue],
            })
        }
        Some(Ok(found)) => Some(found),
        None => None,
    };
    let (message, note) = match from_heredoc {
        Some((message, note)) => (message, note),
        None => (
            double
                .map(unescape_double_quoted)
                .or_else(|| caps.get(2).map(|m| m.as_str().to_string()))
                .or_else(|| caps.get(3).map(|m| m.as_str().to_string()))
                .unwrap_or_default(),
            None,
        ),
    };
    let subject = subject_of(&message);
    let mut issues: Vec<MessageIssue> = note.into_iter().collect();
    let is_conventional = conventional(subject);
    if !is_conventional {
        issues.push(MessageIssue {
            kind: "format",
            message: "Commit message does not follow conventional commit format".to_string(),
            suggestion: Some(
                "Use format: type(scope): description (e.g., \"feat(auth): add login flow\")",
            ),
        });
    }
    let length = utf16_len(subject);
    if length > 72 {
        issues.push(MessageIssue {
            kind: "length",
            message: format!("Commit message too long ({length} chars, max 72)"),
            suggestion: Some("Keep the first line under 72 characters"),
        });
    }
    if is_conventional {
        if let Some(after_colon) = subject.split(':').nth(1).filter(|a| !a.is_empty()) {
            if js_trim(after_colon)
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
            {
                issues.push(MessageIssue {
                    kind: "capitalization",
                    message: "Subject should start with lowercase after type".to_string(),
                    suggestion: Some("Use lowercase for the first letter of the subject"),
                });
            }
        }
    }
    if subject.ends_with('.') {
        issues.push(MessageIssue {
            kind: "punctuation",
            message: "Commit message should not end with a period".to_string(),
            suggestion: Some("Remove the trailing period"),
        });
    }
    Some(MessageValidation {
        message: Some(message),
        issues,
    })
}

fn path_env(env: &Env) -> String {
    env.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("path"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

fn executable_candidates(command: &str, platform: &str, env: &Env) -> Vec<String> {
    if platform != "win32" || Path::new(command).extension().is_some() {
        return vec![command.to_string()];
    }
    let path_ext = env
        .get("PATHEXT")
        .filter(|v| !v.is_empty())
        .map_or(".COM;.EXE;.BAT;.CMD", String::as_str);
    std::iter::once(command.to_string())
        .chain(
            path_ext
                .split(';')
                .filter(|e| !e.is_empty())
                .map(|e| format!("{command}{}", e.to_lowercase())),
        )
        .collect()
}

fn resolve_command(command: &str, cwd: &Path, env: &Env) -> Option<PathBuf> {
    let platform = node_platform();
    let path_like = command.contains(std::path::MAIN_SEPARATOR)
        || (platform == "win32" && command.contains(['\\', '/']));
    if path_like {
        return executable_candidates(command, platform, env)
            .into_iter()
            .map(|c| cwd.join(c))
            .find(|c| c.exists());
    }
    let delimiter = if platform == "win32" { ';' } else { ':' };
    for dir in path_env(env).split(delimiter).filter(|d| !d.is_empty()) {
        let joined = Path::new(dir).join(command).display().to_string();
        for candidate in executable_candidates(&joined, platform, env) {
            let full = cwd.join(candidate);
            if full.exists() {
                return Some(full);
            }
        }
    }
    None
}

pub fn get_linter_invocation(
    command: &str,
    args: &[String],
    platform: &str,
    env: &Env,
) -> Result<LinterInvocation, String> {
    let lower = command.to_lowercase();
    if platform == "win32" && (lower.ends_with(".cmd") || lower.ends_with(".bat")) {
        let mut environment: Env = env
            .iter()
            .filter(|(k, _)| !k.to_uppercase().starts_with(CMD_TOKEN_ENV_PREFIX))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let values: Vec<&str> = std::iter::once(command)
            .chain(args.iter().map(String::as_str))
            .collect();
        for (index, value) in values.iter().enumerate() {
            if value.contains(['"', '\0', '\r', '\n']) {
                return Err(format!(
                    "Unsafe character in Windows linter argument: {}",
                    quote(value)
                ));
            }
            environment.insert(format!("{CMD_TOKEN_ENV_PREFIX}{index}"), value.to_string());
        }
        let command_line = (0..values.len())
            .map(|i| format!("\"%{CMD_TOKEN_ENV_PREFIX}{i}%\""))
            .collect::<Vec<_>>()
            .join(" ");
        let shell = env
            .get("ComSpec")
            .filter(|v| !v.is_empty())
            .or(env.get("COMSPEC").filter(|v| !v.is_empty()))
            .cloned()
            .unwrap_or_else(|| "cmd.exe".to_string());
        return Ok(LinterInvocation {
            command: shell,
            args: ["/d", "/v:off", "/s", "/c"]
                .iter()
                .map(|s| s.to_string())
                .chain(std::iter::once(format!("\"{command_line}\"")))
                .collect(),
            env: Some(environment),
            timeout_ms: LINTER_TIMEOUT_MS,
            shell: false,
            windows_verbatim_arguments: true,
        });
    }
    Ok(LinterInvocation {
        command: command.to_string(),
        args: args.to_vec(),
        env: None,
        timeout_ms: LINTER_TIMEOUT_MS,
        shell: false,
        windows_verbatim_arguments: false,
    })
}

fn run_linter_command(command: &str, args: &[String], cwd: &Path, env: &Env) -> CommandRun {
    let invocation = match get_linter_invocation(command, args, node_platform(), env) {
        Ok(invocation) => invocation,
        Err(error) => {
            return CommandRun {
                error: Some(error),
                ..CommandRun::default()
            }
        }
    };
    let mut child = Command::new(&invocation.command);
    child
        .args(&invocation.args)
        .current_dir(cwd)
        .env_clear()
        .envs(invocation.env.as_ref().unwrap_or(env))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let outcome = run_command(
        child,
        &invocation.command,
        b"",
        Some(Duration::from_millis(invocation.timeout_ms)),
    );
    CommandRun {
        status: outcome.status,
        stdout: String::from_utf8_lossy(&outcome.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&outcome.stderr).into_owned(),
        error: outcome.error,
    }
}

fn command_output(result: &CommandRun) -> String {
    [&result.stdout, &result.stderr]
        .into_iter()
        .find(|s| !s.is_empty())
        .cloned()
        .or_else(|| result.error.clone())
        .unwrap_or_default()
}

pub fn golint_succeeded(result: &CommandRun) -> bool {
    result.status == Some(0) && result.error.is_none() && js_trim(&result.stdout).is_empty()
}

pub fn run_linter(files: &[String], cwd: &Path, env: &Env) -> LintResults {
    let platform = node_platform();
    let pick = |pred: &dyn Fn(&str) -> bool| -> Vec<String> {
        files.iter().filter(|f| pred(f.as_str())).cloned().collect()
    };
    let js_files = pick(&|f| {
        [".js", ".jsx", ".ts", ".tsx"]
            .iter()
            .any(|e| f.ends_with(e))
    });
    let py_files = pick(&|f| f.ends_with(".py"));
    let go_files = pick(&|f| f.ends_with(".go"));
    let mut results = LintResults::default();
    if !js_files.is_empty() {
        let bin = if platform == "win32" {
            "eslint.cmd"
        } else {
            "eslint"
        };
        let eslint = cwd.join("node_modules").join(".bin").join(bin);
        if eslint.exists() {
            let result = run_linter_command(&eslint.display().to_string(), &js_files, cwd, env);
            results.eslint = Some(LintOutcome {
                success: result.status == Some(0),
                output: command_output(&result),
            });
        }
    }
    if !py_files.is_empty() {
        if let Some(pylint) = resolve_command("pylint", cwd, env) {
            let args: Vec<String> = std::iter::once("--output-format=text".to_string())
                .chain(py_files)
                .collect();
            let result = run_linter_command(&pylint.display().to_string(), &args, cwd, env);
            results.pylint = Some(LintOutcome {
                success: result.status == Some(0),
                output: command_output(&result),
            });
        }
    }
    if !go_files.is_empty() {
        if let Some(golint) = resolve_command("golint", cwd, env) {
            let result = run_linter_command(&golint.display().to_string(), &go_files, cwd, env);
            results.golint = Some(LintOutcome {
                success: golint_succeeded(&result),
                output: command_output(&result),
            });
        }
    }
    results
}

enum Parsed {
    Text(String),
    Error(&'static str),
}

fn command_of(raw: &str) -> Result<Parsed, String> {
    if raw.is_empty() {
        return Err("Unexpected end of JSON input".to_string());
    }
    let input = crate::common::js::from_json_str::<Json>(raw).map_err(|e| e.to_string())?;
    if input == Json::Null {
        return Err("Cannot read properties of null (reading 'tool_input')".to_string());
    }
    let command = input.get("tool_input").and_then(|t| t.get("command"));
    Ok(match command {
        Some(Json::Str(s)) => Parsed::Text(s.clone()),
        Some(Json::Arr(items)) if items.iter().any(|i| i.as_str() == Some("git commit")) => {
            if items.iter().any(|i| i.as_str() == Some("--amend")) {
                Parsed::Text(String::new())
            } else {
                Parsed::Error("command.match is not a function")
            }
        }
        Some(Json::Arr(_)) => Parsed::Text(String::new()),
        Some(value) if value.truthy() => Parsed::Error("command.includes is not a function"),
        _ => Parsed::Text(String::new()),
    })
}

fn check(command: &str, cwd: &Path, env: &Env, log: &mut String) -> i32 {
    let mut say = |text: &str| {
        log.push_str(text);
        log.push('\n');
    };
    if !command.contains("git commit") || command.contains("--amend") {
        return 0;
    }
    let staged = staged_files(cwd, env);
    if staged.is_empty() {
        say("[Hook] No staged files found. Use \"git add\" to stage files first.");
        return 0;
    }
    say(&format!(
        "[Hook] Checking {} staged file(s)...",
        staged.len()
    ));
    let to_check: Vec<String> = staged
        .into_iter()
        .filter(|f| should_check_file(f))
        .collect();
    let (mut total, mut errors, mut warnings, mut infos) = (0, 0, 0, 0);
    for file in &to_check {
        let issues = find_file_issues_in(file, cwd, env);
        if issues.is_empty() {
            continue;
        }
        say(&format!("\n[FILE] {file}"));
        for issue in issues {
            let label = match issue.severity {
                "error" => "ERROR",
                "warning" => "WARNING",
                _ => "INFO",
            };
            say(&format!("  {label} Line {}: {}", issue.line, issue.message));
            total += 1;
            match issue.severity {
                "error" => errors += 1,
                "warning" => warnings += 1,
                _ => infos += 1,
            }
        }
    }
    if let Some(validation) = validate_commit_message(command).filter(|v| !v.issues.is_empty()) {
        say("\nCommit Message Issues:");
        for issue in validation.issues {
            say(&format!("  WARNING {}", issue.message));
            if let Some(tip) = issue.suggestion {
                say(&format!("     TIP {tip}"));
            }
            total += 1;
            warnings += 1;
        }
    }
    let lint = run_linter(&to_check, cwd, env);
    for (title, outcome) in [
        ("ESLint", &lint.eslint),
        ("Pylint", &lint.pylint),
        ("golint", &lint.golint),
    ] {
        if let Some(outcome) = outcome.as_ref().filter(|o| !o.success) {
            say(&format!("\n{title} Issues:"));
            say(&outcome.output);
            total += 1;
            errors += 1;
        }
    }
    if total == 0 {
        say("\n[Hook] PASS: All checks passed!");
        return 0;
    }
    say(&format!(
        "\nSummary: {total} issue(s) found ({errors} error(s), {warnings} warning(s), {infos} info)"
    ));
    if errors > 0 {
        say("\n[Hook] ERROR: Commit blocked due to critical issues. Fix them before committing.");
        return 2;
    }
    say("\n[Hook] WARNING: Warnings found. Consider fixing them, but commit is allowed.");
    say("[Hook] To bypass these checks, use: git commit --no-verify");
    0
}

pub fn evaluate_in(raw: &str, env: &Env, cwd: &Path) -> Evaluation {
    let mut stderr = String::new();
    let exit_code = match command_of(raw) {
        Ok(Parsed::Text(command)) => check(&command, cwd, env, &mut stderr),
        Ok(Parsed::Error(message)) => {
            stderr.push_str(&format!("[Hook] Error: {message}\n"));
            0
        }
        Err(message) => {
            stderr.push_str(&format!("[Hook] Error: {message}\n"));
            0
        }
    };
    Evaluation {
        output: raw.to_string(),
        exit_code,
        stderr,
    }
}

pub fn evaluate(raw: &str, env: &Env) -> Evaluation {
    evaluate_in(raw, env, &root::cwd())
}

pub fn run_in(raw: &str, env: &Env, cwd: &Path) -> HookResult {
    let result = evaluate_in(raw, env, cwd);
    write_stderr(&result.stderr);
    HookResult::Object {
        stdout: Some(result.output),
        stderr: None,
        exit_code: Some(result.exit_code),
        additional_context: None,
    }
}

pub fn run(raw: &str, env: &Env) -> HookResult {
    run_in(raw, env, &root::cwd())
}
