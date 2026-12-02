use crate::common::js::{is_js_space, js_trim, utf16_prefix, Json};
use crate::gateguard::search_evidence::{ClosestMiss, Credit};
use crate::gateguard::state::DirGate;
use crate::gateguard::target_class::{condensed_hint_for, question_ids_for, question_text};

pub const EDIT_WRITE_HOOK_ID: &str = "pre:edit-write:gateguard-fact-force";
pub const BASH_HOOK_ID: &str = "pre:bash:gateguard-fact-force";
pub const POWERSHELL_HOOK_ID: &str = "pre:powershell:gateguard-fact-force";
pub const EDIT_WRITE_NARROW_RECOVERY_HINT: &str = "Narrow recovery: add a matching path glob to `GATEGUARD_EXEMPT_GLOBS` to skip first-touch Edit/Write checks without disabling destructive Bash checks.";
pub const ROUTINE_BASH_NARROW_RECOVERY_HINT: &str = "Narrow recovery: set `GATEGUARD_BASH_ROUTINE_DISABLED=1`; destructive Bash checks remain active.";
pub const ROUTINE_POWERSHELL_NARROW_RECOVERY_HINT: &str = "Narrow recovery: set `GATEGUARD_BASH_ROUTINE_DISABLED=1`; destructive Bash and PowerShell checks remain active.";
pub const STATE_WARNING: &str = "[Fact-Forcing Gate] GateGuard state could not be persisted; allowing this operation to avoid a permanent retry loop. Check GATEGUARD_STATE_DIR or filesystem permissions.";
const SENSITIVE_TARGET_NOTE: &str =
    "Sensitive target: prior-search credit, sibling collapse, and the denial cap do not apply.";
const HARD_LINKED_TARGET_NOTE: &str =
    "Hard-linked target: prior-search credit, sibling collapse, and the denial cap do not apply.";
const RETRY_LINE: &str = "Present the facts, then retry the same operation.";
const SANITIZED_PATH_MAX_LENGTH: usize = 500;
const CREDIT_DETAIL_MAX_CHARS: usize = 80;
const MISS_DETAIL_MAX_CHARS: usize = 60;

fn in_range(code: u32, lo: u32, hi: u32) -> bool {
    (lo..=hi).contains(&code)
}

fn is_unsafe_path_code_point(code: u32) -> bool {
    code <= 0x1f
        || code == 0x7f
        || in_range(code, 0x80, 0x9f)
        || in_range(code, 0x200e, 0x200f)
        || in_range(code, 0x202a, 0x202e)
        || in_range(code, 0x2066, 0x2069)
        || code == 0x2028
        || code == 0x2029
        || in_range(code, 0x200b, 0x200d)
        || code == 0x2060
        || code == 0xfeff
        || code == 0xad
        || in_range(code, 0xfe00, 0xfe0f)
        || in_range(code, 0xe0100, 0xe01ef)
        || in_range(code, 0xe0000, 0xe007f)
        || code == 0x180e
        || code == 0x115f
        || code == 0x1160
        || code == 0x3164
        || in_range(code, 0x2061, 0x2064)
}

pub fn sanitize_path(file_path: &str) -> String {
    let replaced: String = file_path
        .chars()
        .map(|c| {
            if is_unsafe_path_code_point(c as u32) {
                ' '
            } else {
                c
            }
        })
        .collect();
    utf16_prefix(js_trim(&replaced), SANITIZED_PATH_MAX_LENGTH)
}

fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if is_js_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

pub fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        format!("{}...", text.chars().take(max - 3).collect::<String>())
    } else {
        text.to_string()
    }
}

fn batch_sibling_warning(safe: &str, locked: bool) -> String {
    if locked {
        return format!(
            "Other edits to {safe} from this batch are denied too. Earlier edits may already have been applied. Re-read the file and resend every denied edit with the retry."
        );
    }
    format!(
        "If this call was sent in a parallel batch, other edits to {safe} from that batch may already have been applied. Re-read the file before building on them."
    )
}

pub fn same_batch_gate_msg(file_path: &str) -> String {
    let safe = sanitize_path(file_path);
    format!(
        "[Fact-Forcing Gate] An earlier edit to {safe} in this same batch was denied at first touch, so this one is denied too. Earlier edits may already have been applied. Re-read the file, present the facts that denial asked for, then resend every denied edit to this file from this batch."
    )
}

pub struct DenialText<'a> {
    pub is_write: bool,
    pub cls: &'a str,
    pub profile: Option<&'a Json>,
    pub options: &'a Json,
    pub locked: bool,
}

pub fn questions(t: &DenialText) -> Vec<&'static str> {
    question_ids_for(t.cls, t.is_write, t.profile, Some(t.options))
}

pub fn first_touch_gate_msg(file_path: &str, t: &DenialText) -> String {
    let safe = sanitize_path(file_path);
    let action = if t.is_write { "creating" } else { "editing" };
    let mut lines = vec![
        "[Fact-Forcing Gate]".to_string(),
        String::new(),
        format!("Before {action} {safe}, present these facts:"),
        String::new(),
    ];
    for (index, id) in questions(t).iter().enumerate() {
        lines.push(format!("{}. {}", index + 1, question_text(id)));
    }
    lines.push(String::new());
    lines.push(batch_sibling_warning(&safe, t.locked));
    lines.push(String::new());
    lines.push(RETRY_LINE.to_string());
    lines.join("\n")
}

pub fn condensed_gate_msg(
    file_path: &str,
    ordinal: u64,
    t: &DenialText,
    target_note: &str,
    miss_note: &str,
    recovery_hints: bool,
) -> String {
    let safe = sanitize_path(file_path);
    let action = if t.is_write { "creation" } else { "edit" };
    let hint = condensed_hint_for(t.cls, t.is_write, t.profile, Some(t.options));
    let mut out = format!(
        "[Fact-Forcing Gate] (denial #{ordinal} this session) First {action} of {safe}: {hint} {} ",
        batch_sibling_warning(&safe, t.locked)
    );
    for note in [miss_note, target_note] {
        if !note.is_empty() {
            out.push_str(note);
            out.push(' ');
        }
    }
    if recovery_hints {
        out.push_str("(Use GATEGUARD_EXEMPT_GLOBS for path-scoped exemptions; GATEGUARD_FACT_FORCE_MAX_DENIALS caps denials per session; ECC_GATEGUARD=off disables this gate.)");
    }
    out
}

pub fn with_note_before_retry(message: &str, note: &str) -> String {
    if note.is_empty() {
        return message.to_string();
    }
    match message.rfind(RETRY_LINE) {
        None => format!("{message}\n\n{note}"),
        Some(at) => format!("{}{note}\n\n{}", &message[..at], &message[at..]),
    }
}

pub fn restricted_target_note(sensitive: bool, linked: bool) -> &'static str {
    if sensitive {
        SENSITIVE_TARGET_NOTE
    } else if linked {
        HARD_LINKED_TARGET_NOTE
    } else {
        ""
    }
}

pub fn destructive_bash_msg() -> String {
    [
        "[Fact-Forcing Gate]",
        "",
        "Destructive command detected. Before running, present:",
        "",
        "1. List all files/data this command will modify or delete",
        "2. Write a one-line rollback procedure",
        "3. Quote the user's current instruction verbatim",
        "",
        RETRY_LINE,
    ]
    .join("\n")
}

pub fn routine_shell_msg(tool_name: &str) -> String {
    let shell = if tool_name == "PowerShell" {
        "PowerShell"
    } else {
        "Bash"
    };
    [
        "[Fact-Forcing Gate]".to_string(),
        String::new(),
        format!("Before the first {shell} command this session, present these facts:"),
        String::new(),
        "1. The current user request in one sentence".to_string(),
        "2. What this specific command verifies or produces".to_string(),
        String::new(),
        RETRY_LINE.to_string(),
    ]
    .join("\n")
}

pub fn with_recovery_hint(message: &str, hook_ids: &[&str], narrow: &str) -> String {
    let targets = hook_ids
        .iter()
        .map(|id| format!("`{id}`"))
        .collect::<Vec<_>>()
        .join(" or ");
    let mut lines = vec![message.to_string(), String::new()];
    if !narrow.is_empty() {
        lines.push(narrow.to_string());
        lines.push(String::new());
    }
    lines.push(format!(
        "Recovery: if GateGuard is blocking setup or repair work, run this session with `ECC_GATEGUARD=off` or add {targets} to `ECC_DISABLED_HOOKS`."
    ));
    lines.join("\n")
}

pub fn credit_note(credit: &Credit, file_path: &str) -> String {
    let detail = truncate_chars(
        &collapse_spaces(&sanitize_path(&credit.detail)),
        CREDIT_DETAIL_MAX_CHARS,
    );
    let plural = if credit.calls_ago == 1 { "" } else { "s" };
    format!(
        "[Fact-Forcing Gate] Prior search seen in this turn ({} {detail}, {} tool call{plural} ago); first-touch check satisfied for {}.",
        credit.name,
        credit.calls_ago,
        sanitize_path(file_path)
    )
}

fn miss_reason_text(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "same-batch" => {
            "it was sent in the same batch as this call, so its result was not seen yet"
        }
        "lookup" => "it only looked this file up by its own name, so it found nothing that uses it",
        "excluded" => "its filters exclude this file",
        "out-of-scope" => "its search path does not contain this file",
        "stdin-only" => "it searched piped input, not the tree",
        "not-a-search" => "only Glob, Grep, LS and shell search commands count",
        "generic-stem" => "this file name is too generic to match a search",
        _ => return None,
    })
}

pub fn closest_miss_note(miss: Option<&ClosestMiss>) -> String {
    let Some((miss, text)) = miss.and_then(|m| miss_reason_text(m.reason).map(|t| (m, t))) else {
        return String::new();
    };
    let detail = truncate_chars(
        js_trim(&collapse_spaces(&sanitize_path(&miss.detail))),
        MISS_DETAIL_MAX_CHARS,
    );
    format!(
        "Closest search this turn did not count ({} {detail}): {text}.",
        sanitize_path(&miss.name)
    )
}

pub fn trivial_note(file_path: &str) -> String {
    format!(
        "[Fact-Forcing Gate] Comment or whitespace-only change to {}; no first-touch check needed. The next change to this file that alters code is still checked.",
        sanitize_path(file_path)
    )
}

pub fn sibling_note(gate: &DirGate) -> String {
    format!(
        "[Fact-Forcing Gate] Sibling of {} (gated earlier at denial #{} this session); proceeding without a repeat denial.",
        sanitize_path(&gate.first),
        gate.ordinal
    )
}
