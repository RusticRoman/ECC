use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::common::js::{is_js_space, js_trim, sha256_hex, Json};
use crate::common::node_path::posix;
use crate::common::transcript::{read_file_tail, DEFAULT_TRANSCRIPT_TAIL_BYTES};
use crate::Env;

pub const TRANSCRIPT_SCAN_MAX_LINES: usize = 2000;
pub const SEARCH_TOOL_NAMES: [&str; 5] = ["Glob", "Grep", "LS", "Bash", "PowerShell"];
pub const SHELL_TOOL_NAMES: [&str; 2] = ["Bash", "PowerShell"];
const TOOL_USE_ERROR_PREFIX: &str = "<tool_use_error>";
const MAX_PROMPT_ID_CHARS: usize = 128;

#[derive(Debug, Clone, PartialEq)]
pub struct Search {
    pub name: String,
    pub input: Json,
    pub calls_ago: usize,
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReadCall {
    pub name: String,
    pub path: String,
    pub calls_ago: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TurnScan {
    pub turn_id: Option<String>,
    pub searches: Vec<Search>,
    pub batch_ids: Vec<(String, String)>,
    pub newest_message_id: Option<String>,
    pub shell_commands: Vec<String>,
    pub reads: Vec<ReadCall>,
}

impl TurnScan {
    pub fn batch_id(&self, tool_use_id: &str) -> Option<&str> {
        self.batch_ids
            .iter()
            .find(|(k, _)| k == tool_use_id)
            .map(|(_, v)| v.as_str())
    }
}

fn is_object(value: &Json) -> bool {
    matches!(value, Json::Obj(_) | Json::Arr(_))
}

fn str_field<'a>(value: &'a Json, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Json::as_str)
}

fn truthy_field<'a>(value: &'a Json, key: &str) -> Option<&'a Json> {
    value.get(key).filter(|v| v.truthy())
}

pub fn transcript_path_for(data: &Json, env: &Env) -> String {
    let candidate =
        truthy_field(data, "transcript_path").or_else(|| truthy_field(data, "transcriptPath"));
    match candidate {
        Some(value) => value.as_str().unwrap_or("").to_string(),
        None => env
            .get("CLAUDE_TRANSCRIPT_PATH")
            .cloned()
            .unwrap_or_default(),
    }
}

pub fn pending_tool_use_id(data: &Json) -> String {
    str_field(data, "tool_use_id").unwrap_or("").to_string()
}

fn record_content(record: &Json) -> Option<&Json> {
    record
        .get("message")
        .filter(|m| is_object(m))?
        .get("content")
}

fn is_true(value: &Json, key: &str) -> bool {
    value.get(key) == Some(&Json::Bool(true))
}

fn is_skipped_transcript_record(record: &Json) -> bool {
    !matches!(record, Json::Obj(_))
        || is_true(record, "isSidechain")
        || is_true(record, "isMeta")
        || !matches!(str_field(record, "type"), Some("user" | "assistant"))
}

pub fn is_compaction_boundary(record: &Json) -> bool {
    is_object(record)
        && !is_true(record, "isSidechain")
        && (is_true(record, "isCompactSummary")
            || (str_field(record, "type") == Some("system")
                && str_field(record, "subtype") == Some("compact_boundary")))
}

fn record_prompt_id(record: &Json) -> Option<String> {
    str_field(record, "promptId")
        .filter(|id| !id.is_empty() && id.encode_utf16().count() <= MAX_PROMPT_ID_CHARS)
        .map(str::to_string)
}

fn boundary_turn_id(record: &Json, line: &str) -> String {
    match str_field(record, "uuid").filter(|u| !u.is_empty()) {
        Some(uuid) => uuid.to_string(),
        None => format!("h:{}", &sha256_hex(line)[..16]),
    }
}

pub fn is_tool_result_record(record: &Json) -> bool {
    match record_content(record) {
        Some(Json::Arr(blocks)) => {
            !blocks.is_empty()
                && blocks
                    .iter()
                    .all(|b| is_object(b) && str_field(b, "type") == Some("tool_result"))
        }
        _ => false,
    }
}

fn tool_result_text(content: Option<&Json>) -> &str {
    match content {
        Some(Json::Str(s)) => s,
        Some(Json::Arr(blocks)) => blocks
            .iter()
            .find(|b| is_object(b) && str_field(b, "type") == Some("text"))
            .and_then(|b| str_field(b, "text"))
            .unwrap_or(""),
        _ => "",
    }
}

pub fn is_error_tool_result(block: &Json) -> bool {
    if !is_object(block) {
        return false;
    }
    match block.get("is_error") {
        Some(Json::Bool(true)) => return true,
        Some(Json::Str(s)) if s == "true" => return true,
        _ => {}
    }
    tool_result_text(block.get("content"))
        .trim_start_matches(is_js_space)
        .starts_with(TOOL_USE_ERROR_PREFIX)
}

struct ToolUse<'a> {
    block: &'a Json,
    message_id: Option<String>,
}

pub fn scan_current_turn(transcript_path: &str, pending_id: &str) -> Option<TurnScan> {
    if transcript_path.is_empty() {
        return None;
    }
    if !fs::metadata(transcript_path).ok()?.is_file() {
        return None;
    }
    let tail = read_file_tail(Path::new(transcript_path), DEFAULT_TRANSCRIPT_TAIL_BYTES)?;
    let lines: Vec<&str> = tail.text.split('\n').collect();
    let first_line =
        usize::from(tail.truncated).max(lines.len().saturating_sub(TRANSCRIPT_SCAN_MAX_LINES));
    let records: Vec<OnceCell<Option<Json>>> = lines[first_line..]
        .iter()
        .map(|_| OnceCell::new())
        .collect();
    let mut ok_result_ids: Vec<&str> = Vec::new();
    let mut tool_uses: Vec<ToolUse> = Vec::new();
    let mut batch_ids: Vec<(String, String)> = Vec::new();
    let mut newest_message_id: Option<String> = None;
    let mut window_prompt_ids: Vec<String> = Vec::new();
    let mut boundary: Option<Option<String>> = None;

    for i in (first_line..lines.len()).rev() {
        let line = js_trim(lines[i]);
        let Some(record) = records[i - first_line]
            .get_or_init(|| (!line.is_empty()).then(|| Json::parse(line)).flatten())
            .as_ref()
        else {
            continue;
        };
        if is_compaction_boundary(record) {
            boundary = Some(Some(
                record_prompt_id(record).unwrap_or_else(|| boundary_turn_id(record, line)),
            ));
            break;
        }
        if matches!(record, Json::Obj(_))
            && str_field(record, "type") == Some("user")
            && !is_true(record, "isSidechain")
        {
            if let Some(id) = record_prompt_id(record) {
                if !window_prompt_ids.contains(&id) {
                    window_prompt_ids.push(id);
                }
            }
        }
        if is_skipped_transcript_record(record) {
            continue;
        }
        if str_field(record, "type") == Some("user") {
            if !is_tool_result_record(record) {
                boundary = Some(Some(
                    record_prompt_id(record).unwrap_or_else(|| boundary_turn_id(record, line)),
                ));
                break;
            }
            if let Some(Json::Arr(blocks)) = record_content(record) {
                for block in blocks {
                    if let Some(id) = str_field(block, "tool_use_id") {
                        if !is_error_tool_result(block) {
                            ok_result_ids.push(id);
                        }
                    }
                }
            }
            continue;
        }
        let Some(message) = record.get("message").filter(|m| is_object(m)) else {
            continue;
        };
        let message_id = str_field(message, "id")
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        if newest_message_id.is_none() {
            newest_message_id.clone_from(&message_id);
        }
        let Some(Json::Arr(content)) = message.get("content") else {
            continue;
        };
        for block in content.iter().rev() {
            if !is_object(block) || str_field(block, "type") != Some("tool_use") {
                continue;
            }
            tool_uses.push(ToolUse {
                block,
                message_id: message_id.clone(),
            });
            if let (Some(mid), Some(id)) = (&message_id, str_field(block, "id")) {
                match batch_ids.iter_mut().find(|(k, _)| k == id) {
                    Some(slot) => slot.1.clone_from(mid),
                    None => batch_ids.push((id.to_string(), mid.clone())),
                }
            }
        }
    }

    let turn_id = match boundary {
        Some(turn_id) => turn_id,
        None if (tail.truncated || first_line > 0) && window_prompt_ids.len() <= 1 => {
            window_prompt_ids.into_iter().next()
        }
        None => return Some(TurnScan::default()),
    };
    Some(TurnScan {
        turn_id,
        searches: collect_turn_searches(&tool_uses, &ok_result_ids, pending_id),
        batch_ids,
        newest_message_id,
        shell_commands: collect_shell_commands(&tool_uses),
        reads: collect_turn_reads(&tool_uses, pending_id),
    })
}

fn prior_calls<'a, 'b>(
    tool_uses: &'b [ToolUse<'a>],
    pending_id: &'b str,
) -> impl Iterator<Item = &'b ToolUse<'a>> {
    tool_uses
        .iter()
        .filter(move |t| pending_id.is_empty() || str_field(t.block, "id") != Some(pending_id))
}

fn collect_turn_searches(
    tool_uses: &[ToolUse],
    ok_result_ids: &[&str],
    pending_id: &str,
) -> Vec<Search> {
    let mut id_counts: HashMap<&str, usize> = HashMap::new();
    for id in tool_uses.iter().filter_map(|t| str_field(t.block, "id")) {
        *id_counts.entry(id).or_default() += 1;
    }
    let ok_ids: HashSet<&str> = ok_result_ids.iter().copied().collect();
    prior_calls(tool_uses, pending_id)
        .enumerate()
        .filter_map(|(index, t)| {
            let id = str_field(t.block, "id")?;
            if !ok_ids.contains(id) || id_counts.get(id) != Some(&1) {
                return None;
            }
            let name = str_field(t.block, "name").filter(|n| SEARCH_TOOL_NAMES.contains(n))?;
            let input = t.block.get("input").filter(|i| is_object(i))?;
            Some(Search {
                name: name.to_string(),
                input: input.clone(),
                calls_ago: index + 1,
                message_id: t.message_id.clone(),
            })
        })
        .collect()
}

fn collect_turn_reads(tool_uses: &[ToolUse], pending_id: &str) -> Vec<ReadCall> {
    prior_calls(tool_uses, pending_id)
        .enumerate()
        .filter_map(|(index, t)| {
            if str_field(t.block, "name") != Some("Read") {
                return None;
            }
            let path = t
                .block
                .get("input")
                .and_then(|i| str_field(i, "file_path"))?;
            Some(ReadCall {
                name: "Read".to_string(),
                path: path.to_string(),
                calls_ago: index + 1,
            })
        })
        .collect()
}

fn collect_shell_commands(tool_uses: &[ToolUse]) -> Vec<String> {
    tool_uses
        .iter()
        .filter(|t| str_field(t.block, "name").is_some_and(|n| SHELL_TOOL_NAMES.contains(&n)))
        .filter_map(|t| t.block.get("input").filter(|i| is_object(i)))
        .map(|input| str_field(input, "command").unwrap_or("").to_string())
        .collect()
}

pub fn excluded_batch_id(scan: Option<&TurnScan>, data: &Json) -> Option<String> {
    let scan = scan?;
    let pending_id = pending_tool_use_id(data);
    if !pending_id.is_empty() {
        if let Some(located) = scan.batch_id(&pending_id).filter(|b| !b.is_empty()) {
            return Some(located.to_string());
        }
    }
    scan.newest_message_id.clone()
}

pub struct TurnScanner<'a> {
    data: &'a Json,
    env: &'a Env,
    scan: OnceCell<Option<TurnScan>>,
}

impl TurnScanner<'_> {
    pub fn get(&self) -> Option<&TurnScan> {
        self.scan
            .get_or_init(|| {
                scan_current_turn(
                    &transcript_path_for(self.data, self.env),
                    &pending_tool_use_id(self.data),
                )
            })
            .as_ref()
    }
}

pub fn create_turn_scanner<'a>(data: &'a Json, env: &'a Env) -> TurnScanner<'a> {
    TurnScanner {
        data,
        env,
        scan: OnceCell::new(),
    }
}

fn target_needle(file_path: &str) -> String {
    let base = file_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_lowercase();
    let ext = posix::extname(&base);
    let mut stem = base.strip_suffix(ext.as_str()).unwrap_or(&base);
    if let Some(s) = stem
        .strip_suffix(".test")
        .or_else(|| stem.strip_suffix(".spec"))
    {
        stem = s;
    }
    if let Some(s) = stem.strip_prefix("test_") {
        stem = s;
    }
    if let Some(s) = stem.strip_suffix("_test") {
        stem = s;
    }
    stem.to_string()
}

pub fn searches_may_name_target(scan: Option<&TurnScan>, file_path: &str) -> bool {
    let Some(scan) = scan.filter(|s| !s.searches.is_empty()) else {
        return false;
    };
    let needle = target_needle(file_path);
    if needle.is_empty() {
        return true;
    }
    scan.searches.iter().any(|search| {
        let values: Vec<&Json> = match &search.input {
            Json::Obj(entries) => entries.iter().map(|(_, v)| v).collect(),
            Json::Arr(items) => items.iter().collect(),
            _ => return false,
        };
        let text: String = values
            .iter()
            .filter_map(|v| v.as_str())
            .map(|s| format!("\n{s}"))
            .collect();
        text.to_lowercase()
            .replace(['"', '\'', '\\'], "")
            .contains(&needle)
    })
}

pub fn current_turn_id(scan: Option<&TurnScan>) -> Option<&str> {
    scan?.turn_id.as_deref().filter(|t| !t.is_empty())
}
