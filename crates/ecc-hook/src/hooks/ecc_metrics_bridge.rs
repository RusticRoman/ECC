use crate::common::fs::node_tmpdir;
use crate::common::js::{js_round, parse_hook_input, sha256_hex, utf16_prefix, Json};
use crate::common::session_bridge::{
    read_bridge, read_json, resolve_session_id, write_bridge_atomic, write_json_atomic,
};
use crate::common::time::iso_now;
use crate::hooks::cost_snapshot::{read_snapshot, warn_failure};
use crate::hooks::session_common::agent_data_home;
use crate::output::write_stderr;
use crate::{Env, HookCtx, HookResult};

const MAX_FILES_TRACKED: usize = 200;
const RECENT_TOOLS_SIZE: usize = 5;
const HASH_INPUT_LIMIT: usize = 2048;
const WRITE_TOOLS: [&str; 4] = ["write", "edit", "multiedit", "notebookedit"];

fn stable_stringify(value: Option<&Json>, depth: usize) -> String {
    if depth > 4 {
        return "[depth-limit]".to_string();
    }
    match value {
        None => "undefined".to_string(),
        Some(Json::Arr(items)) => format!(
            "[{}]",
            items
                .iter()
                .map(|item| stable_stringify(Some(item), depth + 1))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Some(Json::Obj(entries)) => {
            let mut sorted: Vec<&(String, Json)> = entries.iter().collect();
            sorted.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            format!(
                "{{{}}}",
                sorted
                    .iter()
                    .map(|(k, v)| format!(
                        "{}:{}",
                        Json::Str(k.clone()).stringify(),
                        stable_stringify(Some(v), depth + 1)
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Some(other) => other.stringify(),
    }
}

fn picked(input: &Json, keys: &[&str]) -> String {
    let fields: Vec<String> = keys
        .iter()
        .map(|k| {
            format!(
                "{}:{}",
                Json::Str(k.to_string()).stringify(),
                stable_stringify(input.get(k), 1)
            )
        })
        .collect();
    let mut sorted = fields;
    sorted.sort();
    format!("{{{}}}", sorted.join(","))
}

pub fn hash_tool_call(name: &str, input: &Json) -> String {
    let key = match name {
        "Bash" => sha256_hex(
            input
                .get("command")
                .filter(|c| c.truthy())
                .map(Json::to_js_string)
                .unwrap_or_default()
                .as_bytes(),
        ),
        "NotebookEdit" => sha256_hex(
            picked(
                input,
                &[
                    "notebook_path",
                    "cell_id",
                    "new_source",
                    "edit_mode",
                    "cell_type",
                ],
            )
            .as_bytes(),
        ),
        "Edit" | "MultiEdit" | "Write" => sha256_hex(
            picked(
                input,
                &["file_path", "old_string", "new_string", "content", "edits"],
            )
            .as_bytes(),
        ),
        _ => match input.get("file_path").filter(|f| f.truthy()) {
            Some(path) => path.to_js_string(),
            None => utf16_prefix(&stable_stringify(Some(input), 0), HASH_INPUT_LIMIT),
        },
    };
    sha256_hex(format!("{name}:{key}").as_bytes())[..8].to_string()
}

pub fn extract_file_paths(tool_name: &str, input: &Json) -> Vec<String> {
    let mut paths = Vec::new();
    if !matches!(input, Json::Obj(_) | Json::Arr(_)) {
        return paths;
    }
    let field = if tool_name.eq_ignore_ascii_case("NotebookEdit") {
        "notebook_path"
    } else {
        "file_path"
    };
    if let Some(Json::Str(path)) = input.get(field).filter(|p| p.truthy()) {
        paths.push(path.clone());
    }
    if let Some(Json::Arr(edits)) = input.get("edits") {
        for edit in edits {
            if let Some(Json::Str(path)) = edit.get("file_path").filter(|p| p.truthy()) {
                paths.push(path.clone());
            }
        }
    }
    paths
}

fn write_cost_warning_if_changed(
    kind: &str,
    costs_path: &str,
    signature: &str,
    message: &str,
    env: &Env,
) {
    let hash = sha256_hex(costs_path.as_bytes());
    let cache_path =
        node_tmpdir(env).join(format!("ecc-metrics-cost-warnings-{}.json", &hash[..16]));
    let mut cache = read_json(&cache_path)
        .filter(|c| matches!(c, Json::Obj(_)))
        .unwrap_or(Json::Obj(Vec::new()));
    if cache.get(kind).and_then(Json::as_str) == Some(signature) {
        return;
    }
    write_stderr(message);
    cache.set(kind, Json::Str(signature.to_string()));
    let _ = write_json_atomic(&cache_path, &cache);
}

fn read_session_cost(session_id: &str, env: &Env) -> (f64, Json, Json) {
    let zero = (0.0, Json::Num(0.0), Json::Num(0.0));
    let metrics_dir = agent_data_home(env).join("metrics");
    let costs_path = metrics_dir.join("costs.jsonl").display().to_string();
    let result = match read_snapshot(&metrics_dir, session_id) {
        Ok(result) => result,
        Err(err) => {
            if err.code != "ENOENT" {
                write_cost_warning_if_changed(
                    "read-error",
                    &costs_path,
                    &format!("{}:{}", err.code, err.message),
                    &format!(
                        "[ecc-metrics-bridge] failing open after Error reading {costs_path}: {}\n",
                        err.message
                    ),
                    env,
                );
            }
            return zero;
        }
    };
    if result.malformed > 0 {
        write_cost_warning_if_changed(
            "malformed",
            &costs_path,
            &format!(
                "{}:{}",
                result.malformed,
                result.malformed_signature.as_deref().unwrap_or("null")
            ),
            &format!(
                "[ecc-metrics-bridge] skipped {} malformed line(s) during the snapshot scan of {costs_path}\n",
                result.malformed
            ),
            env,
        );
    }
    if result.invalid > 0 {
        write_cost_warning_if_changed(
            "invalid-row",
            &costs_path,
            &format!(
                "{}:{}",
                result.invalid,
                result.invalid_signature.as_deref().unwrap_or("null")
            ),
            &format!(
                "[ecc-metrics-bridge] skipped {} invalid cumulative row(s) for {session_id} during the snapshot scan of {costs_path}\n",
                result.invalid
            ),
            env,
        );
    }
    if let Some(error) = &result.snapshot_error {
        let _ = warn_failure("repair", &metrics_dir, session_id, error, env);
    }
    match result.row {
        Some(row) => {
            let field = |k: &str| row.get(k).cloned().unwrap_or(Json::Null);
            (
                row.get("estimated_cost_usd").map_or(0.0, Json::to_number),
                field("input_tokens"),
                field("output_tokens"),
            )
        }
        None => zero,
    }
}

fn increment(value: Option<&Json>) -> Json {
    match value {
        Some(Json::Num(n)) if *n != 0.0 && !n.is_nan() => Json::Num(n + 1.0),
        Some(Json::Bool(true)) => Json::Num(2.0),
        Some(v) if v.truthy() => Json::Str(format!("{}1", v.to_js_string())),
        _ => Json::Num(1.0),
    }
}

fn default_bridge(session_id: &str, now: &str) -> Json {
    Json::Obj(vec![
        ("session_id".to_string(), Json::Str(session_id.to_string())),
        ("total_cost_usd".to_string(), Json::Num(0.0)),
        ("total_input_tokens".to_string(), Json::Num(0.0)),
        ("total_output_tokens".to_string(), Json::Num(0.0)),
        ("tool_count".to_string(), Json::Num(0.0)),
        ("files_modified_count".to_string(), Json::Num(0.0)),
        ("files_modified".to_string(), Json::Arr(Vec::new())),
        ("recent_tools".to_string(), Json::Arr(Vec::new())),
        ("first_timestamp".to_string(), Json::Str(now.to_string())),
        ("last_timestamp".to_string(), Json::Str(now.to_string())),
        ("context_remaining_pct".to_string(), Json::Null),
    ])
}

fn same_primitive(a: &Json, b: &Json) -> bool {
    !matches!(a, Json::Arr(_) | Json::Obj(_)) && a == b
}

fn update(raw: &str, env: &Env) -> Option<()> {
    let input = parse_hook_input(raw)?;
    let tool_name = input
        .get("tool_name")
        .filter(|t| t.truthy())
        .map(Json::to_js_string)
        .unwrap_or_default();
    let tool_input = input
        .get("tool_input")
        .filter(|t| t.truthy())
        .cloned()
        .unwrap_or(Json::Obj(Vec::new()));
    let session_id = resolve_session_id(&input, env)?;
    let now = iso_now();
    let mut bridge = read_bridge(&session_id, env)
        .filter(Json::truthy)
        .unwrap_or_else(|| default_bridge(&session_id, &now));
    if !matches!(bridge, Json::Obj(_)) {
        return None;
    }
    bridge.set("tool_count", increment(bridge.get("tool_count")));
    bridge.set("last_timestamp", Json::Str(now.clone()));
    if !bridge.get("first_timestamp").is_some_and(Json::truthy) {
        bridge.set("first_timestamp", Json::Str(now.clone()));
    }
    if WRITE_TOOLS.contains(&tool_name.to_ascii_lowercase().as_str()) {
        let mut existing: Vec<Json> = Vec::new();
        match bridge.get("files_modified").filter(|f| f.truthy()) {
            Some(Json::Arr(items)) => {
                for item in items {
                    if !existing.iter().any(|e| same_primitive(e, item)) {
                        existing.push(item.clone());
                    }
                }
            }
            Some(_) => return None,
            None => {}
        }
        for path in extract_file_paths(&tool_name, &tool_input) {
            let path = Json::Str(path);
            if existing.len() < MAX_FILES_TRACKED && !existing.contains(&path) {
                existing.push(path);
            }
        }
        let count = existing.len() as f64;
        bridge.set("files_modified", Json::Arr(existing));
        bridge.set("files_modified_count", Json::Num(count));
    }
    let mut recent = match bridge.get("recent_tools").filter(|r| r.truthy()) {
        Some(Json::Arr(items)) => items.clone(),
        Some(_) => return None,
        None => Vec::new(),
    };
    recent.push(Json::Obj(vec![
        ("tool".to_string(), Json::Str(tool_name.clone())),
        (
            "hash".to_string(),
            Json::Str(hash_tool_call(&tool_name, &tool_input)),
        ),
    ]));
    if recent.len() > RECENT_TOOLS_SIZE {
        recent.remove(0);
    }
    bridge.set("recent_tools", Json::Arr(recent));
    let (cost, input_tokens, output_tokens) = read_session_cost(&session_id, env);
    bridge.set("total_cost_usd", Json::Num(js_round(cost * 1e6) / 1e6));
    bridge.set("total_input_tokens", input_tokens);
    bridge.set("total_output_tokens", output_tokens);
    write_bridge_atomic(&session_id, &bridge, env).ok()
}

pub fn run(ctx: &HookCtx) -> HookResult {
    update(ctx.raw, ctx.env);
    HookResult::Empty
}
