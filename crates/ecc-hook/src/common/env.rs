use std::path::PathBuf;

use crate::common::js::js_trim;
use crate::Env;

pub const ON: [&str; 4] = ["1", "true", "yes", "on"];
pub const OFF: [&str; 4] = ["0", "false", "no", "off"];
pub const ENABLE: [&str; 6] = ["1", "true", "on", "enabled", "enable", "yes"];
pub const DISABLE: [&str; 5] = ["0", "false", "off", "disabled", "disable"];

pub fn env_is(value: Option<&str>, words: &[&str]) -> bool {
    let word = js_trim(value.unwrap_or("")).to_lowercase();
    words.contains(&word.as_str())
}

pub fn var_is(env: &Env, name: &str, words: &[&str]) -> bool {
    env_is(env.get(name).map(String::as_str), words)
}

pub fn env_choice(value: Option<&str>, on: &[&str], off: &[&str], default: bool) -> bool {
    if env_is(value, on) {
        true
    } else if env_is(value, off) {
        false
    } else {
        default
    }
}

pub fn is_truthy_flag(value: Option<&str>) -> bool {
    matches!(
        value.map(|v| v.to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes")
    )
}

pub fn truthy_var(env: &Env, name: &str) -> bool {
    is_truthy_flag(env.get(name).map(String::as_str))
}

pub fn first_trimmed(env: &Env, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|k| env.get(*k))
        .map(|v| v.trim())
        .find(|v| !v.is_empty())
        .map(str::to_string)
}

pub fn env_plugin_root(env: &Env) -> Option<PathBuf> {
    first_trimmed(env, &["CLAUDE_PLUGIN_ROOT", "ECC_PLUGIN_ROOT"]).map(PathBuf::from)
}
