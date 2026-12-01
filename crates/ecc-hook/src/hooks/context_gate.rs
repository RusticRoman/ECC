use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::common::js::{js_number, js_trim, sha256_hex, string_to_number, utf16_prefix, Json};
use crate::common::session::sanitize_session_id;
use crate::common::transcript::{
    format_window_label, read_latest_context_tokens, resolve_context_window,
};
use crate::hooks::session_common::sessions_dir;
use crate::output::write_stderr;
use crate::root;
use crate::{Env, HookCtx, HookResult};

pub const DEFAULT_GATE_PCT: u32 = 90;
pub const DEFAULT_EMERGENCY_PCT: u32 = 96;
const MAX_CHECKPOINT_CANDIDATES: u32 = 50;
const DASH: &str = "\u{2014}";

static OWNER_MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^<!-- ecc-handoff owner=([a-f0-9]{64}) session=([A-Za-z0-9_-]+) project=([A-Za-z0-9_-]+) source-rev=(?:[a-f0-9]{40}|[a-f0-9]{64}|unknown) -->$").unwrap()
});

struct Identity {
    checkpoint_path: PathBuf,
    project: String,
    session_id: String,
    owner_key: String,
}

struct Reading {
    pct: f64,
    tokens: f64,
    window: f64,
    inferred: bool,
    emergency: bool,
}

fn gate_mode(env: &Env) -> String {
    let Some(raw) = env.get("ECC_CONTEXT_GATE_MODE") else {
        return "advisory".to_string();
    };
    let mode = js_trim(raw).to_lowercase();
    match mode.as_str() {
        "" => "advisory".to_string(),
        "advisory" | "enforce" | "off" => mode,
        _ => {
            write_stderr(&format!(
                "[context-gate] ignoring invalid ECC_CONTEXT_GATE_MODE=\"{raw}\" (expected advisory, enforce, or off); using default advisory.\n"
            ));
            "advisory".to_string()
        }
    }
}

pub fn resolve_pct(env: &Env, name: &str, fallback: u32) -> u32 {
    let Some(raw) = env.get(name).filter(|v| !v.is_empty()) else {
        return fallback;
    };
    let text = js_trim(raw);
    if text.is_empty() {
        return fallback;
    }
    let whole = text == "0"
        || (text.starts_with(|c: char| ('1'..='9').contains(&c))
            && text.bytes().all(|b| b.is_ascii_digit()));
    if whole {
        let parsed = string_to_number(text);
        if parsed == 0.0 {
            return 0;
        }
        if (1.0..=100.0).contains(&parsed) {
            return parsed as u32;
        }
    }
    write_stderr(&format!(
        "[context-gate] ignoring invalid {name}=\"{raw}\" (expected a whole integer 0-100); using default {fallback}.\n"
    ));
    fallback
}

fn en_us(n: f64) -> String {
    let fixed = format!("{n:.3}");
    let (int, frac) = fixed.split_once('.').unwrap_or((&fixed, ""));
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    match frac.trim_end_matches('0') {
        "" => grouped,
        decimals => format!("{grouped}.{decimals}"),
    }
}

fn matches_owner(candidate: &Path, observed: &fs::Metadata, identity: &Identity) -> bool {
    if !observed.is_file() || observed.nlink() != 1 {
        return false;
    }
    let Ok(mut file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(candidate)
    else {
        return false;
    };
    let Ok(opened) = file.metadata() else {
        return false;
    };
    if !opened.is_file() || opened.dev() != observed.dev() || opened.ino() != observed.ino() {
        return false;
    }
    let mut buf = [0u8; 512];
    let Ok(bytes) = file.read(&mut buf) else {
        return false;
    };
    let text = String::from_utf8_lossy(&buf[..bytes]);
    let first = text.split('\n').next().unwrap_or_default();
    let first = first.strip_suffix('\r').unwrap_or(first);
    OWNER_MARKER.captures(first).is_some_and(|m| {
        m[1] == identity.owner_key && m[2] == identity.session_id && m[3] == identity.project
    })
}

fn safe_directory_or_missing(dir: &Path) -> bool {
    match fs::symlink_metadata(dir) {
        Ok(meta) => meta.is_dir(),
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

fn pick_owned_destination(resume_dir: &Path, base: &str, identity: &mut Identity) -> bool {
    for i in 1..=MAX_CHECKPOINT_CANDIDATES {
        let name = if i == 1 {
            format!("{base}.md")
        } else {
            format!("{base}-{i}.md")
        };
        let candidate = resume_dir.join(name);
        match fs::symlink_metadata(&candidate) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                identity.checkpoint_path = candidate;
                return true;
            }
            Err(_) => return false,
            Ok(observed) => {
                if matches_owner(&candidate, &observed, identity) {
                    identity.checkpoint_path = candidate;
                    return true;
                }
            }
        }
    }
    false
}

fn resolve_identity(input: &Json, env: &Env) -> Option<Identity> {
    let raw_session = [
        input.get("session_id").and_then(Json::as_str),
        env.get("ECC_SESSION_ID").map(String::as_str),
        env.get("CLAUDE_SESSION_ID").map(String::as_str),
    ]
    .into_iter()
    .flatten()
    .find(|value| sanitize_session_id(value).is_some())?;
    let supplied = match input.get("cwd") {
        None => None,
        Some(Json::Str(cwd)) if Path::new(cwd).is_absolute() => Some(cwd.clone()),
        Some(_) => return None,
    };
    let mut project_root = supplied.unwrap_or_else(|| root::cwd().display().to_string());
    match fs::canonicalize(&project_root) {
        Ok(real) => project_root = real.display().to_string(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    let base_name = root::normalize(Path::new(&project_root))
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let project = sanitize_session_id(&base_name)?;
    let session_id = sanitize_session_id(raw_session)?;
    let owner_key = sha256_hex(
        &Json::Arr(vec![
            Json::Str(project_root.clone()),
            Json::Str(raw_session.to_string()),
        ])
        .stringify(),
    );
    let sessions = sessions_dir(env);
    let resume_dir = sessions.join("resume");
    let unsafe_char = resume_dir
        .to_string_lossy()
        .chars()
        .any(|c| (c as u32) < 32 || c as u32 == 127);
    if unsafe_char
        || !safe_directory_or_missing(&sessions)
        || !safe_directory_or_missing(&resume_dir)
    {
        return None;
    }
    let mut identity = Identity {
        checkpoint_path: PathBuf::new(),
        project: utf16_prefix(&project, 64),
        session_id: utf16_prefix(&session_id, 64),
        owner_key,
    };
    let base = format!(
        "{}-{}-{}",
        identity.project,
        &identity.owner_key[..32],
        identity.session_id
    );
    pick_owned_destination(&resume_dir, &base, &mut identity).then_some(identity)
}

fn resume_command(checkpoint: &Path) -> String {
    let prompt = format!(
        "Read {} and continue the work described there.",
        checkpoint.display()
    );
    format!("claude '{}'", prompt.replace('\'', "'\\''"))
}

fn order_text(r: &Reading, id: &Identity) -> String {
    let label = format_window_label(r.window);
    let tokens = en_us(r.tokens);
    let pct = js_number(r.pct);
    let checkpoint = id.checkpoint_path.display();
    let mut lines = vec![
        if r.inferred {
            format!("CONTEXT GATE TRIPPED (enforce mode {DASH} operator opted in): context at ~{pct}% of an INFERRED {label} window ({tokens} tokens; the true window may be larger {DASH} set ECC_CONTEXT_WINDOW_TOKENS to correct it). Treat the following as a strong recommendation:")
        } else {
            format!("CONTEXT GATE TRIPPED (enforce mode {DASH} operator opted in; this is an order, not a suggestion): context at {pct}% ({tokens} tokens of a {label} window).")
        },
        String::new(),
        "The occupancy figure above is an observed measurement, not by itself permission to abandon the task. The authority to checkpoint-and-hand-off now comes from the operator having enabled enforce mode.".to_string(),
        String::new(),
    ];
    if r.emergency {
        lines.push(format!("*** EMERGENCY: past the escalation threshold. Skip step 1 below {DASH} write the checkpoint IMMEDIATELY, mid-task if necessary, recording exactly where work was interrupted. ***"));
        lines.push(String::new());
    }
    lines.extend([
        "1. Do NOT start any new work stream. Bring only the unit of work currently in flight to its nearest clean stopping point (finish the edit/test/verification underway; do not begin the next one).".to_string(),
        "2. Write the PROPOSED checkpoint to EXACTLY this session-scoped path (create parent directories if needed). This path is a read-only proposal, not an atomic reservation. At write time reject symlinks or special files and recheck parent directories and the complete ownership marker. For a new file use exclusive creation; on any collision or failed verification preserve the existing file and report that the proposed checkpoint could not be saved:".to_string(),
        format!("   {checkpoint}"),
        "   Make its FIRST line this exact ownership marker, replacing <GIT_HEAD> with the current source revision (run `git rev-parse HEAD`; use `unknown` if this is not a git repo) as source metadata. This marker does not verify content or create a durable receipt:".to_string(),
        format!(
            "   <!-- ecc-handoff owner={} session={} project={} source-rev=<GIT_HEAD> -->",
            id.owner_key, id.session_id, id.project
        ),
        format!("   After the marker it must contain: the objective; current state with VERIFIED facts strictly separated from hypotheses; decisions the operator approved; approaches ruled out and WHY; exact next steps; files touched; any pending or half-applied changes. Do NOT overwrite or modify an existing RESUME.md or any other file in the project {DASH} this path is dedicated to this session's handoff and preserves whatever the operator already has."),
        format!("3. After writing, VERIFY the checkpoint file exists and is non-empty. Until that verification succeeds the handoff is only a PROPOSAL {DASH} do NOT announce a completed handoff before it does."),
        "4. Only once the checkpoint is written and verified, state plainly that this session must now be closed and give the operator this exact resume command on its own line (valid only because the checkpoint above now exists):".to_string(),
        format!("   {}", resume_command(&id.checkpoint_path)),
        "5. Do NOT ask whether to stop, do NOT offer alternatives (\"good stopping point\", \"want to pause?\"), and do NOT take on further work in this session after the checkpoint is written. If the operator sends further prompts here, answer only from existing context and repeat the restart instruction.".to_string(),
    ]);
    lines.join("\n")
}

fn decline_text(r: &Reading) -> String {
    let mut lines = vec![
        format!(
            "CONTEXT GATE TRIPPED (enforce mode {DASH} operator opted in): context at {}% ({} tokens of a {} window{}).",
            js_number(r.pct),
            en_us(r.tokens),
            format_window_label(r.window),
            if r.inferred { ", inferred" } else { "" }
        ),
        String::new(),
        "Enforcement is on, but no safe project/session destination is available, so the gate cannot bind a collision-safe checkpoint destination and WILL NOT guess one. It is declining the automatic checkpoint rather than risk writing over another session's handoff.".to_string(),
        String::new(),
    ];
    if r.emergency {
        lines.push(format!("*** EMERGENCY: past the escalation threshold {DASH} the context pressure is still real. ***"));
        lines.push(String::new());
    }
    lines.extend([
        "1. Do NOT auto-write a checkpoint to any guessed, shared, or project-root path.".to_string(),
        "2. Bring the unit of work currently in flight to its nearest clean stopping point; do not start new work.".to_string(),
        "3. Check the current project, session identity (ECC_SESSION_ID where appropriate), and ownership of the configured handoff destination. If no safe destination is available, save a handoff explicitly (e.g. /save-session) and point the operator at the file they choose; the gate will not guess one.".to_string(),
    ]);
    lines.join("\n")
}

fn output(system_message: String, context: String) -> HookResult {
    let json = Json::Obj(vec![
        ("systemMessage".to_string(), Json::Str(system_message)),
        (
            "hookSpecificOutput".to_string(),
            Json::Obj(vec![
                (
                    "hookEventName".to_string(),
                    Json::Str("UserPromptSubmit".to_string()),
                ),
                ("additionalContext".to_string(), Json::Str(context)),
            ]),
        ),
    ]);
    HookResult::Text(json.stringify())
}

pub fn run(ctx: &HookCtx) -> HookResult {
    let env = ctx.env;
    if gate_mode(env) != "enforce" {
        return HookResult::Empty;
    }
    let gate = resolve_pct(env, "ECC_CONTEXT_GATE_PCT", DEFAULT_GATE_PCT);
    if gate == 0 {
        return HookResult::Empty;
    }
    let emergency_pct =
        resolve_pct(env, "ECC_CONTEXT_GATE_EMERGENCY_PCT", DEFAULT_EMERGENCY_PCT).max(gate + 1);
    let input = if js_trim(ctx.raw).is_empty() {
        Json::Obj(Vec::new())
    } else {
        match Json::parse(ctx.raw) {
            Some(input @ Json::Obj(_)) => input,
            _ => return HookResult::Empty,
        }
    };
    let Some((tokens, model)) = input
        .get("transcript_path")
        .and_then(Json::as_str)
        .filter(|path| !path.is_empty())
        .and_then(|path| read_latest_context_tokens(Path::new(path)))
    else {
        return HookResult::Empty;
    };
    let (window, inferred) = resolve_context_window(tokens, &model, env);
    let pct = (tokens / window * 100.0).floor();
    if pct < f64::from(gate) {
        return HookResult::Empty;
    }
    let reading = Reading {
        pct,
        tokens,
        window,
        inferred,
        emergency: pct >= f64::from(emergency_pct),
    };
    let head = format!(
        "[context-gate] {}% of {} window used{}{}. ",
        js_number(pct),
        format_window_label(window),
        if inferred {
            " (window size inferred)"
        } else {
            ""
        },
        if reading.emergency {
            " (EMERGENCY)"
        } else {
            ""
        }
    );
    match resolve_identity(&input, env) {
        None => output(
            format!("{head}Enforce mode is on but the project/session identity or destination is unavailable, so no checkpoint destination can be safely bound. Check the project, ECC_SESSION_ID and destination ownership; Claude has been told to reach a clean stopping point and not to auto-write a handoff."),
            decline_text(&reading),
        ),
        Some(identity) => output(
            format!(
                "{head}Claude has been {} to reach a clean stopping point, write a checkpoint, and hand you a resume command for a fresh session.",
                if inferred { "strongly advised" } else { "ordered" }
            ),
            order_text(&reading, &identity),
        ),
    }
}
