use std::path::Path;

use serde_json::Value;

use crate::common::fs::read_file;
use crate::Env;

pub const PACKAGE_MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];
const LOCK_FILES: &[(&str, &[&str])] = &[
    ("pnpm", &["pnpm-lock.yaml"]),
    ("bun", &["bun.lock", "bun.lockb"]),
    ("yarn", &["yarn.lock"]),
    ("npm", &["package-lock.json", "npm-shrinkwrap.json"]),
];

fn supported_pm(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|v| PACKAGE_MANAGERS.contains(v))
        .map(str::to_string)
}

fn read_json(path: &Path) -> Option<Value> {
    read_file(path)
        .filter(|c| !c.is_empty())
        .and_then(|c| crate::common::js::from_json_str(&c).ok())
}

pub fn detect(env: &Env, dir: &Path, agent_data: &Path) -> (String, &'static str) {
    if let Some(name) = env
        .get("CLAUDE_PACKAGE_MANAGER")
        .filter(|v| PACKAGE_MANAGERS.contains(&v.as_str()))
    {
        return (name.clone(), "environment");
    }
    let project = read_json(&dir.join(".claude").join("package-manager.json"));
    if let Some(name) = supported_pm(project.as_ref().and_then(|v| v.get("packageManager"))) {
        return (name, "project-config");
    }
    let pkg = read_json(&dir.join("package.json"));
    if let Some(Value::String(spec)) = pkg.as_ref().and_then(|v| v.get("packageManager")) {
        let name = spec.split('@').next().unwrap_or("");
        if PACKAGE_MANAGERS.contains(&name) {
            return (name.to_string(), "package.json");
        }
    }
    for (name, files) in LOCK_FILES {
        if files.iter().any(|f| dir.join(f).exists()) {
            return (name.to_string(), "lock-file");
        }
    }
    let global = read_json(&agent_data.join("package-manager.json"));
    if let Some(name) = supported_pm(global.as_ref().and_then(|v| v.get("packageManager"))) {
        return (name, "global-config");
    }
    ("npm".to_string(), "default")
}

pub fn exec_cmd(name: &str) -> &'static str {
    match name {
        "pnpm" => "pnpm dlx",
        "yarn" => "yarn dlx",
        "bun" => "bunx",
        _ => "npx",
    }
}
