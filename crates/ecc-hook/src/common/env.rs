use crate::common::js::js_trim;
use crate::Env;

pub const ON: [&str; 4] = ["1", "true", "yes", "on"];
pub const OFF: [&str; 4] = ["0", "false", "no", "off"];

pub fn env_is(value: Option<&str>, words: &[&str]) -> bool {
    let word = js_trim(value.unwrap_or("")).to_lowercase();
    words.contains(&word.as_str())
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
