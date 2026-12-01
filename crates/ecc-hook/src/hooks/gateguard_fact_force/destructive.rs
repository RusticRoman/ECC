use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use crate::common::js::{is_js_space, is_line_terminator, js_trim, utf16_len};
use crate::common::js_regex::JsRegex;
use crate::common::shell::{
    expansion_budget, extract_brace_groups, extract_subshell_groups, outer_command_substitutions,
};
use crate::gateguard::heredoc::strip_heredoc_bodies;
use crate::gateguard::powershell_destructive::classify_powershell_destructive_command;
use crate::gateguard::shell_segments::{command_basename, quote_aware_segments_with_time};
use crate::Env;

const DESTRUCTIVE_SQL_SOURCE: &str = r"\b(drop\s+(?:table|database|schema)|delete\s+from|truncate|alter\s+table\b[^;]*?\bdrop\s+column)\b";
const BASH_COMPATIBLE_FINDING: &str = "gateguard.bash-compatible-destructive";

fn destructive_sql(text: &str) -> bool {
    static RE: OnceLock<JsRegex> = OnceLock::new();
    RE.get_or_init(|| JsRegex::new(DESTRUCTIVE_SQL_SOURCE, true).expect("destructive sql regex"))
        .is_match(text)
        .unwrap_or(false)
}

type ExtraCache = Option<(String, Option<Arc<JsRegex>>)>;

fn extra_destructive_regex(env: &Env) -> Option<Arc<JsRegex>> {
    static CACHE: Mutex<ExtraCache> = Mutex::new(None);
    let raw = env
        .get("GATEGUARD_BASH_EXTRA_DESTRUCTIVE")
        .map(String::as_str)
        .unwrap_or("");
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((key, regex)) = cache.as_ref() {
        if key == raw {
            return regex.clone();
        }
    }
    let regex = if raw.is_empty() {
        None
    } else {
        match JsRegex::new(raw, true) {
            Ok(regex) => Some(Arc::new(regex)),
            Err(err) => {
                eprintln!(
                    "[gateguard-fact-force] ignoring invalid GATEGUARD_BASH_EXTRA_DESTRUCTIVE regex: Invalid regular expression: /{raw}/i: {err:?}"
                );
                None
            }
        }
    };
    *cache = Some((raw.to_string(), regex.clone()));
    regex
}

fn replace_all(input: &str, matcher: impl Fn(&[char], usize) -> Option<(usize, String)>) -> String {
    let s: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < s.len() {
        if let Some((end, replacement)) = matcher(&s, i) {
            out.push_str(&replacement);
            i = end;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

fn escaped_quote_end(s: &[char], start: usize, quote: char) -> Option<usize> {
    if s[start] != quote {
        return None;
    }
    let mut i = start + 1;
    while i < s.len() {
        let c = s[i];
        if c == quote {
            return Some(i + 1);
        }
        if c == '\\' {
            match s.get(i + 1) {
                Some(next) if !is_line_terminator(*next) => i += 2,
                _ => return None,
            }
            continue;
        }
        i += 1;
    }
    None
}

fn strip_quoted_strings(input: &str) -> String {
    let single = replace_all(input, |s, i| {
        escaped_quote_end(s, i, '\'').map(|end| (end, "''".to_string()))
    });
    replace_all(&single, |s, i| {
        escaped_quote_end(s, i, '"').map(|end| (end, "\"\"".to_string()))
    })
}

fn explode_subshells(input: &str) -> String {
    let mut out = input.to_string();
    for _ in 0..4 {
        let before = out.clone();
        out = replace_all(&out, |s, i| {
            if s[i] != '$' || s.get(i + 1) != Some(&'(') {
                return None;
            }
            let mut j = i + 2;
            while j < s.len() && !matches!(s[j], '(' | ')' | '`') {
                j += 1;
            }
            (s.get(j) == Some(&')')).then(|| {
                (
                    j + 1,
                    format!(";{};", s[i + 2..j].iter().collect::<String>()),
                )
            })
        });
        out = replace_all(&out, |s, i| {
            if s[i] != '`' {
                return None;
            }
            let j = i + 1 + s[i + 1..].iter().position(|c| *c == '`')?;
            Some((
                j + 1,
                format!(";{};", s[i + 1..j].iter().collect::<String>()),
            ))
        });
        if out == before {
            break;
        }
    }
    out
}

fn strip_segment_comment(segment: &str) -> String {
    let s: Vec<char> = segment.chars().collect();
    let Some(start) = (0..s.len()).find(|&j| s[j] == '#' && (j == 0 || is_js_space(s[j - 1])))
    else {
        return segment.to_string();
    };
    let end = (start..s.len())
        .find(|&k| is_line_terminator(s[k]))
        .unwrap_or(s.len());
    s[..start].iter().chain(&s[end..]).collect()
}

fn split_command_segments(input: &str) -> Vec<String> {
    explode_subshells(&strip_quoted_strings(input))
        .split([';', '|', '&'])
        .map(|segment| js_trim(&strip_segment_comment(segment)).to_string())
        .filter(|segment| !segment.is_empty())
        .collect()
}

fn tokenize(segment: &str) -> Vec<String> {
    segment
        .split(is_js_space)
        .filter(|token| !token.is_empty())
        .map(String::from)
        .collect()
}

pub fn tokenize_allowlisted_shell_words(input: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            continue;
        }
        if is_js_space(ch) {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }
    if escaped {
        current.push('\\');
    }
    if quote.is_some() {
        return None;
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    Some(tokens)
}

const SHELL_WRAPPERS: [&str; 5] = ["sh", "bash", "zsh", "dash", "ksh"];

const SQL_CLIENT_COMMANDS: [&str; 12] = [
    "psql", "postgres", "mysql", "mariadb", "sqlite3", "sqlite", "sqlcmd", "isql", "pgcli",
    "mycli", "duckdb", "bq",
];

fn find_chars(s: &[char], from: usize, pattern: &[char]) -> Option<usize> {
    if pattern.len() > s.len() {
        return None;
    }
    (from..=s.len() - pattern.len()).find(|&k| s[k..k + pattern.len()] == *pattern)
}

fn sql_single_literal_end(s: &[char], start: usize) -> Option<usize> {
    if s[start] != '\'' {
        return None;
    }
    let mut i = start + 1;
    let mut last_pair: Option<usize> = None;
    loop {
        if i >= s.len() {
            return last_pair.map(|p| p + 1);
        }
        if s[i] != '\'' {
            i += 1;
            continue;
        }
        if s.get(i + 1) == Some(&'\'') {
            last_pair = Some(i);
            i += 2;
            continue;
        }
        return Some(i + 1);
    }
}

fn sql_dollar_block_end(s: &[char], start: usize) -> Option<usize> {
    if s[start] != '$' {
        return None;
    }
    let next = *s.get(start + 1)?;
    let tag_end = if next.is_ascii_alphabetic() || next == '_' {
        let mut j = start + 2;
        while j < s.len() && (s[j].is_ascii_alphanumeric() || s[j] == '_') {
            j += 1;
        }
        if s.get(j) != Some(&'$') {
            return None;
        }
        j + 1
    } else if next == '$' {
        start + 2
    } else {
        return None;
    };
    let tag = &s[start..tag_end];
    find_chars(s, tag_end, tag).map(|k| k + tag.len())
}

fn strip_sql_literals(input: &str) -> String {
    let single = replace_all(input, |s, i| {
        sql_single_literal_end(s, i).map(|end| (end, "''".to_string()))
    });
    let double = replace_all(&single, |s, i| {
        escaped_quote_end(s, i, '"').map(|end| (end, "\"\"".to_string()))
    });
    replace_all(&double, |s, i| {
        sql_dollar_block_end(s, i).map(|end| (end, "$$".to_string()))
    })
}

struct PrivilegeGrammar {
    value_flags: &'static [&'static str],
    boolean_letters: &'static str,
    non_exec_flags: &'static [&'static str],
}

const SUDO: PrivilegeGrammar = PrivilegeGrammar {
    value_flags: &[
        "-u",
        "--user",
        "-g",
        "--group",
        "-U",
        "--other-user",
        "-p",
        "--prompt",
        "-C",
        "--close-from",
        "-D",
        "--chdir",
        "-h",
        "--host",
        "-r",
        "--role",
        "-t",
        "--type",
        "-T",
        "--command-timeout",
        "-R",
        "--chroot",
        "-a",
        "--auth-type",
        "-c",
        "--login-class",
    ],
    boolean_letters: "ABbEeHiKklNnPSsVv",
    non_exec_flags: &[
        "-l",
        "--list",
        "-v",
        "--validate",
        "-K",
        "--remove-timestamp",
        "-V",
        "--version",
        "-e",
        "--edit",
        "--help",
    ],
};

const DOAS: PrivilegeGrammar = PrivilegeGrammar {
    value_flags: &["-u", "-C", "-a"],
    boolean_letters: "Lns",
    non_exec_flags: &["-L", "-C"],
};

fn is_non_exec_privilege_option(arg: &str, grammar: &PrivilegeGrammar) -> bool {
    if arg.starts_with("--") {
        let name = arg.split('=').next().unwrap_or(arg);
        return grammar.non_exec_flags.contains(&name);
    }
    for c in arg.chars().skip(1) {
        let name = format!("-{c}");
        if grammar.non_exec_flags.contains(&name.as_str()) {
            return true;
        }
        if grammar.value_flags.contains(&name.as_str()) || !grammar.boolean_letters.contains(c) {
            return false;
        }
    }
    false
}

const SUDO_LONG_OPTIONS: [&str; 31] = [
    "--background",
    "--preserve-env",
    "--edit",
    "--set-home",
    "--login",
    "--remove-timestamp",
    "--list",
    "--preserve-groups",
    "--shell",
    "--other-user",
    "--validate",
    "--askpass",
    "--auth-type",
    "--bell",
    "--close-from",
    "--login-class",
    "--chdir",
    "--group",
    "--help",
    "--host",
    "--reset-timestamp",
    "--no-update",
    "--non-interactive",
    "--prompt",
    "--chroot",
    "--role",
    "--stdin",
    "--command-timeout",
    "--type",
    "--user",
    "--version",
];

fn canonical_sudo_long_option(arg: &str) -> String {
    if !arg.starts_with("--") || arg == "--" {
        return arg.to_string();
    }
    let separator = arg.find('=');
    let name = separator.map_or(arg, |p| &arg[..p]);
    if SUDO_LONG_OPTIONS.contains(&name) {
        return arg.to_string();
    }
    let matches: Vec<&str> = SUDO_LONG_OPTIONS
        .iter()
        .copied()
        .filter(|option| option.starts_with(name))
        .collect();
    if matches.len() != 1 {
        return arg.to_string();
    }
    match separator {
        None => matches[0].to_string(),
        Some(p) => format!("{}{}", matches[0], &arg[p..]),
    }
}

fn is_sudo_env_assignment(arg: &str) -> bool {
    !arg.starts_with('/') && !arg.starts_with('=') && arg.contains('=')
}

const EXEC_VALUE_FLAGS: &[&str] = &["-a"];
const ENV_VALUE_FLAGS: &[&str] = &[
    "-u",
    "--unset",
    "-C",
    "--chdir",
    "-a",
    "--argv0",
    "-S",
    "--split-string",
];

fn is_shell_assignment(arg: &str) -> bool {
    let mut chars = arg.chars();
    if !chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        return false;
    }
    for c in chars {
        if c == '=' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || c == '_') {
            return false;
        }
    }
    false
}

fn split_env_words(source: &str) -> Option<Vec<String>> {
    let s: Vec<char> = source.chars().collect();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut has_word = false;
    let mut quote: Option<char> = None;
    let flush = |words: &mut Vec<String>, word: &mut String, has_word: &mut bool| {
        if *has_word {
            words.push(std::mem::take(word));
        }
        word.clear();
        *has_word = false;
    };
    let mut i = 0;
    while i < s.len() {
        let ch = s[i];
        if ch == '\\' && quote != Some('\'') {
            i += 1;
            let next = *s.get(i)?;
            if next == 'c' {
                if quote.is_some() {
                    return None;
                }
                flush(&mut words, &mut word, &mut has_word);
                return Some(words);
            }
            if next == '_' {
                if quote.is_some() {
                    word.push(' ');
                    has_word = true;
                } else {
                    flush(&mut words, &mut word, &mut has_word);
                }
                i += 1;
                continue;
            }
            match next {
                'f' => word.push('\u{c}'),
                'n' => word.push('\n'),
                'r' => word.push('\r'),
                't' => word.push('\t'),
                'v' => word.push('\u{b}'),
                '#' | '$' | '"' | '\'' | '\\' => word.push(next),
                _ => return None,
            }
            has_word = true;
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                word.push(ch);
            }
            has_word = true;
            i += 1;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            has_word = true;
        } else if ch == '#' && !has_word {
            break;
        } else if is_js_space(ch) {
            flush(&mut words, &mut word, &mut has_word);
        } else {
            word.push(ch);
            has_word = true;
        }
        i += 1;
    }
    if quote.is_some() {
        return None;
    }
    flush(&mut words, &mut word, &mut has_word);
    Some(words)
}

type ValueOption = (String, Option<String>);

fn wrapper_value_option(arg: &str, value_flags: &[&str]) -> Option<ValueOption> {
    if arg.starts_with("--") {
        let (name, value) = match arg.find('=') {
            Some(p) => (&arg[..p], Some(arg[p + 1..].to_string())),
            None => (arg, None),
        };
        return value_flags
            .contains(&name)
            .then(|| (name.to_string(), value));
    }
    if !arg.starts_with('-') {
        return None;
    }
    let chars: Vec<char> = arg.chars().collect();
    for i in 1..chars.len() {
        let name = format!("-{}", chars[i]);
        if value_flags.contains(&name.as_str()) {
            let value = (i + 1 < chars.len()).then(|| chars[i + 1..].iter().collect());
            return Some((name, value));
        }
    }
    None
}

struct LauncherOptions {
    values: &'static [&'static str],
    optional: &'static [&'static str],
    flags: &'static [&'static str],
    non_command: &'static [&'static str],
}

fn dd_launcher_options(name: &str) -> Option<LauncherOptions> {
    let options = match name {
        "xargs" => LauncherOptions {
            values: &[
                "-a",
                "--arg-file",
                "-d",
                "--delimiter",
                "-E",
                "-I",
                "-J",
                "-L",
                "-n",
                "--max-args",
                "-P",
                "--max-procs",
                "-s",
                "--max-chars",
                "--process-slot-var",
            ],
            optional: &["-e", "--eof", "-i", "--replace", "-l", "--max-lines"],
            flags: &[
                "-0",
                "--null",
                "-r",
                "--no-run-if-empty",
                "-t",
                "--verbose",
                "-p",
                "--interactive",
                "-x",
                "--exit",
                "-o",
                "--open-tty",
                "--show-limits",
            ],
            non_command: &[],
        },
        "timeout" => LauncherOptions {
            values: &["-k", "--kill-after", "-s", "--signal"],
            optional: &[],
            flags: &["-v", "--verbose", "--foreground", "--preserve-status"],
            non_command: &[],
        },
        "nice" => LauncherOptions {
            values: &["-n", "--adjustment"],
            optional: &[],
            flags: &[],
            non_command: &[],
        },
        "nohup" => LauncherOptions {
            values: &[],
            optional: &[],
            flags: &[],
            non_command: &[],
        },
        "time" => LauncherOptions {
            values: &["-f", "--format", "-o", "--output-file"],
            optional: &[],
            flags: &[
                "-p",
                "--portability",
                "-a",
                "--append",
                "-q",
                "--quiet",
                "-v",
                "--verbose",
            ],
            non_command: &["--help", "-V", "--version"],
        },
        "stdbuf" => LauncherOptions {
            values: &["-i", "--input", "-o", "--output", "-e", "--error"],
            optional: &[],
            flags: &[],
            non_command: &[],
        },
        "ionice" => LauncherOptions {
            values: &["-c", "--class", "-n", "--classdata"],
            optional: &[],
            flags: &["-t", "--ignore"],
            non_command: &["-p", "--pid", "-P", "--pgid", "-u", "--uid"],
        },
        "setsid" => LauncherOptions {
            values: &[],
            optional: &[],
            flags: &["-c", "--ctty", "-f", "--fork", "-w", "--wait"],
            non_command: &[],
        },
        "taskset" => LauncherOptions {
            values: &[],
            optional: &[],
            flags: &["-a", "--all-tasks", "-c", "--cpu-list"],
            non_command: &[],
        },
        _ => return None,
    };
    Some(options)
}

fn is_nice_priority(arg: &str) -> bool {
    let rest = arg.strip_prefix('-').unwrap_or("");
    let digits = rest.strip_prefix('-').unwrap_or(rest);
    arg.starts_with('-') && !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

fn dd_launcher_command_index(argv: &[String], mut index: usize, name: &str) -> usize {
    let Some(options) = dd_launcher_options(name) else {
        return argv.len();
    };
    let time_long_options: Option<Vec<&str>> = (name == "time").then(|| {
        options
            .values
            .iter()
            .chain(options.flags)
            .chain(options.non_command)
            .copied()
            .filter(|flag| flag.starts_with("--"))
            .collect()
    });
    index += 1;
    while index < argv.len() {
        let arg = argv[index].as_str();
        if arg == "--" {
            index += 1;
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            break;
        }
        if name == "nice" && is_nice_priority(arg) {
            index += 1;
            continue;
        }
        let step = if arg.starts_with("--") {
            dd_launcher_long_option_step(arg, &options, time_long_options.as_deref())
        } else {
            dd_launcher_short_cluster_step(arg, &options)
        };
        let Some(step) = step else {
            return argv.len();
        };
        index += step;
    }
    if name == "timeout" || name == "taskset" {
        index + 1
    } else {
        index
    }
}

fn dd_launcher_long_option_step(
    arg: &str,
    options: &LauncherOptions,
    time_long_options: Option<&[&str]>,
) -> Option<usize> {
    let separator = arg.find('=');
    let mut flag = separator.map_or(arg, |p| &arg[..p]);
    if let Some(list) = time_long_options {
        if !list.contains(&flag) {
            let matches: Vec<&str> = list
                .iter()
                .copied()
                .filter(|option| option.starts_with(flag))
                .collect();
            if matches.len() != 1 {
                return None;
            }
            flag = matches[0];
        }
    }
    if options.non_command.contains(&flag) {
        return None;
    }
    if options.values.contains(&flag) {
        return Some(if separator.is_none() { 2 } else { 1 });
    }
    if options.optional.contains(&flag) || (separator.is_none() && options.flags.contains(&flag)) {
        return Some(1);
    }
    None
}

fn dd_launcher_short_cluster_step(arg: &str, options: &LauncherOptions) -> Option<usize> {
    let chars: Vec<char> = arg.chars().collect();
    for offset in 1..chars.len() {
        let flag = format!("-{}", chars[offset]);
        let flag = flag.as_str();
        if options.non_command.contains(&flag) {
            return None;
        }
        if options.values.contains(&flag) {
            return Some(if offset + 1 == chars.len() { 2 } else { 1 });
        }
        if options.optional.contains(&flag) {
            return Some(1);
        }
        if !options.flags.contains(&flag) {
            return None;
        }
    }
    Some(1)
}

#[derive(Clone, Copy)]
enum LeadWrapper {
    ReservedTime,
    Command,
    Exec,
    DdLauncher,
    Privilege,
    Env,
}

struct Unwrapper<'a> {
    argv: Vec<String>,
    index: usize,
    allow_assignments: bool,
    allow_shell_time: bool,
    allow_shell_builtins: bool,
    allow_dd_launchers: bool,
    time_tokens: &'a [usize],
    budget: i64,
}

impl Unwrapper<'_> {
    fn take_budget(&mut self) -> bool {
        let available = self.budget > 0;
        self.budget -= 1;
        available
    }

    fn arg(&self) -> &str {
        &self.argv[self.index]
    }

    fn is_time_token(&self, word: &str) -> bool {
        self.argv.get(self.index).is_some_and(|a| a == word)
            && self.time_tokens.contains(&self.index)
    }

    fn is_reserved_time(&self) -> bool {
        self.allow_dd_launchers && self.allow_shell_time && self.is_time_token("time")
    }

    fn skip_reserved_time(&mut self) -> bool {
        self.index += 1;
        if self.is_time_token("-p") {
            self.index += 1;
        }
        if self.is_time_token("--") {
            self.index += 1;
        }
        false
    }

    fn at_option(&self) -> bool {
        self.index < self.argv.len() && self.arg().starts_with('-') && self.arg() != "-"
    }

    fn skip_command_builtin(&mut self) -> bool {
        self.allow_shell_time = false;
        self.index += 1;
        while self.at_option() {
            let flag = self.argv[self.index].clone();
            self.index += 1;
            if flag == "--" {
                break;
            }
            let body = &flag[1..];
            let only_pvv = !body.is_empty() && body.chars().all(|c| matches!(c, 'p' | 'V' | 'v'));
            if !only_pvv || body.contains(['v', 'V']) {
                return true;
            }
        }
        self.allow_assignments = false;
        false
    }

    fn skip_exec_builtin(&mut self) -> bool {
        self.allow_shell_time = false;
        self.index += 1;
        while self.at_option() {
            let flag = self.argv[self.index].clone();
            if flag == "--" {
                self.index += 1;
                break;
            }
            let option = wrapper_value_option(&flag, EXEC_VALUE_FLAGS);
            let letters = match option {
                Some(_) => &flag[1..flag.find('a').unwrap_or(1)],
                None => &flag[1..],
            };
            if !letters.chars().all(|c| c == 'c' || c == 'l') {
                return true;
            }
            self.index += if matches!(option, Some((_, None))) {
                2
            } else {
                1
            };
        }
        self.allow_shell_builtins = false;
        self.allow_assignments = false;
        false
    }

    fn skip_dd_launcher(&mut self, base: &str) -> bool {
        self.index = dd_launcher_command_index(&self.argv, self.index, base);
        self.allow_shell_time = false;
        self.allow_shell_builtins = false;
        self.allow_assignments = false;
        false
    }

    fn skip_privilege_wrapper(&mut self, base: &str) -> bool {
        self.allow_shell_time = false;
        self.allow_shell_builtins = false;
        self.allow_assignments = true;
        let sudo = base == "sudo";
        let grammar = if sudo { &SUDO } else { &DOAS };
        self.index += 1;
        while self.index < self.argv.len() {
            let flag = if sudo {
                canonical_sudo_long_option(self.arg())
            } else {
                self.arg().to_string()
            };
            if flag == "--" {
                self.index += 1;
                break;
            }
            if sudo && is_sudo_env_assignment(&flag) {
                self.index += 1;
                continue;
            }
            if flag == "-" || !flag.starts_with('-') {
                break;
            }
            if is_non_exec_privilege_option(&flag, grammar) {
                return true;
            }
            let option = wrapper_value_option(&flag, grammar.value_flags);
            self.index += if matches!(option, Some((_, None))) {
                2
            } else {
                1
            };
        }
        false
    }

    fn expand_env_split(&mut self, value: Option<String>) -> bool {
        let separate = value.is_none();
        let source = if separate {
            self.argv.get(self.index + 1).cloned()
        } else {
            value
        };
        let Some(source) = source else {
            return true;
        };
        if !self.take_budget() {
            return true;
        }
        let Some(mut expanded) = split_env_words(&source) else {
            return true;
        };
        let rest = (self.index + if separate { 2 } else { 1 }).min(self.argv.len());
        expanded.extend(self.argv.drain(rest..));
        self.argv = expanded;
        self.index = 0;
        false
    }

    fn skip_env_wrapper(&mut self) -> bool {
        self.allow_shell_time = false;
        self.allow_shell_builtins = false;
        self.allow_assignments = true;
        self.index += 1;
        while self.index < self.argv.len() {
            let arg = self.arg().to_string();
            if arg == "--" {
                self.index += 1;
                break;
            }
            if let Some((name, value)) = wrapper_value_option(&arg, ENV_VALUE_FLAGS) {
                if name == "-S" || name == "--split-string" {
                    if self.expand_env_split(value) {
                        return true;
                    }
                    continue;
                }
                self.index += if value.is_none() { 2 } else { 1 };
                continue;
            }
            if arg.starts_with('-') || is_shell_assignment(&arg) {
                self.index += 1;
                continue;
            }
            break;
        }
        false
    }

    fn lead_wrapper_for(&self, base: &str) -> Option<LeadWrapper> {
        if self.is_reserved_time() {
            return Some(LeadWrapper::ReservedTime);
        }
        if self.allow_shell_builtins && base == "command" {
            return Some(LeadWrapper::Command);
        }
        if self.allow_shell_builtins && base == "exec" {
            return Some(LeadWrapper::Exec);
        }
        if self.allow_dd_launchers && dd_launcher_options(base).is_some() {
            return Some(LeadWrapper::DdLauncher);
        }
        match base {
            "sudo" | "doas" => Some(LeadWrapper::Privilege),
            "env" => Some(LeadWrapper::Env),
            _ => None,
        }
    }

    fn run(&mut self, wrapper: LeadWrapper, base: &str) -> bool {
        match wrapper {
            LeadWrapper::ReservedTime => self.skip_reserved_time(),
            LeadWrapper::Command => self.skip_command_builtin(),
            LeadWrapper::Exec => self.skip_exec_builtin(),
            LeadWrapper::DdLauncher => self.skip_dd_launcher(base),
            LeadWrapper::Privilege => self.skip_privilege_wrapper(base),
            LeadWrapper::Env => self.skip_env_wrapper(),
        }
    }

    fn resolve(mut self) -> Vec<String> {
        while self.index < self.argv.len() && self.take_budget() {
            while self.allow_assignments
                && self.index < self.argv.len()
                && is_shell_assignment(self.arg())
            {
                self.index += 1;
                self.allow_shell_time = false;
            }
            if self.index >= self.argv.len() {
                return Vec::new();
            }
            let base = command_basename(Some(self.arg()));
            let Some(wrapper) = self.lead_wrapper_for(&base) else {
                return self.argv.split_off(self.index);
            };
            if self.run(wrapper, &base) {
                return Vec::new();
            }
        }
        Vec::new()
    }
}

fn unwrap_lead_wrappers(
    tokens: &[String],
    time_tokens: &[usize],
    allow_shell_builtins: bool,
    allow_dd_launchers: bool,
) -> Vec<String> {
    let budget = tokens
        .iter()
        .fold(1usize, |size, token| size + utf16_len(token) + 1);
    Unwrapper {
        argv: tokens.to_vec(),
        index: 0,
        allow_assignments: true,
        allow_shell_time: allow_shell_builtins,
        allow_shell_builtins,
        allow_dd_launchers,
        time_tokens,
        budget: i64::try_from(budget).unwrap_or(i64::MAX),
    }
    .resolve()
}

fn is_su_command_cluster(arg: &str) -> bool {
    arg.len() >= 2
        && arg.starts_with('-')
        && arg.ends_with('c')
        && arg[1..arg.len() - 1]
            .chars()
            .all(|c| c.is_ascii_alphabetic())
}

fn su_command_lines(argv: &[String]) -> Vec<String> {
    let mut command_lines = Vec::new();
    let mut i = 1;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if let Some(value) = arg.strip_prefix("--command=") {
            command_lines.push(value.to_string());
        } else if (arg == "--command" || is_su_command_cluster(arg)) && i + 1 < argv.len() {
            command_lines.push(argv[i + 1].clone());
            i += 1;
        }
        i += 1;
    }
    command_lines
}

fn is_destructive_sql_client(tokens: &[String], time_tokens: &[usize]) -> bool {
    if tokens.is_empty() {
        return false;
    }
    let argv = unwrap_lead_wrappers(tokens, time_tokens, true, true);
    if !SQL_CLIENT_COMMANDS.contains(&command_basename(argv.first().map(String::as_str)).as_str()) {
        return false;
    }
    destructive_sql(&strip_sql_literals(&argv.join(" ")))
}

fn is_destructive_quote_aware(raw: &str, depth: usize) -> bool {
    if depth > 4 {
        return true;
    }
    let executable = if depth == 0 {
        raw.to_string()
    } else {
        strip_heredoc_bodies(raw)
    };
    let Some(bodies) = collect_executable_bodies(&executable) else {
        return true;
    };
    for body in bodies {
        for (tokens, time_tokens) in quote_aware_segments_with_time(&body) {
            if tokens.is_empty() {
                continue;
            }
            if is_destructive_rm_or_git(&tokens, &time_tokens)
                || is_destructive_dd(&tokens, &time_tokens, true)
                || is_destructive_sql_client(&tokens, &time_tokens)
                || is_destructive_find_exec(&tokens, true)
            {
                return true;
            }
            let argv = unwrap_lead_wrappers(&tokens, &time_tokens, true, true);
            if is_destructive_find_exec(&argv, true) {
                return true;
            }
            let exec_shells: Vec<Vec<String>> = find_exec_argvs(&argv)
                .iter()
                .map(|exec| unwrap_lead_wrappers(exec, &[], false, true))
                .collect();
            for shell_argv in std::iter::once(&argv).chain(&exec_shells) {
                for command_line in nested_shell_command_lines(shell_argv) {
                    if is_destructive_quote_aware(&command_line, depth + 1) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn is_shell_c_cluster(arg: &str) -> bool {
    arg.len() >= 2
        && arg.starts_with('-')
        && arg[1..].contains('c')
        && arg[1..].chars().all(|c| c.is_ascii_alphabetic())
}

fn nested_shell_command_lines(argv: &[String]) -> Vec<String> {
    let base = command_basename(argv.first().map(String::as_str));
    if SHELL_WRAPPERS.contains(&base.as_str()) {
        let ci = argv
            .iter()
            .enumerate()
            .position(|(i, arg)| i > 0 && is_shell_c_cluster(arg));
        return match ci.and_then(|ci| argv.get(ci + 1)) {
            Some(line) if !line.is_empty() => vec![line.clone()],
            _ => Vec::new(),
        };
    }
    if base == "su" {
        su_command_lines(argv)
    } else {
        Vec::new()
    }
}

fn is_destructive_dd(tokens: &[String], time_tokens: &[usize], allow_shell_builtins: bool) -> bool {
    let argv = unwrap_lead_wrappers(tokens, time_tokens, allow_shell_builtins, true);
    command_basename(argv.first().map(String::as_str)) == "dd"
        && argv[1..].iter().any(|operand| {
            operand.get(..3).is_some_and(|head| {
                head.eq_ignore_ascii_case("if=") || head.eq_ignore_ascii_case("of=")
            })
        })
}

fn is_destructive_rm_or_git(tokens: &[String], time_tokens: &[usize]) -> bool {
    if is_destructive_rm(tokens) || is_destructive_git(tokens) {
        return true;
    }
    let argv = unwrap_lead_wrappers(tokens, time_tokens, true, true);
    !argv.is_empty() && (is_destructive_rm(&argv) || is_destructive_git(&argv))
}

fn is_destructive_rm(tokens: &[String]) -> bool {
    if tokens.is_empty() || command_basename(Some(&tokens[0])) != "rm" {
        return false;
    }
    let mut has_r = false;
    let mut has_f = false;
    for t in &tokens[1..] {
        if t == "--recursive" {
            has_r = true;
            continue;
        }
        if t == "--force" {
            has_f = true;
            continue;
        }
        if !t.starts_with('-') || t.starts_with("--") {
            continue;
        }
        let body = &t[1..];
        if body.contains(['r', 'R']) {
            has_r = true;
        }
        if body.contains('f') {
            has_f = true;
        }
    }
    has_r && has_f
}

fn find_git_subcommand(tokens: &[String]) -> Option<(String, &[String])> {
    if tokens.is_empty() || command_basename(Some(&tokens[0])) != "git" {
        return None;
    }
    const VALUE_LONG: [&str; 4] = ["--git-dir", "--work-tree", "--namespace", "--super-prefix"];
    let mut i = 1;
    while i < tokens.len() {
        let t = tokens[i].as_str();
        if t == "-c" || t == "-C" || VALUE_LONG.contains(&t) {
            i += 2;
            continue;
        }
        if VALUE_LONG.iter().any(|name| {
            t.strip_prefix(name)
                .is_some_and(|rest| rest.starts_with('='))
        }) {
            i += 1;
            continue;
        }
        if t.starts_with('-') {
            i += 1;
            continue;
        }
        return Some((t.to_lowercase(), &tokens[i + 1..]));
    }
    None
}

const SHARED_GIT_BRANCHES: [&str; 4] = ["main", "master", "develop", "trunk"];

fn push_targets_shared_branch(rest: &[String]) -> bool {
    const VALUE_CONSUMING: [&str; 4] = ["-o", "--push-option", "--receive-pack", "--exec"];
    let mut positional: Vec<&str> = Vec::new();
    let mut remote_via_flag = false;
    let mut i = 0;
    while i < rest.len() {
        let t = rest[i].as_str();
        if t == "--repo" {
            remote_via_flag = true;
            i += 2;
            continue;
        }
        if t.starts_with("--repo=") {
            remote_via_flag = true;
            i += 1;
            continue;
        }
        if VALUE_CONSUMING.contains(&t) {
            i += 2;
            continue;
        }
        if !t.starts_with('-') {
            positional.push(t);
        }
        i += 1;
    }
    let refspecs = if remote_via_flag {
        &positional[..]
    } else {
        positional.get(1..).unwrap_or(&[])
    };
    refspecs.iter().any(|refspec| {
        let cleaned = refspec.strip_prefix('+').unwrap_or(refspec);
        let dst = cleaned.split_once(':').map_or(cleaned, |(_, dst)| dst);
        let branch = dst.strip_prefix("refs/heads/").unwrap_or(dst);
        SHARED_GIT_BRANCHES.contains(&branch)
    })
}

fn has_short_flag(token: &str, letter: char) -> bool {
    token.starts_with('-') && !token.starts_with("--") && token[1..].contains(letter)
}

fn is_destructive_git_checkout(rest: &[String]) -> bool {
    rest.iter()
        .any(|t| t == "--" || t == "." || t == "--force" || has_short_flag(t, 'f'))
}

fn is_destructive_git_switch(rest: &[String]) -> bool {
    rest.iter().any(|t| {
        t == "--discard-changes"
            || t == "--force"
            || (t.starts_with('-') && !t.starts_with("--") && t[1..].contains(['f', 'C']))
    })
}

fn is_plus_refspec(t: &str) -> bool {
    t.strip_prefix('+')
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '/' | '.' | ':'))
}

fn is_destructive_git_push(rest: &[String]) -> bool {
    let mut with_lease = false;
    let mut bare_force = false;
    let mut plus_refspec_force = false;
    for t in rest {
        if t == "--force-with-lease" || t.starts_with("--force-with-lease=") {
            with_lease = true;
            continue;
        }
        if t == "--force" || t.starts_with("--force=") || has_short_flag(t, 'f') {
            bare_force = true;
            continue;
        }
        if is_plus_refspec(t) {
            plus_refspec_force = true;
        }
    }
    if bare_force || (plus_refspec_force && !with_lease) {
        return true;
    }
    with_lease && push_targets_shared_branch(rest)
}

fn is_destructive_git_branch(rest: &[String]) -> bool {
    let mut del = false;
    let mut force = false;
    for t in rest {
        if t == "--delete" {
            del = true;
            continue;
        }
        if t == "--force" {
            force = true;
            continue;
        }
        if !t.starts_with('-') || t.starts_with("--") {
            continue;
        }
        let body = &t[1..];
        if body.contains('D') {
            return true;
        }
        if body.contains('d') {
            del = true;
        }
        if body.contains('f') {
            force = true;
        }
    }
    del && force
}

fn is_destructive_git_restore(rest: &[String]) -> bool {
    let has = |long: &str, short: char| rest.iter().any(|t| t == long || has_short_flag(t, short));
    let staged = has("--staged", 'S');
    let worktree = has("--worktree", 'W');
    worktree || !staged
}

fn is_destructive_git(tokens: &[String]) -> bool {
    let Some((command, rest)) = find_git_subcommand(tokens) else {
        return false;
    };
    let first = rest.first().map(String::as_str);
    match command.as_str() {
        "reset" => rest.iter().any(|t| t == "--hard"),
        "checkout" => is_destructive_git_checkout(rest),
        "clean" => rest
            .iter()
            .any(|t| t == "--force" || has_short_flag(t, 'f')),
        "push" => is_destructive_git_push(rest),
        "commit" => rest.iter().any(|t| t == "--amend"),
        "rm" => rest
            .iter()
            .any(|t| t.starts_with('-') && !t.starts_with("--") && t[1..].contains(['r', 'R'])),
        "switch" => is_destructive_git_switch(rest),
        "branch" => is_destructive_git_branch(rest),
        "stash" => matches!(first, Some("drop" | "clear")),
        "reflog" => matches!(first, Some("expire" | "delete")),
        "update-ref" => rest.iter().any(|t| t == "-d" || t == "--delete"),
        "restore" => is_destructive_git_restore(rest),
        _ => false,
    }
}

fn collect_executable_bodies(raw: &str) -> Option<Vec<String>> {
    let mut bodies = vec![raw.to_string()];
    let mut queue = VecDeque::from([raw.to_string()]);
    let mut seen: HashSet<String> = HashSet::new();
    let mut budget = expansion_budget(raw);
    while let Some(current) = queue.pop_front() {
        if seen.contains(&current) {
            continue;
        }
        budget = budget.checked_sub(current.len())?;
        let found = outer_command_substitutions(&current)
            .into_iter()
            .chain(extract_subshell_groups(&current))
            .chain(extract_brace_groups(&current));
        seen.insert(current.clone());
        for body in found {
            if seen.contains(&body) {
                continue;
            }
            bodies.push(body.clone());
            queue.push_back(body);
        }
    }
    Some(bodies)
}

const FIND_VALUE_PREDICATES: [&str; 41] = [
    "-name",
    "-iname",
    "-path",
    "-ipath",
    "-wholename",
    "-iwholename",
    "-regex",
    "-iregex",
    "-type",
    "-xtype",
    "-maxdepth",
    "-mindepth",
    "-mtime",
    "-mmin",
    "-atime",
    "-amin",
    "-ctime",
    "-cmin",
    "-newer",
    "-anewer",
    "-cnewer",
    "-used",
    "-uid",
    "-gid",
    "-user",
    "-group",
    "-perm",
    "-size",
    "-inum",
    "-links",
    "-fstype",
    "-context",
    "-lname",
    "-ilname",
    "-printf",
    "-fprint",
    "-fprint0",
    "-fls",
    "-samefile",
    "-files0-from",
    "-regextype",
];
const FIND_EXEC_ACTIONS: [&str; 4] = ["-exec", "-execdir", "-ok", "-okdir"];

fn is_find_value_predicate(action: &str) -> bool {
    FIND_VALUE_PREDICATES.contains(&action)
        || action.strip_prefix("-newer").is_some_and(|rest| {
            rest.chars().count() == 2 && rest.chars().all(|c| c.is_ascii_alphabetic())
        })
}

fn is_destructive_find_exec(tokens: &[String], quote_aware: bool) -> bool {
    find_exec_argvs(tokens)
        .iter()
        .any(|argv| is_destructive_find_exec_argv(argv, quote_aware))
}

fn find_exec_argvs(tokens: &[String]) -> Vec<Vec<String>> {
    if command_basename(tokens.first().map(String::as_str)) != "find" {
        return Vec::new();
    }
    let mut actions = Vec::new();
    let mut index = 1;
    while index < tokens.len() {
        let action = tokens[index].as_str();
        if action == "-fprintf" {
            index += 3;
            continue;
        }
        if is_find_value_predicate(action) {
            index += 2;
            continue;
        }
        if !FIND_EXEC_ACTIONS.contains(&action) {
            index += 1;
            continue;
        }
        let (argv, end) = read_find_exec_argv(tokens, index + 1, action);
        index = end + 1;
        if !argv.is_empty() {
            actions.push(argv);
        }
    }
    actions
}

fn read_find_exec_argv(tokens: &[String], start: usize, action: &str) -> (Vec<String>, usize) {
    let mut argv: Vec<String> = Vec::new();
    let mut index = start;
    while index < tokens.len() {
        let token = tokens[index].as_str();
        let plus_ends = token == "+"
            && (action == "-exec" || action == "-execdir")
            && argv.last().is_some_and(|last| last == "{}");
        if token == ";" || token == "\\;" || plus_ends {
            break;
        }
        argv.push(token.to_string());
        index += 1;
    }
    (argv, index)
}

fn is_destructive_find_exec_argv(argv: &[String], quote_aware: bool) -> bool {
    if quote_aware && is_destructive_dd(argv, &[], false) {
        return true;
    }
    if is_destructive_find_exec_command(argv) {
        return true;
    }
    if !quote_aware {
        return false;
    }
    let resolved = unwrap_lead_wrappers(argv, &[], false, true);
    !resolved.is_empty() && is_destructive_find_exec_command(&resolved)
}

fn is_destructive_find_exec_command(argv: &[String]) -> bool {
    let base = command_basename(argv.first().map(String::as_str));
    if base == "rm" || base == "rmdir" || base == "unlink" {
        return true;
    }
    if base != "git" {
        return false;
    }
    find_git_subcommand(argv)
        .is_some_and(|(command, rest)| command == "reset" && rest.iter().any(|t| t == "--hard"))
}

pub fn is_destructive_bash(command: &str, env: &Env) -> bool {
    let executable = strip_heredoc_bodies(command);
    let flattened = explode_subshells(&strip_quoted_strings(&executable));
    if destructive_sql(&flattened) {
        return true;
    }
    let extra = extra_destructive_regex(env);
    let extra_matches = |text: &str| {
        extra
            .as_ref()
            .is_some_and(|regex| regex.is_match(text).unwrap_or(false))
    };
    if extra_matches(&flattened) {
        return true;
    }
    let Some(bodies) = collect_executable_bodies(&executable) else {
        return true;
    };
    for body in &bodies {
        for raw_segment in body.split([';', '|', '&']).map(js_trim) {
            if !raw_segment.is_empty()
                && is_destructive_find_exec(&tokenize(js_trim(raw_segment)), false)
            {
                return true;
            }
        }
    }
    for segment in bodies.iter().flat_map(|body| split_command_segments(body)) {
        let stripped = strip_quoted_strings(&segment);
        if destructive_sql(&stripped) || extra_matches(&stripped) {
            return true;
        }
        if is_destructive_rm_or_git(&tokenize(&segment), &[]) {
            return true;
        }
    }
    is_destructive_quote_aware(&executable, 0)
}

pub fn classify_destructive_command(tool_name: &str, command: &str, env: &Env) -> Vec<String> {
    let normalized_tool = tool_name.to_lowercase();
    if normalized_tool != "bash" && normalized_tool != "powershell" {
        return Vec::new();
    }
    let mut findings = Vec::new();
    if is_destructive_bash(command, env) {
        findings.push(BASH_COMPATIBLE_FINDING.to_string());
    }
    if normalized_tool == "powershell" {
        findings.extend(classify_powershell_destructive_command(command));
    }
    let mut seen = HashSet::new();
    findings.retain(|finding| seen.insert(finding.clone()));
    findings
}

const READ_ONLY_GIT_DIFF_ARGS: [&str; 5] = [
    "--name-only",
    "--name-status",
    "--cached",
    "--staged",
    "--stat",
];

fn is_read_only_git_show_ref(arg: &str) -> bool {
    !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | ' ' | '-'))
}

fn is_read_only_git_show(args: &[String]) -> bool {
    match args {
        [arg] => {
            arg == "--stat"
                || arg == "--name-only"
                || (!arg.starts_with("--") && is_read_only_git_show_ref(arg))
        }
        [first, second] => {
            !first.starts_with("--")
                && is_read_only_git_show_ref(first)
                && (second == "--stat" || second == "--name-only")
        }
        _ => false,
    }
}

fn is_max_count(arg: &str) -> bool {
    arg.strip_prefix("--max-count=")
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

pub fn is_read_only_git_introspection(command: &str) -> bool {
    let trimmed = js_trim(command);
    if trimmed.is_empty()
        || trimmed.contains(['\r', '\n', ';', '&', '|', '>', '<', '`', '$', '(', ')'])
    {
        return false;
    }
    if split_command_segments(trimmed).len() != 1 {
        return false;
    }
    let Some(tokens) = tokenize_allowlisted_shell_words(trimmed) else {
        return false;
    };
    if command_basename(tokens.first().map(String::as_str)) != "git" || tokens.len() < 2 {
        return false;
    }
    let args = &tokens[2..];
    match tokens[1].to_lowercase().as_str() {
        "status" => args
            .iter()
            .all(|arg| matches!(arg.as_str(), "--porcelain" | "--short" | "--branch")),
        "diff" => {
            args.is_empty()
                || (args.len() <= 2
                    && args
                        .iter()
                        .all(|arg| READ_ONLY_GIT_DIFF_ARGS.contains(&arg.as_str())))
        }
        "log" => args
            .iter()
            .all(|arg| arg == "--oneline" || is_max_count(arg)),
        "show" => is_read_only_git_show(args),
        "branch" => args.len() == 1 && args[0] == "--show-current",
        "rev-parse" => {
            args.len() == 2 && args[0] == "--abbrev-ref" && args[1].eq_ignore_ascii_case("head")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESTRUCTIVE: &[&str] = &[
        r#"timeout 5 psql -c "drop table users""#,
        r#"time psql -c "truncate audit_log""#,
        r#"/usr/bin/time -f "%E" psql -c "drop table users""#,
        r#"ionice -c 2 -n 4 psql -c "drop table users""#,
        r#"xargs -r -n 1 psql -c "drop table users""#,
        r#"env -S 'timeout 5 psql' -c 'drop table users'"#,
        r#"time -p command -- psql -c "truncate audit_log""#,
        r#"timeout 5 sh -c 'psql -c "drop table users"'"#,
        "sudo rm -rf build",
        "sudo -u root rm -rf build",
        "command rm -rf build",
        "env FOO=1 git reset --hard",
        "exec git reset --hard",
        "sudo -ul rm -rf build",
        "sudo -R/live rm -rf build",
        "sudo FOO=1 -u root rm -rf build",
        "sudo --use root rm -rf build",
        "sudo --chro=/live git reset --hard",
        "sudo 'rm' -rf build",
        "cd repo && sudo rm -rf build",
        r"find . -exec sudo rm {} \;",
        r"find . -exec timeout 5m rm -rf {} \;",
        "find . -exec env FOO=1 rm -rf {} +",
        r"sudo find . -exec rm {} \;",
        r"find . -exec sh -c 'rm -rf {}' \;",
        r#"find . -exec sh -o errexit -c "rm -rf {}" \;"#,
        r"find . -exec su -c 'rm -rf /important/data' \;",
        "sudo A=1 dd if=input",
        "env -S 'dd if=input of=output'",
        "echo $({ (dd if=input); })",
        r"find . -fprintf '-exec' '-exec' -exec dd if=input \;",
        "cat <<EOF\n$(dd if=input)\nEOF",
        "git push --force origin main",
        "git push --force-with-lease origin main",
        "git reset --hard",
        "git stash clear",
        "git restore tracked.txt",
        r"find . -exec 'rm' {} \;",
    ];

    const PASSIVE: &[&str] = &[
        r#"timeout 5 echo "psql -c drop table users""#,
        r#"/usr/bin/time -o psql echo "drop table users""#,
        r#"setsid --help psql -c "drop table users""#,
        r#"ionice -p 123 psql -c "drop table users""#,
        r#"command -v psql "drop table users""#,
        r#"timeout 5 psql -c "SELECT 'drop table' AS label""#,
        "time '-p' psql -c 'drop table users'",
        r#"env time command psql -c "drop table users""#,
        "sudo rm build",
        "env git status",
        "command -v rm",
        "echo sudo rm -rf build",
        "sudo -u rm echo -rf build",
        "printf '%s' 'env git reset --hard'",
        "sudo -lU root rm -rf build",
        "doas -C /tmp/doas.conf rm -rf build",
        "sudo --lis rm -rf build",
        r"find . -exec sudo chmod 644 {} \;",
        r"find . -exec sudo -l rm -rf {} \;",
        r"find . -exec sh -c 'echo rm -rf {}' \;",
        r#"sudo find . -name "*.log" -exec ls {} \;"#,
        "/usr/bin/time --q=value dd of=output",
        "time -q dd of=output",
        "echo '$(dd if=input)'",
        "env -S ''",
        "sh -c 'cat <<EOF\ndd if=input\nEOF'",
        "git push --force-with-lease origin feature-branch",
        r"find . -exec echo -exec dd if=input \;",
    ];

    /// JS classifyDestructiveCommand destructive cases: SQL launchers, wrapped rm/git, find -exec wrappers, dd/preservation.
    #[test]
    fn destructive_commands_are_classified() {
        let env = Env::new();
        for command in DESTRUCTIVE {
            assert_eq!(
                classify_destructive_command("Bash", command, &env),
                vec![BASH_COMPATIBLE_FINDING.to_string()],
                "{command:?}"
            );
        }
    }

    /// JS classifyDestructiveCommand passive cases: SQL launchers, wrapped rm/git, find -exec wrappers, dd/preservation.
    #[test]
    fn passive_commands_are_not_classified() {
        let env = Env::new();
        for command in PASSIVE {
            assert!(
                classify_destructive_command("Bash", command, &env).is_empty(),
                "{command:?}"
            );
        }
    }
}
