use regex::Regex;

use crate::common::js::{js_trim, Json};
use crate::common::node_path::{posix, process_cwd, win32};
use crate::gateguard::target_class::{is_windows_path, real_location_of};
use crate::Env;

pub fn normalize_for_match(value: &str) -> String {
    value.replace('\\', "/").to_lowercase()
}

fn exempt_glob_regex(glob: &str) -> Option<Regex> {
    let chars: Vec<char> = glob.chars().collect();
    let mut source = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '*' && chars.get(i + 1) == Some(&'*') {
            i += 1;
            if chars.get(i + 1) == Some(&'/') {
                source.push_str("(?:.*/)?");
                i += 1;
            } else {
                source.push_str(".*");
            }
        } else if c == '*' {
            source.push_str("[^/]*");
        } else if c == '?' {
            source.push_str("[^/]");
        } else {
            source.push_str(&regex::escape(&c.to_string()));
        }
        i += 1;
    }
    Regex::new(&format!("^{source}$")).ok()
}

struct Matcher {
    written: String,
    regex: Regex,
    absolute: bool,
}

fn matchers(env: &Env) -> Vec<Matcher> {
    let raw = env
        .get("GATEGUARD_EXEMPT_GLOBS")
        .map(String::as_str)
        .unwrap_or("");
    raw.split(',')
        .map(|s| js_trim(s).replace('\\', "/"))
        .filter(|s| !s.is_empty())
        .filter_map(|written| {
            let glob = normalize_for_match(&written);
            let regex = exempt_glob_regex(&glob)?;
            let absolute = posix::is_absolute(&glob) || win32::is_absolute(&glob);
            Some(Matcher {
                written,
                regex,
                absolute,
            })
        })
        .collect()
}

fn split_segments(path: &str, is_win: bool) -> Vec<String> {
    let path = if is_win {
        path.replace('/', "\\")
    } else {
        path.to_string()
    };
    let sep = if is_win { '\\' } else { '/' };
    path.split(sep)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn resolve(is_win: bool, parts: &[&str]) -> String {
    if is_win {
        win32::resolve(parts)
    } else {
        posix::resolve(parts)
    }
}

fn is_absolute(is_win: bool, path: &str) -> bool {
    if is_win {
        win32::is_absolute(path)
    } else {
        posix::is_absolute(path)
    }
}

fn relative(is_win: bool, from: &str, to: &str) -> String {
    let from = resolve(is_win, &[from]);
    let to = resolve(is_win, &[to]);
    let same = |a: &str, b: &str| {
        if is_win {
            a.to_lowercase() == b.to_lowercase()
        } else {
            a == b
        }
    };
    if same(&from, &to) {
        return String::new();
    }
    let f = split_segments(&from, is_win);
    let t = split_segments(&to, is_win);
    if is_win
        && !same(
            f.first().map_or("", String::as_str),
            t.first().map_or("", String::as_str),
        )
    {
        return to;
    }
    let common = f.iter().zip(&t).take_while(|(a, b)| same(a, b)).count();
    let sep = if is_win { "\\" } else { "/" };
    let mut parts: Vec<String> = vec!["..".to_string(); f.len() - common];
    parts.extend(t[common..].iter().cloned());
    parts.join(sep)
}

fn matches_exempt_glob(
    matchers: &[Matcher],
    target: &str,
    root: &str,
    is_win: bool,
    absolute_regex_for: &dyn Fn(&Matcher) -> Option<Regex>,
) -> bool {
    let rel = relative(is_win, root, target);
    let sep = if is_win { "..\\" } else { "../" };
    let contained = rel != ".." && !rel.starts_with(sep) && !is_absolute(is_win, &rel);
    matchers.iter().any(|m| {
        if !m.absolute {
            return contained && m.regex.is_match(&normalize_for_match(&rel));
        }
        absolute_regex_for(m).is_some_and(|r| r.is_match(&normalize_for_match(target)))
    })
}

fn real_absolute_glob_regex(glob: &str, is_win: bool) -> Option<Regex> {
    let segments: Vec<&str> = glob.split('/').collect();
    let literal = segments
        .iter()
        .position(|s| s.contains(['*', '?']))
        .unwrap_or(segments.len() - 1);
    let mut prefix = segments[..literal].join("/");
    if prefix.is_empty() {
        prefix = "/".to_string();
    }
    let native = if is_win {
        prefix.replace('/', "\\")
    } else {
        prefix
    };
    let real = real_location_of(&native, is_win)?;
    let real = real.strip_suffix(['\\', '/']).unwrap_or(&real).to_string();
    let rest = segments[literal..].join("/");
    exempt_glob_regex(&normalize_for_match(&format!("{real}/{rest}")))
}

pub fn is_exempt_path(file_path: &str, data: &Json, env: &Env) -> bool {
    let root = match env.get("CLAUDE_PROJECT_DIR").filter(|v| !v.is_empty()) {
        Some(dir) => dir.clone(),
        None => match data.get("cwd").filter(|v| v.truthy()) {
            Some(Json::Str(s)) => s.clone(),
            Some(_) => return false,
            None => process_cwd(),
        },
    };
    let is_win = is_windows_path(&root);
    if !is_absolute(is_win, &root) {
        return false;
    }
    let list = matchers(env);
    let target = resolve(is_win, &[&root, file_path]);
    if !matches_exempt_glob(&list, &target, &root, is_win, &|m| Some(m.regex.clone())) {
        return false;
    }
    if is_win != cfg!(windows) {
        return true;
    }
    let Some(real_target) = real_location_of(&target, is_win) else {
        return false;
    };
    if real_target == target {
        return true;
    }
    let real_root = real_location_of(&root, is_win).unwrap_or(root);
    let normalized = normalize_for_match(&real_target);
    matches_exempt_glob(&list, &real_target, &real_root, is_win, &|m| {
        if m.regex.is_match(&normalized) {
            Some(m.regex.clone())
        } else {
            real_absolute_glob_regex(&m.written, is_win)
        }
    })
}
