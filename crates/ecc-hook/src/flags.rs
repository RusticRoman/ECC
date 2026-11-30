use std::path::PathBuf;
use std::sync::LazyLock;

use serde_json::{Map, Value};

use crate::Env;

pub const VALID_PROFILES: [&str; 3] = ["minimal", "standard", "strict"];
const DEFAULT_PROFILES: [&str; 2] = ["standard", "strict"];

pub fn normalize_id(value: &str) -> String {
    value.trim().to_lowercase()
}

pub fn parse_boolean(value: Option<&str>, fallback: bool) -> bool {
    let Some(value) = value else {
        return fallback;
    };
    let normalized = value.trim().to_lowercase();
    if normalized.is_empty() {
        return fallback;
    }
    match normalized.as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => fallback,
    }
}

static ANSI: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"\x1b(?:\[[0-9;?]*[A-Za-z]|\][^\x07\x1b]*(?:\x07|\x1b\\)|\([A-Z]|[A-Z])")
        .expect("valid ansi pattern")
});

pub fn sanitize_diagnostic(value: &str) -> String {
    let stripped = ANSI.replace_all(value, "");
    stripped
        .encode_utf16()
        .map(|unit| {
            if (0x20..=0x7E).contains(&unit) {
                char::from(unit as u8)
            } else {
                '?'
            }
        })
        .collect()
}

pub fn js_string(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{}", f as i128),
            _ => n.to_string(),
        }),
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => Some(
            items
                .iter()
                .map(|item| js_string(item).unwrap_or_default())
                .collect::<Vec<_>>()
                .join(","),
        ),
        Value::Object(_) => Some("[object Object]".to_string()),
    }
}

pub fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn first_root(env: &Env) -> String {
    ["CLAUDE_PLUGIN_ROOT", "ECC_PLUGIN_ROOT"]
        .iter()
        .filter_map(|key| env.get(*key))
        .map(|v| v.trim().to_string())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

pub struct ManagedConfig {
    pub hooks: Map<String, Value>,
    pub warning: Option<String>,
}

pub fn read_managed_hook_config(env: &Env) -> ManagedConfig {
    let plugin_root = first_root(env);
    let explicit = env
        .get("ECC_HOOK_CONFIG")
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    let config_path = if !explicit.is_empty() {
        PathBuf::from(explicit)
    } else if !plugin_root.is_empty() {
        PathBuf::from(&plugin_root).join("ecc").join("setup.json")
    } else {
        return ManagedConfig {
            hooks: Map::new(),
            warning: None,
        };
    };
    if !config_path.exists() {
        return ManagedConfig {
            hooks: Map::new(),
            warning: None,
        };
    }
    let parsed = std::fs::read_to_string(&config_path)
        .map_err(|e| e.to_string())
        .and_then(|text| {
            let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text).to_string();
            serde_json::from_str::<Value>(&text).map_err(|e| e.to_string())
        });
    match parsed {
        Ok(config) => ManagedConfig {
            hooks: config
                .get("hooks")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            warning: None,
        },
        Err(message) => ManagedConfig {
            hooks: Map::new(),
            warning: Some(format!(
                "{}\n",
                sanitize_diagnostic(&format!(
                    "Warning: unable to read managed ECC hook config at {}: {}",
                    config_path.display(),
                    message
                ))
            )),
        },
    }
}

fn layered(env: &Env, primary: &str, option: &str, managed: Option<&Value>) -> Option<String> {
    if let Some(v) = env.get(primary) {
        return Some(v.clone());
    }
    if let Some(v) = env.get(option) {
        return Some(v.clone());
    }
    managed.and_then(js_string)
}

pub fn are_hooks_enabled(env: &Env, managed: &ManagedConfig) -> bool {
    let raw = layered(
        env,
        "ECC_HOOKS_ENABLED",
        "CLAUDE_PLUGIN_OPTION_HOOKS_ENABLED",
        managed.hooks.get("enabled"),
    );
    parse_boolean(raw.as_deref(), true)
}

pub fn get_hook_profile(env: &Env, managed: &ManagedConfig) -> String {
    let selected = layered(
        env,
        "ECC_HOOK_PROFILE",
        "CLAUDE_PLUGIN_OPTION_HOOK_PROFILE",
        managed.hooks.get("profile"),
    );
    let raw = selected
        .unwrap_or_else(|| "standard".to_string())
        .trim()
        .to_lowercase();
    if VALID_PROFILES.contains(&raw.as_str()) {
        raw
    } else {
        "standard".to_string()
    }
}

pub fn get_disabled_hook_ids(env: &Env) -> Vec<String> {
    let raw = env.get("ECC_DISABLED_HOOKS").cloned().unwrap_or_default();
    raw.split(',')
        .map(normalize_id)
        .filter(|v| !v.is_empty())
        .collect()
}

pub fn parse_profiles(raw: Option<&str>) -> Vec<String> {
    let parsed: Vec<String> = raw
        .unwrap_or("")
        .split(',')
        .map(|v| v.trim().to_lowercase())
        .filter(|v| VALID_PROFILES.contains(&v.as_str()))
        .collect();
    if parsed.is_empty() {
        DEFAULT_PROFILES.iter().map(|s| s.to_string()).collect()
    } else {
        parsed
    }
}

pub fn is_dry_run(env: &Env) -> bool {
    env.get("ECC_DRY_RUN").map(String::as_str) == Some("1")
}

pub struct Gate {
    pub enabled: bool,
    pub warning: Option<String>,
}

pub fn check_hook(hook_id: &str, profiles: Option<&str>, env: &Env) -> Gate {
    let managed = read_managed_hook_config(env);
    let warning = managed.warning.clone();
    let enabled = (|| {
        if !are_hooks_enabled(env, &managed) {
            return false;
        }
        let id = normalize_id(hook_id);
        if id.is_empty() {
            return true;
        }
        if get_disabled_hook_ids(env).contains(&id) {
            return false;
        }
        let profile = get_hook_profile(env, &managed);
        parse_profiles(profiles).contains(&profile)
    })();
    Gate { enabled, warning }
}

pub fn is_hook_enabled(hook_id: &str, profiles: Option<&str>, env: &Env) -> bool {
    let gate = check_hook(hook_id, profiles, env);
    if let Some(warning) = gate.warning {
        crate::input::stderr_diagnostic(&warning);
    }
    gate.enabled
}

pub fn strip_ansi(value: &str) -> String {
    ANSI.replace_all(value, "").into_owned()
}
