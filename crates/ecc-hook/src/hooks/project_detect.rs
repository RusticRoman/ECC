use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use regex::Regex;
use serde_json::Value;

const LANGUAGE_RULES: &[(&str, &[&str], &[&str])] = &[
    (
        "python",
        &[
            "requirements.txt",
            "pyproject.toml",
            "setup.py",
            "setup.cfg",
            "Pipfile",
            "poetry.lock",
        ],
        &[".py"],
    ),
    (
        "typescript",
        &["tsconfig.json", "tsconfig.build.json"],
        &[".ts", ".tsx"],
    ),
    (
        "javascript",
        &["package.json", "jsconfig.json"],
        &[".js", ".jsx", ".mjs"],
    ),
    ("golang", &["go.mod", "go.sum"], &[".go"]),
    ("rust", &["Cargo.toml", "Cargo.lock"], &[".rs"]),
    ("ruby", &["Gemfile", "Gemfile.lock", "Rakefile"], &[".rb"]),
    (
        "java",
        &["pom.xml", "build.gradle", "build.gradle.kts"],
        &[".java"],
    ),
    ("c", &[], &[".c"]),
    ("csharp", &[], &[".cs", ".csproj", ".sln"]),
    ("fsharp", &[], &[".fs", ".fsx", ".fsproj"]),
    ("swift", &["Package.swift"], &[".swift"]),
    ("kotlin", &[], &[".kt", ".kts"]),
    ("elixir", &["mix.exs"], &[".ex", ".exs"]),
    ("php", &["composer.json", "composer.lock"], &[".php"]),
    ("dart", &["pubspec.yaml", "pubspec.lock"], &[".dart"]),
];

const FRAMEWORK_RULES: &[(&str, &str, &[&str], &[&str])] = &[
    ("django", "python", &["manage.py"], &["django"]),
    ("fastapi", "python", &[], &["fastapi"]),
    ("flask", "python", &[], &["flask"]),
    (
        "nextjs",
        "typescript",
        &["next.config.js", "next.config.mjs", "next.config.ts"],
        &["next"],
    ),
    ("react", "typescript", &[], &["react"]),
    ("vue", "typescript", &["vue.config.js"], &["vue"]),
    (
        "angular",
        "typescript",
        &["angular.json"],
        &["@angular/core"],
    ),
    ("svelte", "typescript", &["svelte.config.js"], &["svelte"]),
    ("express", "javascript", &[], &["express"]),
    (
        "nestjs",
        "typescript",
        &["nest-cli.json"],
        &["@nestjs/core"],
    ),
    (
        "remix",
        "typescript",
        &[],
        &["@remix-run/node", "@remix-run/react"],
    ),
    (
        "astro",
        "typescript",
        &["astro.config.mjs", "astro.config.ts"],
        &["astro"],
    ),
    (
        "nuxt",
        "typescript",
        &["nuxt.config.js", "nuxt.config.ts"],
        &["nuxt"],
    ),
    ("electron", "typescript", &[], &["electron"]),
    ("rails", "ruby", &["config/routes.rb", "bin/rails"], &[]),
    ("gin", "golang", &[], &["github.com/gin-gonic/gin"]),
    ("echo", "golang", &[], &["github.com/labstack/echo"]),
    ("actix", "rust", &[], &["actix-web"]),
    ("axum", "rust", &[], &["axum"]),
    (
        "spring",
        "java",
        &[],
        &["spring-boot", "org.springframework"],
    ),
    ("laravel", "php", &["artisan"], &["laravel/framework"]),
    (
        "symfony",
        "php",
        &["symfony.lock"],
        &["symfony/framework-bundle"],
    ),
    ("phoenix", "elixir", &[], &["phoenix"]),
    ("flutter", "dart", &[], &[]),
];

const FRONTEND: &[&str] = &[
    "react", "vue", "angular", "svelte", "nextjs", "nuxt", "astro", "remix",
];
const BACKEND: &[&str] = &[
    "django", "fastapi", "flask", "express", "nestjs", "rails", "spring", "laravel", "phoenix",
    "gin", "echo", "actix", "axum",
];

pub struct ProjectInfo {
    pub languages: Vec<String>,
    pub frameworks: Vec<String>,
    pub primary: String,
    pub project_dir: String,
}

impl ProjectInfo {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"languages\":{},\"frameworks\":{},\"primary\":{},\"projectDir\":{}}}",
            Value::from(self.languages.clone()),
            Value::from(self.frameworks.clone()),
            Value::from(self.primary.clone()),
            Value::from(self.project_dir.clone())
        )
    }
}

pub fn ext_name(name: &str) -> &str {
    match name.rfind('.') {
        Some(0) | None => "",
        Some(_) if name == ".." => "",
        Some(i) => &name[i..],
    }
}

pub fn root_file_extensions(dir: &Path) -> BTreeSet<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return BTreeSet::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|e| ext_name(&e.file_name().to_string_lossy()).to_string())
        .collect()
}

fn read(dir: &Path, name: &str) -> Option<String> {
    let path = dir.join(name);
    if !path.exists() {
        return None;
    }
    fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn json_keys(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Object(map)) => map.keys().cloned().collect(),
        Some(Value::Array(items)) => (0..items.len()).map(|i| i.to_string()).collect(),
        Some(Value::String(s)) => (0..s.encode_utf16().count())
            .map(|i| i.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

fn json_deps(dir: &Path, file: &str, keys: &[&str]) -> Vec<String> {
    let Some(content) = read(dir, file) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&content) else {
        return Vec::new();
    };
    if value.is_null() {
        return Vec::new();
    }
    keys.iter()
        .flat_map(|k| json_keys(value.get(*k).filter(|v| truthy(v))))
        .collect()
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn dep_name(line: &str) -> String {
    line.split(|c: char| c.is_whitespace() || ">=<!~@[;".contains(c))
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

fn python_deps(dir: &Path) -> Vec<String> {
    let mut deps = Vec::new();
    if let Some(content) = read(dir, "requirements.txt") {
        for line in content.split('\n') {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
                continue;
            }
            let name = dep_name(trimmed);
            if !name.is_empty() && !name.starts_with("git+") && !name.contains("://") {
                deps.push(name);
            }
        }
    }
    if let Some(content) = read(dir, "pyproject.toml") {
        for dependency in toml_dependency_array(&content) {
            let name = dep_name(&dependency);
            if !name.is_empty() {
                deps.push(name);
            }
        }
    }
    deps
}

fn starts_with_at(chars: &[char], index: usize, needle: &[char]) -> bool {
    chars.len() >= index + needle.len() && chars[index..index + needle.len()] == *needle
}

fn toml_quoted(chars: &[char], start: usize) -> Option<(String, usize)> {
    let quote = chars[start];
    let triple = [quote; 3];
    let delimiter: &[char] = if starts_with_at(chars, start, &triple) {
        &triple
    } else {
        &triple[..1]
    };
    let multiline = delimiter.len() == 3;
    let mut index = start + delimiter.len();
    if multiline && starts_with_at(chars, index, &['\r', '\n']) {
        index += 2;
    } else if multiline && chars.get(index) == Some(&'\n') {
        index += 1;
    }
    let mut value_start = index;
    let mut value = String::new();
    while index < chars.len() {
        if quote == '"' && chars[index] == '\\' {
            if multiline {
                if let Some(end) = continuation(chars, index) {
                    value.extend(&chars[value_start..index]);
                    index = end;
                    value_start = index;
                    continue;
                }
            }
            index += 2;
            continue;
        }
        if starts_with_at(chars, index, delimiter) {
            let mut end = index + delimiter.len();
            if multiline {
                while end < index + 5 && chars.get(end) == Some(&quote) {
                    end += 1;
                }
            }
            value.extend(&chars[value_start..end - delimiter.len()]);
            return Some((value, end));
        }
        if !multiline && (chars[index] == '\n' || chars[index] == '\r') {
            return None;
        }
        index += 1;
    }
    None
}

fn continuation(chars: &[char], index: usize) -> Option<usize> {
    let mut i = index + 1;
    while matches!(chars.get(i), Some(' ' | '\t')) {
        i += 1;
    }
    if chars.get(i) == Some(&'\r') {
        i += 1;
    }
    if chars.get(i) != Some(&'\n') {
        return None;
    }
    i += 1;
    while matches!(chars.get(i), Some(' ' | '\t' | '\r' | '\n')) {
        i += 1;
    }
    Some(i)
}

fn dependency_key(chars: &[char], index: usize) -> Option<usize> {
    let key: Vec<char> = "dependencies".chars().collect();
    if !starts_with_at(chars, index, &key) {
        return None;
    }
    let mut i = index + key.len();
    while chars.get(i).is_some_and(|c| is_js_space(*c)) {
        i += 1;
    }
    if chars.get(i) != Some(&'=') {
        return None;
    }
    i += 1;
    while chars.get(i).is_some_and(|c| is_js_space(*c)) {
        i += 1;
    }
    (chars.get(i) == Some(&'[')).then_some(i + 1)
}

fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

fn toml_dependency_array(content: &str) -> Vec<String> {
    let chars: Vec<char> = content.chars().collect();
    let mut values: Option<Vec<String>> = None;
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if character == '#' {
            match chars[index..].iter().position(|c| *c == '\n') {
                Some(offset) => {
                    index += offset + 1;
                    continue;
                }
                None => break,
            }
        }
        if character == '"' || character == '\'' {
            let Some((value, end)) = toml_quoted(&chars, index) else {
                return Vec::new();
            };
            if let Some(list) = values.as_mut() {
                list.push(value);
            }
            index = end;
            continue;
        }
        if values.is_none() && character == 'd' {
            let prev = index.checked_sub(1).map(|i| chars[i]);
            let word = prev.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if !word {
                if let Some(end) = dependency_key(&chars, index) {
                    values = Some(Vec::new());
                    index = end;
                    continue;
                }
            }
        }
        if values.is_some() && character == '[' {
            return Vec::new();
        }
        if values.is_some() && character == ']' {
            return values.unwrap_or_default();
        }
        index += 1;
    }
    Vec::new()
}

fn decode_go_quoted(value: &str) -> Option<String> {
    let chars: Vec<char> = value.chars().collect();
    let mut bytes = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\r' || c == '\n' {
            return None;
        }
        if c != '\\' {
            let mut buf = [0u8; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            i += 1;
            continue;
        }
        let next = *chars.get(i + 1)?;
        let simple = match next {
            'a' => Some(0x07),
            'b' => Some(0x08),
            'f' => Some(0x0c),
            'n' => Some(b'\n'),
            'r' => Some(b'\r'),
            't' => Some(b'\t'),
            'v' => Some(0x0b),
            '\\' => Some(b'\\'),
            '"' => Some(b'"'),
            _ => None,
        };
        if let Some(byte) = simple {
            bytes.push(byte);
            i += 2;
            continue;
        }
        let (len, radix, is_byte) = match next {
            '0'..='7' => (3, 8, true),
            'x' => (2, 16, true),
            'u' => (4, 16, false),
            'U' => (8, 16, false),
            _ => return None,
        };
        let start = if radix == 8 { i + 1 } else { i + 2 };
        let digits: String = chars.get(start..start + len)?.iter().collect();
        if !digits.chars().all(|d| d.is_digit(radix)) {
            return None;
        }
        let code = u32::from_str_radix(&digits, radix).ok()?;
        if is_byte {
            if code > 255 {
                return None;
            }
            bytes.push(code as u8);
        } else {
            let ch = char::from_u32(code)?;
            let mut buf = [0u8; 4];
            bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        }
        i = start + len;
    }
    String::from_utf8(bytes).ok()
}

fn go_deps(dir: &Path) -> Vec<String> {
    let Some(content) = read(dir, "go.mod") else {
        return Vec::new();
    };
    let requirement =
        Regex::new(r#"^(?:"((?:[^"\\]|\\.)+)"[ \t]*|([^"'`\s]+)[ \t]+)\S+"#).expect("regex");
    let mut deps = Vec::new();
    let mut in_block = false;
    for raw in content.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let line = raw.split("//").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line == ")" && in_block {
            in_block = false;
            continue;
        }
        let directive = line.strip_prefix("require").and_then(|rest| {
            if rest.starts_with(char::is_whitespace) {
                let body = rest.trim_start();
                (!body.is_empty()).then_some(body)
            } else if rest.starts_with('(') {
                Some(rest)
            } else {
                None
            }
        });
        if directive == Some("(") {
            in_block = true;
            continue;
        }
        if directive.is_none() && !in_block {
            continue;
        }
        let Some(caps) = requirement.captures(directive.unwrap_or(line)) else {
            continue;
        };
        let module = match caps.get(1) {
            Some(quoted) => decode_go_quoted(quoted.as_str()),
            None => caps.get(2).map(|m| m.as_str().to_string()),
        };
        if let Some(module) = module.filter(|m| !m.is_empty()) {
            deps.push(module);
        }
    }
    deps
}

fn rust_deps(dir: &Path) -> Vec<String> {
    let Some(content) = read(dir, "Cargo.toml") else {
        return Vec::new();
    };
    let key = Regex::new(r"^([a-zA-Z0-9_-]+)\s*=").expect("regex");
    let mut deps = Vec::new();
    let mut pos = 0;
    while pos < content.len() {
        let rest = &content[pos..];
        let found = [rest.find("[dependencies]"), rest.find("[dev-dependencies]")]
            .into_iter()
            .flatten()
            .min();
        let Some(start) = found else { break };
        let start = pos + start;
        let header_end = content[start..]
            .find(']')
            .map(|i| start + i + 1)
            .unwrap_or(content.len());
        let end = content[header_end..]
            .find("\n[")
            .map(|i| header_end + i)
            .unwrap_or(content.len());
        for line in content[start..end].split('\n') {
            if line.starts_with('[') {
                continue;
            }
            if let Some(caps) = key.captures(line) {
                deps.push(caps[1].to_string());
            }
        }
        pos = if end > start { end } else { start + 1 };
    }
    deps
}

fn elixir_deps(dir: &Path) -> Vec<String> {
    let Some(content) = read(dir, "mix.exs") else {
        return Vec::new();
    };
    Regex::new(r"\{:(\w+)")
        .expect("regex")
        .captures_iter(&content)
        .map(|c| c[1].to_string())
        .collect()
}

fn yaml_scalar(value: &str) -> &str {
    let value = value.split(" #").next().unwrap_or("").trim();
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value)
}

fn flutter_flow(value: &str) -> bool {
    let Some(inner) = value
        .trim()
        .strip_prefix('{')
        .and_then(|v| v.strip_suffix('}'))
    else {
        return false;
    };
    inner.split(',').any(|pair| {
        pair.split_once(':')
            .is_some_and(|(k, v)| yaml_scalar(k) == "sdk" && yaml_scalar(v) == "flutter")
    })
}

fn has_flutter_sdk(dir: &Path) -> bool {
    let Some(content) = read(dir, "pubspec.yaml") else {
        return false;
    };
    let indent = |l: &str| l.len() - l.trim_start_matches(' ').len();
    let mut section = false;
    let mut flutter_indent: Option<usize> = None;
    let mut child_indent: Option<usize> = None;
    for raw in content.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let level = indent(line);
        if level == 0 {
            section = matches!(
                trimmed.split_once(':').map(|(k, _)| yaml_scalar(k)),
                Some("dependencies" | "dev_dependencies")
            );
            flutter_indent = None;
            child_indent = None;
            continue;
        }
        if !section {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        match flutter_indent {
            Some(fi) if level > fi => {
                let ci = *child_indent.get_or_insert(level);
                if level == ci && yaml_scalar(key) == "sdk" && yaml_scalar(value) == "flutter" {
                    return true;
                }
            }
            _ => {
                flutter_indent = None;
                child_indent = None;
                if yaml_scalar(key) == "flutter" {
                    if flutter_flow(value) {
                        return true;
                    }
                    flutter_indent = Some(level);
                }
            }
        }
    }
    false
}

fn dep_matches(deps: &[String], keys: &[&str]) -> bool {
    keys.iter().any(|key| {
        let k = key.to_lowercase();
        deps.iter().any(|dep| {
            let d = dep.to_lowercase();
            if !d.starts_with(&k) {
                return false;
            }
            d.len() == k.len() || matches!(d.as_bytes()[k.len()], b'/' | b'.' | b'_' | b'-')
        })
    })
}

pub fn detect_project_type(project_dir: &Path) -> ProjectInfo {
    let mut languages: Vec<String> = Vec::new();
    let exts = root_file_extensions(project_dir);
    for (language, markers, extensions) in LANGUAGE_RULES {
        let has_marker = markers.iter().any(|m| project_dir.join(m).exists());
        let has_ext = extensions.iter().any(|e| exts.contains(*e));
        if has_marker || has_ext {
            languages.push(language.to_string());
        }
    }
    if languages.iter().any(|l| l == "typescript") {
        languages.retain(|l| l != "javascript");
    }
    let npm = json_deps(
        project_dir,
        "package.json",
        &["dependencies", "devDependencies"],
    );
    let py = python_deps(project_dir);
    let go = go_deps(project_dir);
    let rust = rust_deps(project_dir);
    let composer = json_deps(project_dir, "composer.json", &["require", "require-dev"]);
    let elixir = elixir_deps(project_dir);
    let mut frameworks: Vec<String> = Vec::new();
    for (framework, language, markers, keys) in FRAMEWORK_RULES {
        let has_marker = markers.iter().any(|m| project_dir.join(m).exists());
        let deps: &[String] = match *language {
            "python" => &py,
            "typescript" | "javascript" => &npm,
            "golang" => &go,
            "rust" => &rust,
            "php" => &composer,
            "elixir" => &elixir,
            _ => &[],
        };
        let has_dep = !keys.is_empty() && dep_matches(deps, keys);
        let has_custom = *framework == "flutter" && has_flutter_sdk(project_dir);
        if has_marker || has_dep || has_custom {
            frameworks.push(framework.to_string());
        }
    }
    let mut primary = frameworks
        .first()
        .or(languages.first())
        .cloned()
        .unwrap_or_else(|| "unknown".to_string());
    let frontend = frameworks.iter().any(|f| FRONTEND.contains(&f.as_str()));
    let backend = frameworks.iter().any(|f| BACKEND.contains(&f.as_str()));
    if frontend && backend {
        primary = "fullstack".to_string();
    }
    ProjectInfo {
        languages,
        frameworks,
        primary,
        project_dir: project_dir.display().to_string(),
    }
}
