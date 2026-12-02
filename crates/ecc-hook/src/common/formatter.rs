use std::path::{Path, PathBuf};

use crate::common::fs::read_file;
use crate::common::js::Json;
use crate::common::package_manager;
use crate::{root, Env};

const BIOME_CONFIGS: [&str; 2] = ["biome.json", "biome.jsonc"];
const PRETTIER_CONFIGS: [&str; 18] = [
    ".prettierrc",
    ".prettierrc.json",
    ".prettierrc.js",
    ".prettierrc.cjs",
    ".prettierrc.mjs",
    ".prettierrc.yml",
    ".prettierrc.yaml",
    ".prettierrc.toml",
    "prettier.config.js",
    "prettier.config.cjs",
    "prettier.config.mjs",
    ".prettierrc.json5",
    ".prettierrc.ts",
    ".prettierrc.mts",
    ".prettierrc.cts",
    "prettier.config.ts",
    "prettier.config.mts",
    "prettier.config.cts",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Formatter {
    Biome,
    Prettier,
}

impl Formatter {
    fn bin_name(self) -> &'static str {
        match self {
            Formatter::Biome => "biome",
            Formatter::Prettier => "prettier",
        }
    }

    fn pkg_name(self) -> &'static str {
        match self {
            Formatter::Biome => "@biomejs/biome",
            Formatter::Prettier => "prettier",
        }
    }
}

pub struct FormatterBin {
    pub bin: String,
    pub prefix: Vec<String>,
}

pub fn detect_formatter(project_root: &Path) -> Option<Formatter> {
    if BIOME_CONFIGS.iter().any(|c| project_root.join(c).exists()) {
        return Some(Formatter::Biome);
    }
    let pkg_path = project_root.join("package.json");
    if pkg_path.exists() {
        if let Some(Json::Obj(entries)) = read_file(&pkg_path).and_then(|c| Json::parse(&c)) {
            if entries.iter().any(|(k, _)| k == "prettier") {
                return Some(Formatter::Prettier);
            }
        }
    }
    if PRETTIER_CONFIGS
        .iter()
        .any(|c| project_root.join(c).exists())
    {
        return Some(Formatter::Prettier);
    }
    None
}

pub fn find_project_root(start_dir: &Path, env: &Env) -> PathBuf {
    let home = root::home_dir(env);
    let mut dir = start_dir.to_path_buf();
    let mut nearest_package: Option<PathBuf> = None;
    while let Some(parent) = dir.parent().map(Path::to_path_buf) {
        if root::normalize(&dir) == home {
            break;
        }
        if detect_formatter(&dir).is_some() {
            return dir;
        }
        if nearest_package.is_none() && dir.join("package.json").exists() {
            nearest_package = Some(dir.clone());
        }
        if dir.join(".git").exists() {
            break;
        }
        dir = parent;
    }
    nearest_package.unwrap_or_else(|| start_dir.to_path_buf())
}

pub fn resolve_formatter_bin(project_root: &Path, formatter: Formatter, env: &Env) -> FormatterBin {
    let local = project_root
        .join("node_modules")
        .join(".bin")
        .join(formatter.bin_name());
    if local.exists() {
        return FormatterBin {
            bin: local.display().to_string(),
            prefix: Vec::new(),
        };
    }
    let agent_data = root::resolve_agent_data_home(env, &mut String::new());
    let (pm, _) = package_manager::detect(env, project_root, &agent_data);
    let mut parts = package_manager::exec_cmd(&pm).split_whitespace();
    let bin = parts.next().unwrap_or("npx").to_string();
    let mut prefix: Vec<String> = parts.map(str::to_string).collect();
    prefix.push(formatter.pkg_name().to_string());
    FormatterBin { bin, prefix }
}
