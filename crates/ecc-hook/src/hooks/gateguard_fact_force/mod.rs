pub mod destructive;
pub mod exempt;
pub mod messages;
pub mod store;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::io::Read;

use serde_json::{json, Value};

use crate::common::js::{js_parse_int, js_trim, sha256_hex, Json};
use crate::common::time::now_ms;
use crate::dispatch::showing_recovery_hints;
use crate::gateguard::change_profile::{profile_change, ChangeProfile};
use crate::gateguard::metrics::{append_metrics, metrics_event, MetricsInput};
use crate::gateguard::readonly_shell::is_read_only_shell_command;
use crate::gateguard::search_evidence::{ClosestMiss, Credit, SearchEvidence};
use crate::gateguard::state::{
    dir_gate_key, get_routine_readonly_pass_count, get_trivial_allow_count, DirGate,
};
use crate::gateguard::target_class::{
    canonical_path_key, classify_target_for, collapse_gate_dir, is_hard_linked_target_for,
    is_sensitive_target_for, questions_use_profile, resolve_target_path,
};
use crate::gateguard::turn_scan::{
    create_turn_scanner, current_turn_id, pending_tool_use_id, searches_may_name_target,
    transcript_path_for, TurnScanner,
};
use crate::{Env, HookCtx, HookResult};

use messages::*;
use store::{
    prune_stale_files, state_dir, DenialOpts, DirGateSpec, Store, ROUTINE_BASH_SESSION_KEY,
};

const ENABLE_VALUES: [&str; 6] = ["1", "true", "on", "enabled", "enable", "yes"];
const DISABLE_VALUES: [&str; 5] = ["0", "false", "off", "disabled", "disable"];
const DEFAULT_FULL_DENIALS: u64 = 3;
const MAX_DENIALS_WARN_VALUE_CHARS: usize = 64;
const MAX_CONTEXT_FILE_BYTES: u64 = 1024 * 1024;
const TRIVIAL_CLASSES: [&str; 3] = ["code", "test", "prose"];
static EMPTY_OBJECT: Json = Json::Obj(Vec::new());

fn env_value(env: &Env, key: &str) -> String {
    env.get(key)
        .map(|v| js_trim(v).to_lowercase())
        .unwrap_or_default()
}

fn env_enabled(env: &Env, key: &str) -> bool {
    ENABLE_VALUES.contains(&env_value(env, key).as_str())
}

fn is_disabled(env: &Env) -> bool {
    env_value(env, "GATEGUARD_DISABLED") == "1"
        || DISABLE_VALUES.contains(&env_value(env, "ECC_GATEGUARD").as_str())
}

fn full_denial_budget(env: &Env) -> u64 {
    env.get("GATEGUARD_FACT_FORCE_FULL_DENIALS")
        .and_then(|v| js_parse_int(v))
        .and_then(|n| u64::try_from(n).ok())
        .unwrap_or(DEFAULT_FULL_DENIALS)
}

fn str_field<'j>(value: &'j Json, key: &str) -> &'j str {
    value.get(key).and_then(Json::as_str).unwrap_or("")
}

fn to_value(json: &Json) -> Value {
    serde_json::from_str(&json.stringify()).unwrap_or(Value::Null)
}

fn profile_value(p: &ChangeProfile) -> Value {
    json!({
        "known": p.known,
        "language": p.language,
        "touchesPublicSurface": p.touches_public_surface,
        "touchesData": p.touches_data,
        "trivial": p.trivial,
    })
}

fn is_subagent(data: &Json) -> bool {
    [
        "agent_id",
        "agentId",
        "parent_tool_use_id",
        "parentToolUseId",
    ]
    .iter()
    .any(|k| matches!(data.get(k), Some(Json::Str(s)) if !js_trim(s).is_empty()))
}

#[cfg(unix)]
fn open_nonblocking(path: &std::path::Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
fn open_nonblocking(path: &std::path::Path) -> std::io::Result<fs::File> {
    fs::File::open(path)
}

fn allow_raw(raw: &str) -> HookResult {
    HookResult::Text(raw.to_string())
}

fn with_context(context: Value) -> HookResult {
    HookResult::Object {
        stdout: None,
        stderr: None,
        exit_code: Some(0),
        additional_context: Some(context),
    }
}

#[derive(Default)]
struct Fields<'f> {
    target: Option<&'f str>,
    cls: Option<&'f str>,
    sensitive: Option<bool>,
    profile: Option<&'f Value>,
    questions: Option<Vec<&'static str>>,
    key: Option<String>,
}

struct Entry {
    decision: &'static str,
    reason: String,
    target: Option<String>,
    cls: Option<String>,
    sensitive: Option<bool>,
    profile: Option<Value>,
    questions: Option<Vec<&'static str>>,
}

struct Pending {
    entries: Vec<Entry>,
    keys: HashSet<String>,
}

struct Facts {
    sensitive: bool,
    linked: bool,
    restricted: bool,
}

struct Denial<'d> {
    is_write: bool,
    denials: u64,
    cls: &'d str,
    facts: &'d Facts,
    profile: Option<&'d Value>,
    miss: Option<ClosestMiss>,
    reason: Option<&'static str>,
    locked: bool,
}

struct Gate<'a> {
    raw: &'a str,
    data: &'a Json,
    env: &'a Env,
    tool_input: &'a Json,
    tool_name: String,
    store: Store,
    scanner: TurnScanner<'a>,
    evidence: SearchEvidence,
    metrics: RefCell<Option<Pending>>,
    max_warned: Cell<bool>,
}

pub fn run(ctx: &HookCtx) -> HookResult {
    run_raw(ctx.raw, ctx)
}

pub fn run_raw(raw: &str, ctx: &HookCtx) -> HookResult {
    let env = ctx.env;
    let dir = state_dir(env);
    prune_stale_files(&dir);
    let Some(data) = Json::parse(raw).filter(|d| matches!(d, Json::Obj(_))) else {
        return allow_raw(raw);
    };
    if is_disabled(env) {
        return allow_raw(raw);
    }
    let raw_tool = str_field(&data, "tool_name");
    let tool_name = match raw_tool.to_lowercase().as_str() {
        "edit" => "Edit",
        "write" => "Write",
        "multiedit" => "MultiEdit",
        "notebookedit" => "NotebookEdit",
        "bash" => "Bash",
        "powershell" => "PowerShell",
        _ => raw_tool,
    }
    .to_string();
    let gate = Gate {
        raw,
        data: &data,
        env,
        tool_input: data
            .get("tool_input")
            .filter(|v| v.truthy())
            .unwrap_or(&EMPTY_OBJECT),
        store: Store::new(dir, &data, env),
        scanner: create_turn_scanner(&data, env),
        evidence: SearchEvidence::default(),
        metrics: RefCell::new(env_enabled(env, "GATEGUARD_METRICS").then(|| Pending {
            entries: Vec::new(),
            keys: HashSet::new(),
        })),
        max_warned: Cell::new(false),
        tool_name,
    };
    let in_subagent = is_subagent(&data);
    let result = match gate.tool_name.as_str() {
        "Edit" | "Write" | "NotebookEdit" => gate.single_edit(in_subagent),
        "MultiEdit" => gate.multi_edit(in_subagent),
        "Bash" | "PowerShell" => gate.shell(),
        _ => allow_raw(raw),
    };
    gate.flush_metrics();
    result
}

impl Gate<'_> {
    fn allow(&self) -> HookResult {
        allow_raw(self.raw)
    }

    fn record(&self, decision: &'static str, reason: &str, f: Fields) {
        let mut pending = self.metrics.borrow_mut();
        let Some(pending) = pending.as_mut() else {
            return;
        };
        if let Some(key) = f.key {
            if !pending.keys.insert(key) {
                return;
            }
        }
        pending.entries.push(Entry {
            decision,
            reason: reason.to_string(),
            target: f.target.map(str::to_string),
            cls: f.cls.map(str::to_string),
            sensitive: f.sensitive,
            profile: f.profile.cloned(),
            questions: f.questions,
        });
    }

    fn flush_metrics(&self) {
        let Some(pending) = self.metrics.borrow_mut().take() else {
            return;
        };
        if pending.entries.is_empty() {
            return;
        }
        let now = now_ms() as i64;
        let events: Vec<Option<Value>> = pending
            .entries
            .iter()
            .map(|e| {
                let (cls, sensitive) = match e.target.as_deref().filter(|t| !t.is_empty()) {
                    None => (e.cls.clone(), e.sensitive == Some(true)),
                    Some(t) => (
                        Some(e.cls.clone().unwrap_or_else(|| {
                            classify_target_for(t, self.data, self.env).to_string()
                        })),
                        e.sensitive
                            .unwrap_or_else(|| is_sensitive_target_for(t, self.data, self.env)),
                    ),
                };
                metrics_event(&MetricsInput {
                    session_key: Some(&self.store.session_key),
                    tool: &self.tool_name,
                    cls: cls.as_deref(),
                    decision: e.decision,
                    reason: Some(&e.reason),
                    questions: e.questions.as_deref(),
                    sensitive,
                    profile: e.profile.as_ref(),
                    now: Some(now),
                })
            })
            .collect();
        append_metrics(&self.store.dir, &events);
    }

    fn deny(&self, reason: &str, hint: Option<(&[&str], &str)>) -> HookResult {
        let reason = match hint {
            Some((ids, narrow)) if showing_recovery_hints(self.env) => {
                with_recovery_hint(reason, ids, narrow)
            }
            _ => reason.to_string(),
        };
        let out = json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": reason,
            }
        });
        HookResult::Object {
            stdout: Some(out.to_string()),
            stderr: None,
            exit_code: Some(0),
            additional_context: None,
        }
    }

    fn state_warning(&self) -> HookResult {
        self.record("pass", "state-error", Fields::default());
        HookResult::Object {
            stdout: None,
            stderr: Some(STATE_WARNING.to_string()),
            exit_code: Some(0),
            additional_context: None,
        }
    }

    fn question_options(&self) -> Json {
        Json::Obj(vec![(
            "externalContract".into(),
            Json::Bool(env_enabled(
                self.env,
                "GATEGUARD_EXTERNAL_CONTRACT_QUESTION",
            )),
        )])
    }

    fn max_denial_budget(&self) -> Option<u64> {
        let raw = self
            .env
            .get("GATEGUARD_FACT_FORCE_MAX_DENIALS")
            .map(String::as_str)
            .unwrap_or("");
        if raw.is_empty() {
            return None;
        }
        let trimmed = crate::common::js::js_trim(raw);
        if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(n) = trimmed.parse::<u64>() {
                if n <= 9_007_199_254_740_991 {
                    return Some(n);
                }
            }
        }
        if !self.max_warned.replace(true) {
            let shown = truncate_chars(&sanitize_path(raw), MAX_DENIALS_WARN_VALUE_CHARS);
            crate::output::write_stderr(&format!(
                "[Fact-Forcing Gate] ignoring malformed GATEGUARD_FACT_FORCE_MAX_DENIALS={shown}; the denial cap is not active.\n"
            ));
        }
        None
    }

    fn exempt_reason(&self, file_path: &str) -> &'static str {
        if file_path.is_empty() {
            "no-path"
        } else if exempt::is_exempt_path(file_path, self.data, self.env) {
            "exempt-glob"
        } else {
            ""
        }
    }

    fn facts(&self, file_path: &str) -> Facts {
        let sensitive = is_sensitive_target_for(file_path, self.data, self.env);
        let linked = !sensitive && is_hard_linked_target_for(file_path, self.data, self.env);
        Facts {
            sensitive,
            linked,
            restricted: sensitive || linked,
        }
    }

    fn file_key(&self, file_path: &str) -> String {
        canonical_path_key(file_path, self.data, self.env)
    }

    fn is_checked(&self, file_key: &str, file_path: &str) -> bool {
        self.store.is_checked(&[file_key, file_path])
    }

    fn crediting(&self, file_path: &str, allow_dir: bool) -> Option<Credit> {
        let scan = self.scanner.get()?;
        if scan.searches.is_empty()
            || !(allow_dir || searches_may_name_target(Some(scan), file_path))
        {
            return None;
        }
        self.evidence
            .find_crediting_search(Some(scan), file_path, allow_dir, self.data, self.env)
    }

    fn closest_miss(&self, file_path: &str, allow_dir: bool) -> Option<ClosestMiss> {
        let scan = self.scanner.get()?;
        let searchable = !scan.searches.is_empty()
            && (allow_dir || searches_may_name_target(Some(scan), file_path));
        if scan.reads.is_empty() && !searchable {
            return None;
        }
        self.evidence
            .find_closest_miss(Some(scan), file_path, allow_dir, self.data, self.env)
    }

    fn pending_batch_id(&self) -> Option<String> {
        let pending = pending_tool_use_id(self.data);
        if pending.is_empty() {
            return None;
        }
        self.scanner
            .get()?
            .batch_id(&pending)
            .filter(|b| !b.is_empty())
            .map(str::to_string)
    }

    fn same_batch_denial(&self, file_path: &str, file_key: &str) -> Option<HookResult> {
        let lock = self.store.batch_lock(file_key)?;
        if self.pending_batch_id().as_deref() != Some(lock.batch.as_str()) {
            return None;
        }
        self.record(
            "batch-deny",
            "same-batch",
            Fields {
                target: Some(file_path),
                key: Some(file_key.to_string()),
                ..Fields::default()
            },
        );
        Some(self.deny(&same_batch_gate_msg(file_path), None))
    }

    fn needs_profile(&self, tool: &str, cls: &str) -> bool {
        questions_use_profile(cls)
            || ((tool == "Edit" || tool == "MultiEdit") && TRIVIAL_CLASSES.contains(&cls))
            || self.metrics.borrow().is_some()
    }

    fn read_target_text(&self, file_path: &str) -> Option<String> {
        let target = resolve_target_path(file_path, self.data, self.env)?;
        let mut file = open_nonblocking(std::path::Path::new(&target.resolved)).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_CONTEXT_FILE_BYTES {
            return None;
        }
        let mut buf = Vec::with_capacity(meta.len() as usize);
        file.by_ref().take(meta.len()).read_to_end(&mut buf).ok()?;
        Some(String::from_utf8_lossy(&buf).replace("\r\n", "\n"))
    }

    fn change_profile(
        &self,
        tool: &str,
        file_path: &str,
        edits: Vec<Value>,
        content: Option<Value>,
    ) -> Value {
        let tool = if tool == "Write" { "Write" } else { "Edit" };
        let file_text = if tool == "Edit" {
            self.read_target_text(file_path)
        } else {
            None
        };
        let input = json!({
            "filePath": file_path,
            "tool": tool,
            "edits": edits,
            "content": content,
            "fileText": file_text,
        });
        profile_value(&profile_change(&input))
    }

    fn is_trivial_change(cls: &str, restricted: bool, profile: Option<&Value>) -> bool {
        let flag = |k: &str| profile.and_then(|p| p.get(k)) == Some(&Value::Bool(true));
        !restricted && TRIVIAL_CLASSES.contains(&cls) && flag("known") && flag("trivial")
    }

    fn first_touch_denial(&self, file_path: &str, d: Denial) -> HookResult {
        let target_note = restricted_target_note(d.facts.sensitive, d.facts.linked);
        let miss_note = if target_note.is_empty() {
            closest_miss_note(d.miss.as_ref())
        } else {
            String::new()
        };
        let profile_json = d
            .profile
            .map(|p| Json::parse(&p.to_string()).unwrap_or(Json::Null));
        let options = self.question_options();
        let text = DenialText {
            is_write: d.is_write,
            cls: d.cls,
            profile: profile_json.as_ref(),
            options: &options,
            locked: d.locked,
        };
        let reason = match d.reason {
            Some(r) => r.to_string(),
            None if d.facts.sensitive => "sensitive".to_string(),
            None if d.facts.linked => "hard-linked".to_string(),
            None if !miss_note.is_empty() => {
                format!("near-miss:{}", d.miss.as_ref().map_or("", |m| m.reason))
            }
            None => "first-touch".to_string(),
        };
        self.record(
            "deny",
            &reason,
            Fields {
                target: Some(file_path),
                cls: Some(d.cls),
                sensitive: Some(d.facts.sensitive),
                profile: d.profile,
                questions: Some(questions(&text)),
                key: None,
            },
        );
        if d.denials > full_denial_budget(self.env) {
            let msg = condensed_gate_msg(
                file_path,
                d.denials,
                &text,
                target_note,
                &miss_note,
                showing_recovery_hints(self.env),
            );
            return self.deny(&msg, None);
        }
        let message = with_note_before_retry(&first_touch_gate_msg(file_path, &text), &miss_note);
        let message = with_note_before_retry(&message, target_note);
        self.deny(
            &message,
            Some((&[EDIT_WRITE_HOOK_ID], EDIT_WRITE_NARROW_RECOVERY_HINT)),
        )
    }

    fn subagent_restricted_denial(&self, file_path: &str, is_write: bool) -> Option<HookResult> {
        let facts = self.facts(file_path);
        if !facts.restricted {
            return None;
        }
        let file_key = self.file_key(file_path);
        let sub_key = format!("__subagent__{}", &sha256_hex(&file_key)[..16]);
        if self.store.is_checked(&[&file_key, file_path, &sub_key]) {
            return None;
        }
        let cls = classify_target_for(file_path, self.data, self.env);
        let (ok, denials) = self.store.mark_denial(
            &sub_key,
            DenialOpts {
                cls: Some(cls),
                dir_gate: None,
                batch_id: None,
                cap: None,
            },
        );
        if !ok {
            return Some(self.state_warning());
        }
        let reason = if facts.sensitive {
            "subagent-sensitive"
        } else {
            "subagent-hard-linked"
        };
        Some(self.first_touch_denial(
            file_path,
            Denial {
                is_write,
                denials: denials.unwrap_or(0),
                cls,
                facts: &facts,
                profile: None,
                miss: None,
                reason: Some(reason),
                locked: false,
            },
        ))
    }

    fn single_edit(&self, in_subagent: bool) -> HookResult {
        let path_key = if self.tool_name == "NotebookEdit" {
            "notebook_path"
        } else {
            "file_path"
        };
        let file_path = str_field(self.tool_input, path_key);
        let exempt = self.exempt_reason(file_path);
        if !exempt.is_empty() {
            self.record(
                "pass-exempt",
                exempt,
                Fields {
                    target: Some(file_path),
                    ..Fields::default()
                },
            );
            return self.allow();
        }
        if in_subagent {
            let denial = self.subagent_restricted_denial(file_path, self.tool_name == "Write");
            return denial.unwrap_or_else(|| {
                self.record(
                    "pass-subagent",
                    "subagent",
                    Fields {
                        target: Some(file_path),
                        ..Fields::default()
                    },
                );
                self.allow()
            });
        }
        let file_key = self.file_key(file_path);
        if !self.is_checked(&file_key, file_path) {
            return self.first_touch_single_edit(file_path, &file_key);
        }
        if let Some(denial) = self.same_batch_denial(file_path, &file_key) {
            return denial;
        }
        self.record(
            "pass-checked",
            "checked",
            Fields {
                target: Some(file_path),
                ..Fields::default()
            },
        );
        self.allow()
    }

    fn is_new_file_target(&self, file_path: &str) -> bool {
        resolve_target_path(file_path, self.data, self.env).is_some_and(|t| {
            matches!(fs::symlink_metadata(&t.resolved), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        })
    }

    fn new_file_collapse(
        &self,
        file_path: &str,
        cls: &str,
    ) -> (Option<DirGate>, Option<DirGateSpec>) {
        let turn_id = current_turn_id(self.scanner.get()).map(str::to_string);
        let collapsible = turn_id.is_some() || transcript_path_for(self.data, self.env).is_empty();
        let gate_key = collapsible
            .then(|| collapse_gate_dir(file_path, self.data, self.env, cls))
            .flatten()
            .map(|dir| dir_gate_key(cls, &dir));
        let Some(gate_key) = gate_key else {
            return (None, None);
        };
        let sibling = self.store.find_sibling_gate(&gate_key, turn_id.as_deref());
        (sibling, Some((gate_key, turn_id, sanitize_path(file_path))))
    }

    fn first_touch_single_edit(&self, file_path: &str, file_key: &str) -> HookResult {
        let tool = self.tool_name.as_str();
        let is_new_file = tool == "Write" && self.is_new_file_target(file_path);
        let cls = classify_target_for(file_path, self.data, self.env);
        let facts = self.facts(file_path);
        let credit = if facts.restricted {
            None
        } else {
            self.crediting(file_path, is_new_file)
        };
        if let Some(credit) = credit {
            if !self.store.mark_credit(file_key, cls) {
                return self.state_warning();
            }
            self.record(
                "credit",
                "prior-search",
                Fields {
                    target: Some(file_path),
                    cls: Some(cls),
                    sensitive: Some(facts.sensitive),
                    ..Fields::default()
                },
            );
            return with_context(Value::String(credit_note(&credit, file_path)));
        }
        let profile = (!facts.restricted
            && tool != "NotebookEdit"
            && self.needs_profile(tool, cls))
        .then(|| {
            let content = self.tool_input.get("content").map(to_value);
            self.change_profile(tool, file_path, vec![to_value(self.tool_input)], content)
        });
        if tool == "Edit" && Self::is_trivial_change(cls, facts.restricted, profile.as_ref()) {
            if !self.store.bump("trivial_allows", get_trivial_allow_count) {
                return self.state_warning();
            }
            self.record(
                "trivial",
                "comment-whitespace",
                Fields {
                    target: Some(file_path),
                    cls: Some(cls),
                    sensitive: Some(facts.sensitive),
                    profile: profile.as_ref(),
                    ..Fields::default()
                },
            );
            return with_context(Value::String(trivial_note(file_path)));
        }
        let (sibling, dir_gate) = if is_new_file && !facts.restricted {
            self.new_file_collapse(file_path, cls)
        } else {
            (None, None)
        };
        if let Some(sibling) = sibling {
            if !self.store.mark_sibling(file_key) {
                return self.state_warning();
            }
            self.record(
                "sibling",
                "same-turn-dir",
                Fields {
                    target: Some(file_path),
                    cls: Some(cls),
                    sensitive: Some(facts.sensitive),
                    profile: profile.as_ref(),
                    ..Fields::default()
                },
            );
            return with_context(Value::String(sibling_note(&sibling)));
        }
        let cap = if facts.restricted {
            None
        } else {
            self.max_denial_budget()
        };
        let batch_id = self.pending_batch_id();
        let locked = batch_id.is_some();
        let (ok, denials) = self.store.mark_denial(
            file_key,
            DenialOpts {
                cls: Some(cls),
                dir_gate,
                batch_id,
                cap,
            },
        );
        if !ok {
            return self.state_warning();
        }
        let Some(denials) = denials else {
            self.record(
                "cap",
                "max-denials",
                Fields {
                    target: Some(file_path),
                    cls: Some(cls),
                    sensitive: Some(facts.sensitive),
                    profile: profile.as_ref(),
                    ..Fields::default()
                },
            );
            return self.allow();
        };
        let miss = if facts.restricted {
            None
        } else {
            self.closest_miss(file_path, is_new_file)
        };
        self.first_touch_denial(
            file_path,
            Denial {
                is_write: tool == "Write",
                denials,
                cls,
                facts: &facts,
                profile: profile.as_ref(),
                miss,
                reason: None,
                locked,
            },
        )
    }

    fn multi_edit_entries(&self) -> Vec<Json> {
        let Some(Json::Arr(edits)) = self.tool_input.get("edits") else {
            return Vec::new();
        };
        let shared = str_field(self.tool_input, "file_path");
        edits
            .iter()
            .map(|edit| {
                let needs_path = matches!(edit, Json::Obj(_) | Json::Arr(_))
                    && !edit.get("file_path").is_some_and(Json::truthy);
                if needs_path && !shared.is_empty() {
                    let mut edit = match edit {
                        Json::Arr(items) => Json::Obj(
                            items
                                .iter()
                                .enumerate()
                                .map(|(i, v)| (i.to_string(), v.clone()))
                                .collect(),
                        ),
                        other => other.clone(),
                    };
                    edit.set("file_path", Json::Str(shared.to_string()));
                    edit
                } else {
                    edit.clone()
                }
            })
            .collect()
    }

    fn multi_edit(&self, in_subagent: bool) -> HookResult {
        let edits = self.multi_edit_entries();
        if in_subagent {
            for edit in &edits {
                let file_path = str_field(edit, "file_path");
                if file_path.is_empty() || exempt::is_exempt_path(file_path, self.data, self.env) {
                    continue;
                }
                if let Some(denial) = self.subagent_restricted_denial(file_path, false) {
                    return denial;
                }
            }
            self.record("pass-subagent", "subagent", Fields::default());
            return self.allow();
        }
        let mut notes: Vec<Value> = Vec::new();
        let mut trivial_keys: HashSet<String> = HashSet::new();
        for edit in &edits {
            let file_path = str_field(edit, "file_path");
            let exempt = self.exempt_reason(file_path);
            if !exempt.is_empty() {
                self.record(
                    "pass-exempt",
                    exempt,
                    Fields {
                        target: Some(file_path),
                        key: Some(format!("exempt:{file_path}")),
                        ..Fields::default()
                    },
                );
                continue;
            }
            let file_key = self.file_key(file_path);
            if trivial_keys.contains(&file_key) {
                continue;
            }
            if self.is_checked(&file_key, file_path) {
                if let Some(denial) = self.same_batch_denial(file_path, &file_key) {
                    return denial;
                }
                self.record(
                    "pass-checked",
                    "checked",
                    Fields {
                        target: Some(file_path),
                        key: Some(file_key.clone()),
                        ..Fields::default()
                    },
                );
                continue;
            }
            if let Some(result) = self.first_touch_multi_edit(
                &edits,
                file_path,
                &file_key,
                &mut notes,
                &mut trivial_keys,
            ) {
                return result;
            }
        }
        if notes.is_empty() {
            self.allow()
        } else {
            with_context(Value::Array(notes))
        }
    }

    fn first_touch_multi_edit(
        &self,
        edits: &[Json],
        file_path: &str,
        file_key: &str,
        notes: &mut Vec<Value>,
        trivial_keys: &mut HashSet<String>,
    ) -> Option<HookResult> {
        let cls = classify_target_for(file_path, self.data, self.env);
        let facts = self.facts(file_path);
        let key = || Some(file_key.to_string());
        let credit = if facts.restricted {
            None
        } else {
            self.crediting(file_path, false)
        };
        if let Some(credit) = credit {
            if !self.store.mark_credit(file_key, cls) {
                return Some(self.state_warning());
            }
            self.record(
                "credit",
                "prior-search",
                Fields {
                    target: Some(file_path),
                    cls: Some(cls),
                    sensitive: Some(facts.sensitive),
                    key: key(),
                    ..Fields::default()
                },
            );
            notes.push(Value::String(credit_note(&credit, file_path)));
            return None;
        }
        let profile = (!facts.restricted && self.needs_profile("MultiEdit", cls)).then(|| {
            let entries: Vec<Value> = edits
                .iter()
                .filter(|e| {
                    matches!(e.get("file_path"), Some(Json::Str(p)) if self.file_key(p) == file_key)
                })
                .map(to_value)
                .collect();
            self.change_profile("Edit", file_path, entries, None)
        });
        if Self::is_trivial_change(cls, facts.restricted, profile.as_ref()) {
            if !self.store.bump("trivial_allows", get_trivial_allow_count) {
                return Some(self.state_warning());
            }
            trivial_keys.insert(file_key.to_string());
            self.record(
                "trivial",
                "comment-whitespace",
                Fields {
                    target: Some(file_path),
                    cls: Some(cls),
                    sensitive: Some(facts.sensitive),
                    profile: profile.as_ref(),
                    key: key(),
                    ..Fields::default()
                },
            );
            notes.push(Value::String(trivial_note(file_path)));
            return None;
        }
        let cap = if facts.restricted {
            None
        } else {
            self.max_denial_budget()
        };
        let batch_id = self.pending_batch_id();
        let locked = batch_id.is_some();
        let (ok, denials) = self.store.mark_denial(
            file_key,
            DenialOpts {
                cls: Some(cls),
                dir_gate: None,
                batch_id,
                cap,
            },
        );
        if !ok {
            return Some(self.state_warning());
        }
        let Some(denials) = denials else {
            self.record(
                "cap",
                "max-denials",
                Fields {
                    target: Some(file_path),
                    cls: Some(cls),
                    sensitive: Some(facts.sensitive),
                    profile: profile.as_ref(),
                    key: key(),
                    ..Fields::default()
                },
            );
            return None;
        };
        let miss = if facts.restricted {
            None
        } else {
            self.closest_miss(file_path, false)
        };
        Some(self.first_touch_denial(
            file_path,
            Denial {
                is_write: false,
                denials,
                cls,
                facts: &facts,
                profile: profile.as_ref(),
                miss,
                reason: None,
                locked,
            },
        ))
    }

    fn shell(&self) -> HookResult {
        let command = str_field(self.tool_input, "command");
        if destructive::is_read_only_git_introspection(command) {
            self.record("pass", "readonly-git", Fields::default());
            return self.allow();
        }
        if !destructive::classify_destructive_command(&self.tool_name, command, self.env).is_empty()
        {
            return self.destructive_shell(command);
        }
        if env_enabled(self.env, "GATEGUARD_BASH_ROUTINE_DISABLED") {
            self.record("pass-exempt", "routine-disabled", Fields::default());
            return self.allow();
        }
        if !self.store.is_checked(&[ROUTINE_BASH_SESSION_KEY]) {
            return self.routine_shell(command);
        }
        self.record("pass-checked", "routine-checked", Fields::default());
        self.allow()
    }

    fn destructive_shell(&self, command: &str) -> HookResult {
        let key = format!("__destructive__{}", &sha256_hex(command)[..16]);
        if self.store.is_checked(&[&key]) {
            self.record("pass-checked", "destructive-retry", Fields::default());
            return self.allow();
        }
        if !self.store.mark_checked(&key) {
            return self.state_warning();
        }
        self.record("destructive-deny", "destructive", Fields::default());
        self.deny(&destructive_bash_msg(), None)
    }

    fn routine_shell(&self, command: &str) -> HookResult {
        let tool = self.tool_name.as_str();
        if is_read_only_shell_command(tool, Some(command)) {
            if !self
                .store
                .bump("routine_readonly_passes", get_routine_readonly_pass_count)
            {
                return self.state_warning();
            }
            self.record("routine-readonly", "readonly", Fields::default());
            return self.allow();
        }
        if !self.store.mark_checked(ROUTINE_BASH_SESSION_KEY) {
            return self.state_warning();
        }
        self.record("routine-deny", "first-command", Fields::default());
        let (hook_id, narrow) = if tool == "PowerShell" {
            (POWERSHELL_HOOK_ID, ROUTINE_POWERSHELL_NARROW_RECOVERY_HINT)
        } else {
            (BASH_HOOK_ID, ROUTINE_BASH_NARROW_RECOVERY_HINT)
        };
        self.deny(&routine_shell_msg(tool), Some((&[hook_id], narrow)))
    }
}
