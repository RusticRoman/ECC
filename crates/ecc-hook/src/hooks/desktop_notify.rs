use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use crate::node_fallback::{run_command, NodeOutcome};
use crate::output::write_stderr_line;
use crate::{Env, HookCtx, HookResult};

const TITLE: &str = "Claude Code";
const MAX_BODY_LENGTH: usize = 100;
const MAX_TTY_LOOKUP_DEPTH: usize = 30;
const PS_TIMEOUT: Duration = Duration::from_millis(2000);

fn exit_text(outcome: &NodeOutcome) -> String {
    let status = outcome.status.map(|s| s.to_string());
    format!("exit {}", status.as_deref().unwrap_or("null"))
}

fn run_quiet(program: &str, args: &[&str], timeout: Duration, capture: bool) -> NodeOutcome {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(if capture {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(if capture {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    run_command(command, program, b"", Some(timeout))
}

fn find_powershell() -> Option<&'static str> {
    [
        "pwsh.exe",
        "powershell.exe",
        "/mnt/c/Program Files/PowerShell/7/pwsh.exe",
        "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe",
    ]
    .into_iter()
    .find(|path| {
        run_quiet(
            path,
            &["-Command", "exit 0"],
            Duration::from_millis(3000),
            false,
        )
        .status
            == Some(0)
    })
}

pub fn quote_powershell_string(value: &str) -> String {
    let mut quoted = String::from("'");
    for c in value.chars() {
        quoted.push(c);
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            quoted.push(c);
        }
    }
    quoted.push('\'');
    quoted
}

fn notify_windows(pwsh: &str, title: &str, body: &str) -> Result<(), String> {
    let command = format!(
        "Import-Module BurntToast; New-BurntToastNotification -Text {}, {}",
        quote_powershell_string(title),
        quote_powershell_string(body)
    );
    let outcome = run_quiet(
        pwsh,
        &["-Command", &command],
        Duration::from_millis(5000),
        true,
    );
    if outcome.status == Some(0) {
        return Ok(());
    }
    let message = outcome
        .error
        .clone()
        .unwrap_or_else(|| String::from_utf8_lossy(&outcome.stderr).into_owned());
    if message.is_empty() {
        return Err(exit_text(&outcome));
    }
    Err(message)
}

fn utf16_prefix(text: &str, units: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        if used + c.len_utf16() > units {
            break;
        }
        used += c.len_utf16();
        out.push(c);
    }
    out
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{FEFF}')
}

pub fn extract_summary(message: Option<&Value>) -> String {
    let Some(Value::String(message)) = message else {
        return "Done".to_string();
    };
    let Some(first) = message.split('\n').map(js_trim).find(|l| !l.is_empty()) else {
        return "Done".to_string();
    };
    if first.encode_utf16().count() > MAX_BODY_LENGTH {
        format!("{}...", utf16_prefix(first, MAX_BODY_LENGTH))
    } else {
        first.to_string()
    }
}

fn find_terminal_tty() -> Option<String> {
    let mut pid = std::process::id();
    for _ in 0..MAX_TTY_LOOKUP_DEPTH {
        let pid_text = pid.to_string();
        let outcome = run_quiet(
            "ps",
            &["-o", "ppid=,tty=", "-p", &pid_text],
            PS_TIMEOUT,
            true,
        );
        if outcome.status != Some(0) {
            return None;
        }
        let text = String::from_utf8_lossy(&outcome.stdout);
        let mut parts = text.split_whitespace();
        let (Some(ppid), Some(tty), None) = (parts.next(), parts.next(), parts.next()) else {
            return None;
        };
        if !ppid.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if !tty.starts_with('?') {
            let name = if tty.starts_with("tty") {
                tty.to_string()
            } else {
                format!("tty{tty}")
            };
            return Some(format!("/dev/{name}"));
        }
        let ppid: u32 = ppid.parse().ok()?;
        if ppid <= 1 {
            return None;
        }
        pid = ppid;
    }
    None
}

fn under_multiplexer(env: &Env) -> bool {
    if env.get("TMUX").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    let term = env.get("TERM").map(String::as_str).unwrap_or("");
    term.starts_with("screen") || term.starts_with("tmux")
}

fn notify_macos(title: &str, body: &str, env: &Env) {
    let program = env.get("TERM_PROGRAM").map(String::as_str);
    let osc9 = matches!(program, Some("iTerm.app" | "ghostty"));
    if osc9 && !under_multiplexer(env) {
        if let Some(tty) = find_terminal_tty() {
            let message: String = format!("{title}: {body}")
                .chars()
                .map(|c| {
                    if (c as u32) < 0x20 || c == '\u{7f}' {
                        ' '
                    } else {
                        c
                    }
                })
                .collect();
            match std::fs::write(&tty, format!("\u{1b}]9;{message}\u{7}")) {
                Ok(()) => return,
                Err(error) => write_stderr_line(&format!(
                    "[DesktopNotify] iTerm escape failed, falling back to osascript: {error}"
                )),
            }
        }
    }
    let clean = |s: &str| s.replace('\\', "").replace('"', "\u{201C}");
    let script = format!(
        "display notification \"{}\" with title \"{}\"",
        clean(body),
        clean(title)
    );
    let outcome = run_quiet(
        "osascript",
        &["-e", &script],
        Duration::from_millis(5000),
        false,
    );
    if outcome.error.is_some() || outcome.status != Some(0) {
        let reason = outcome.error.clone().unwrap_or_else(|| exit_text(&outcome));
        write_stderr_line(&format!("[DesktopNotify] osascript failed: {reason}"));
    }
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let input = if js_trim(ctx.raw).is_empty() {
        Value::Object(Default::default())
    } else {
        match serde_json::from_str::<Value>(ctx.raw) {
            Ok(value) => value,
            Err(error) => {
                write_stderr_line(&format!("[DesktopNotify] Error: {error}"));
                return HookResult::Text(ctx.raw.to_string());
            }
        }
    };
    if input.is_null() {
        write_stderr_line(
            "[DesktopNotify] Error: Cannot read properties of null (reading 'last_assistant_message')",
        );
        return HookResult::Text(ctx.raw.to_string());
    }
    let summary = extract_summary(input.get("last_assistant_message"));
    if cfg!(target_os = "macos") {
        notify_macos(TITLE, &summary, ctx.env);
    } else if crate::root::is_wsl() {
        match find_powershell() {
            Some(ps) => match notify_windows(ps, TITLE, &summary) {
                Ok(()) => {}
                Err(reason) if reason.to_lowercase().contains("burnttoast") => {
                    write_stderr_line(
                        "[DesktopNotify] Tip: Install BurntToast module to enable notifications",
                    );
                }
                Err(reason) => {
                    write_stderr_line(&format!("[DesktopNotify] Notification failed: {reason}"))
                }
            },
            None => write_stderr_line(
                "[DesktopNotify] Tip: Install BurntToast module in PowerShell for notifications",
            ),
        }
    }
    HookResult::Text(ctx.raw.to_string())
}
