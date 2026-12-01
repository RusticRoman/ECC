pub fn process_cwd() -> String {
    std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "/".to_string())
}

fn normalize_segments(
    path: &str,
    allow_above_root: bool,
    is_sep: fn(char) -> bool,
    sep: &str,
) -> String {
    let mut out: Vec<&str> = Vec::new();
    for segment in path.split(is_sep) {
        match segment {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|last| *last != "..") {
                    out.pop();
                } else if allow_above_root {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out.join(sep)
}

pub mod posix {
    use super::{normalize_segments, process_cwd};

    fn is_sep(c: char) -> bool {
        c == '/'
    }

    pub fn is_absolute(path: &str) -> bool {
        path.starts_with('/')
    }

    pub fn resolve(parts: &[&str]) -> String {
        let mut resolved = String::new();
        let mut absolute = false;
        let cwd = process_cwd();
        for part in parts
            .iter()
            .rev()
            .copied()
            .chain(std::iter::once(cwd.as_str()))
        {
            if part.is_empty() {
                continue;
            }
            resolved = format!("{part}/{resolved}");
            if is_absolute(part) {
                absolute = true;
                break;
            }
        }
        let tail = normalize_segments(&resolved, !absolute, is_sep, "/");
        if absolute {
            format!("/{tail}")
        } else if tail.is_empty() {
            ".".to_string()
        } else {
            tail
        }
    }

    pub fn normalize(path: &str) -> String {
        if path.is_empty() {
            return ".".to_string();
        }
        let absolute = is_absolute(path);
        let mut tail = normalize_segments(path, !absolute, is_sep, "/");
        if tail.is_empty() && !absolute {
            tail = ".".to_string();
        }
        if !tail.is_empty() && path.ends_with('/') {
            tail.push('/');
        }
        if absolute {
            format!("/{tail}")
        } else {
            tail
        }
    }

    pub fn join(parts: &[&str]) -> String {
        let joined: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
        if joined.is_empty() {
            return ".".to_string();
        }
        normalize(&joined.join("/"))
    }

    pub fn dirname(path: &str) -> String {
        if path.is_empty() {
            return ".".to_string();
        }
        let chars: Vec<char> = path.chars().collect();
        let has_root = chars[0] == '/';
        let mut end = None;
        let mut matched_slash = true;
        for i in (1..chars.len()).rev() {
            if chars[i] == '/' {
                if !matched_slash {
                    end = Some(i);
                    break;
                }
            } else {
                matched_slash = false;
            }
        }
        match end {
            None if has_root => "/".to_string(),
            None => ".".to_string(),
            Some(1) if has_root => "//".to_string(),
            Some(e) => chars[..e].iter().collect(),
        }
    }

    pub fn extname(path: &str) -> String {
        let chars: Vec<char> = path.chars().collect();
        let mut start_dot: Option<usize> = None;
        let mut start_part = 0;
        let mut end: Option<usize> = None;
        let mut matched_slash = true;
        let mut pre_dot_state = 0;
        for i in (0..chars.len()).rev() {
            let c = chars[i];
            if c == '/' {
                if !matched_slash {
                    start_part = i + 1;
                    break;
                }
                continue;
            }
            if end.is_none() {
                matched_slash = false;
                end = Some(i + 1);
            }
            if c == '.' {
                if start_dot.is_none() {
                    start_dot = Some(i);
                } else if pre_dot_state != 1 {
                    pre_dot_state = 1;
                }
            } else if start_dot.is_some() {
                pre_dot_state = -1;
            }
        }
        match (start_dot, end) {
            (Some(dot), Some(end))
                if pre_dot_state != 0
                    && !(pre_dot_state == 1 && dot + 1 == end && dot == start_part + 1) =>
            {
                chars[dot..end].iter().collect()
            }
            _ => String::new(),
        }
    }
}

pub mod win32 {
    use super::{normalize_segments, process_cwd};

    fn is_sep(c: char) -> bool {
        c == '/' || c == '\\'
    }

    fn is_device_root(c: char) -> bool {
        c.is_ascii_alphabetic()
    }

    struct Root {
        device: String,
        root_end: usize,
        absolute: bool,
    }

    fn parse_root(chars: &[char]) -> Root {
        let len = chars.len();
        let mut root = Root {
            device: String::new(),
            root_end: 0,
            absolute: false,
        };
        if len == 0 {
            return root;
        }
        let code = chars[0];
        if len == 1 {
            if is_sep(code) {
                root.root_end = 1;
                root.absolute = true;
            }
            return root;
        }
        if is_sep(code) {
            root.absolute = true;
            if is_sep(chars[1]) {
                let mut j = 2;
                let mut last = j;
                while j < len && !is_sep(chars[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    let first: String = chars[last..j].iter().collect();
                    last = j;
                    while j < len && is_sep(chars[j]) {
                        j += 1;
                    }
                    if j < len && j != last {
                        last = j;
                        while j < len && !is_sep(chars[j]) {
                            j += 1;
                        }
                        if j == len || j != last {
                            let share: String = chars[last..j].iter().collect();
                            root.device = format!("\\\\{first}\\{share}");
                            root.root_end = j;
                        }
                    }
                }
            } else {
                root.root_end = 1;
            }
        } else if is_device_root(code) && chars[1] == ':' {
            root.device = chars[..2].iter().collect();
            root.root_end = 2;
            if len > 2 && is_sep(chars[2]) {
                root.absolute = true;
                root.root_end = 3;
            }
        }
        root
    }

    pub fn is_absolute(path: &str) -> bool {
        let chars: Vec<char> = path.chars().collect();
        match chars.as_slice() {
            [] => false,
            [first, ..] if is_sep(*first) => true,
            [d, ':', s, ..] => is_device_root(*d) && is_sep(*s),
            _ => false,
        }
    }

    pub fn resolve(parts: &[&str]) -> String {
        let mut resolved_device = String::new();
        let mut resolved_tail = String::new();
        let mut resolved_absolute = false;
        let cwd = process_cwd();
        for part in parts
            .iter()
            .rev()
            .copied()
            .chain(std::iter::once(cwd.as_str()))
        {
            if part.is_empty() {
                continue;
            }
            let chars: Vec<char> = part.chars().collect();
            let root = parse_root(&chars);
            if !root.device.is_empty() {
                if !resolved_device.is_empty() {
                    if root.device.to_lowercase() != resolved_device.to_lowercase() {
                        continue;
                    }
                } else {
                    resolved_device = root.device.clone();
                }
            }
            if resolved_absolute {
                if !resolved_device.is_empty() {
                    break;
                }
            } else {
                let rest: String = chars[root.root_end..].iter().collect();
                resolved_tail = format!("{rest}\\{resolved_tail}");
                resolved_absolute = root.absolute;
                if root.absolute && !resolved_device.is_empty() {
                    break;
                }
            }
        }
        let tail = normalize_segments(&resolved_tail, !resolved_absolute, is_sep, "\\");
        if resolved_absolute {
            format!("{resolved_device}\\{tail}")
        } else {
            let out = format!("{resolved_device}{tail}");
            if out.is_empty() {
                ".".to_string()
            } else {
                out
            }
        }
    }
}
