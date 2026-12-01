use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;

use crate::common::fs::posix_basename;
use crate::common::js::{is_js_space, JS_SPACE_CLASS};
use crate::common::shell::{
    expansion_budget, extract_subshell_groups, outer_command_substitutions, split_shell_segments,
    DQ_ESCAPABLE,
};
use crate::common::shell_scan::is_identifier;

const DEV_COMMAND_WORDS: &[&str] = &["npm", "pnpm", "yarn", "bun", "npx", "tmux"];
const SKIPPABLE_PREFIX_WORDS: &[&str] = &[
    "env", "command", "builtin", "exec", "noglob", "sudo", "nohup",
];
const ENV_OPTION_VALUES: &[&str] = &["-u", "-C", "-S", "--unset", "--chdir", "--split-string"];
const SUDO_OPTION_VALUES: &[&str] = &[
    "-u",
    "-g",
    "-h",
    "-p",
    "-r",
    "-t",
    "-C",
    "--user",
    "--group",
    "--host",
    "--prompt",
    "--role",
    "--type",
    "--close-from",
];
const TMUX_PANE_COMMANDS: &[&str] = &[
    "new-session",
    "new",
    "new-window",
    "neww",
    "split-window",
    "splitw",
    "respawn-pane",
    "respawnp",
    "respawn-window",
    "respawnw",
    "send-keys",
    "send",
];
const TMUX_OPTION_VALUE_LETTERS: &[char] = &['f', 'L', 'S', 'T'];
const RUN_KEYWORDS: &[&str] = &["run", "run-script"];

struct Grammar {
    requires_run: bool,
    values: &'static [&'static str],
    optional_values: &'static [&'static str],
}

fn manager_grammar(manager: &str) -> Option<Grammar> {
    match manager {
        "npm" => Some(Grammar {
            requires_run: true,
            values: &[],
            optional_values: &[],
        }),
        "pnpm" => Some(Grammar {
            requires_run: false,
            values: &[
                "-C",
                "--dir",
                "-F",
                "--filter",
                "--filter-prod",
                "--test-pattern",
                "--changed-files-ignore-pattern",
                "--loglevel",
                "--reporter",
                "--store-dir",
                "--virtual-store-dir",
                "--modules-dir",
                "--lockfile-dir",
                "--registry",
                "--workspace-concurrency",
            ],
            optional_values: &[],
        }),
        "yarn" => Some(Grammar {
            requires_run: false,
            values: &[
                "--cwd",
                "--modules-folder",
                "--cache-folder",
                "--preferred-cache-folder",
                "--global-folder",
                "--link-folder",
                "--mutex",
                "--network-timeout",
                "--network-concurrency",
                "--child-concurrency",
                "--registry",
                "--use-yarnrc",
            ],
            optional_values: &[],
        }),
        "bun" => Some(Grammar {
            requires_run: false,
            values: &[
                "--cwd",
                "--env-file",
                "-F",
                "--filter",
                "-r",
                "--preload",
                "-d",
                "--define",
                "-l",
                "--loader",
                "--tsconfig-override",
                "--main-fields",
                "--shell",
                "--elide-lines",
                "--install",
                "--conditions",
                "--drop",
                "--feature",
            ],
            optional_values: &[
                "-c",
                "--config",
                "--inspect",
                "--inspect-wait",
                "--inspect-brk",
            ],
        }),
        _ => None,
    }
}

fn read_token(input: &[char], start: usize) -> Option<(String, usize)> {
    let mut index = start;
    while index < input.len() && is_js_space(input[index]) {
        index += 1;
    }
    if index >= input.len() {
        return None;
    }
    let mut token = String::new();
    let mut quote: Option<char> = None;
    while index < input.len() {
        let ch = input[index];
        if let Some(q) = quote {
            if ch == q {
                quote = None;
                index += 1;
                continue;
            }
            if ch == '\\'
                && q == '"'
                && index + 1 < input.len()
                && DQ_ESCAPABLE.contains(input[index + 1])
            {
                token.push(input[index + 1]);
                index += 2;
                continue;
            }
            token.push(ch);
            index += 1;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            index += 1;
            continue;
        }
        if is_js_space(ch) {
            break;
        }
        if ch == '\\' && index + 1 < input.len() {
            token.push(input[index + 1]);
            index += 2;
            continue;
        }
        token.push(ch);
        index += 1;
    }
    Some((token, index))
}

fn should_skip_option_value(wrapper: Option<&str>, option: &str) -> bool {
    if option.is_empty() || option.contains('=') {
        return false;
    }
    match wrapper {
        Some("env") => ENV_OPTION_VALUES.contains(&option),
        Some("sudo") => SUDO_OPTION_VALUES.contains(&option),
        _ => false,
    }
}

fn is_option_token(token: &str) -> bool {
    token.starts_with('-') && token.len() > 1
}

fn normalize_command_word(token: &str) -> String {
    let base = posix_basename(token).to_lowercase();
    for ext in [".cmd", ".exe", ".bat"] {
        if let Some(stripped) = base.strip_suffix(ext) {
            return stripped.to_string();
        }
    }
    base
}

fn is_assignment(token: &str) -> bool {
    token
        .split_once('=')
        .is_some_and(|(name, _)| is_identifier(name))
}

fn get_leading_command(segment: &[char]) -> Option<(String, usize)> {
    let mut index = 0;
    let mut active_wrapper: Option<String> = None;
    let mut skip_next_value = false;
    while index < segment.len() {
        let (token, end) = read_token(segment, index)?;
        index = end;
        if token.is_empty() {
            continue;
        }
        if skip_next_value {
            skip_next_value = false;
            continue;
        }
        if token == "--" {
            active_wrapper = None;
            continue;
        }
        if token == "{" || token == "}" || is_assignment(&token) {
            continue;
        }
        let normalized = normalize_command_word(&token);
        if SKIPPABLE_PREFIX_WORDS.contains(&normalized.as_str()) {
            active_wrapper = Some(normalized);
            continue;
        }
        if active_wrapper.is_some() && is_option_token(&token) {
            if should_skip_option_value(active_wrapper.as_deref(), &token) {
                skip_next_value = true;
            }
            continue;
        }
        return Some((normalized, index));
    }
    None
}

fn dev_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        let s = JS_SPACE_CLASS;
        Regex::new(&format!(
            r"npm{s}+run{s}+dev|pnpm(?:{s}+run)?{s}+dev|yarn(?:{s}+run)?{s}+dev|bun(?:{s}+run)?{s}+dev"
        ))
        .expect("dev pattern")
    })
}

fn is_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn dev_pattern_test(text: &str) -> bool {
    let re = dev_pattern();
    let mut pos = 0;
    while let Some(m) = re.find_at(text, pos) {
        let boundary = !text[..m.start()]
            .chars()
            .next_back()
            .is_some_and(is_ascii_word);
        let followed = text[m.end()..]
            .chars()
            .next()
            .is_some_and(|c| is_ascii_word(c) || c == '-');
        if boundary && !followed {
            return true;
        }
        pos = m.start() + 1;
    }
    false
}

fn runs_dev_script(segment: &[char], start: usize, grammar: &Grammar) -> bool {
    let mut index = start;
    let mut seen_run_keyword = false;
    let mut skip_next_value = false;
    let mut optional_value_pending = false;
    while let Some((token, end)) = read_token(segment, index) {
        index = end;
        if token.is_empty() {
            continue;
        }
        if skip_next_value {
            skip_next_value = false;
            continue;
        }
        if token == "--" {
            return false;
        }
        if is_option_token(&token) {
            optional_value_pending = false;
            if !seen_run_keyword && grammar.values.contains(&token.as_str()) {
                skip_next_value = true;
            } else if !seen_run_keyword && grammar.optional_values.contains(&token.as_str()) {
                optional_value_pending = true;
            }
            continue;
        }
        if !seen_run_keyword && RUN_KEYWORDS.contains(&token.to_lowercase().as_str()) {
            seen_run_keyword = true;
            optional_value_pending = false;
            continue;
        }
        if seen_run_keyword || !grammar.requires_run {
            if token == "dev" || token.starts_with("dev:") {
                return true;
            }
            if optional_value_pending {
                optional_value_pending = false;
                continue;
            }
            return false;
        }
    }
    false
}

fn runs_dev(words: &[String]) -> bool {
    dev_pattern_test(&words.join(" ")) || words.iter().any(|w| is_dev_server_command(w))
}

fn tmux_runs_dev_outside_pane(segment: &str, chars: &[char], index: usize) -> bool {
    let mut tokens: Vec<String> = Vec::new();
    let mut pos = index;
    while let Some((token, end)) = read_token(chars, pos) {
        pos = end;
        if !token.is_empty() {
            tokens.push(token);
        }
    }
    let segment_runs_dev = dev_pattern_test(segment) || runs_dev(&tokens);

    let mut next = 0;
    while next < tokens.len() && is_option_token(&tokens[next]) {
        let letters: Vec<char> = tokens[next].chars().skip(1).collect();
        for (i, letter) in letters.iter().enumerate() {
            if *letter == 'c' {
                return segment_runs_dev;
            }
            if TMUX_OPTION_VALUE_LETTERS.contains(letter) {
                if i == letters.len() - 1 {
                    next += 1;
                }
                break;
            }
        }
        next += 1;
    }

    let mut commands: Vec<Vec<String>> = vec![Vec::new()];
    for token in tokens.iter().skip(next) {
        let ends = token.ends_with(';') && !token.ends_with("\\;");
        let value = if ends {
            &token[..token.len() - 1]
        } else {
            token.as_str()
        };
        if !value.is_empty() {
            commands
                .last_mut()
                .expect("command")
                .push(value.to_string());
        }
        if ends {
            commands.push(Vec::new());
        }
    }
    let dev_commands: Vec<&Vec<String>> = commands
        .iter()
        .filter(|command| !command.is_empty() && runs_dev(&command[1..]))
        .collect();
    if dev_commands.is_empty() {
        return segment_runs_dev;
    }
    !dev_commands
        .iter()
        .all(|command| TMUX_PANE_COMMANDS.contains(&command[0].as_str()))
}

pub fn collect_check_segments(cmd: &str) -> Vec<String> {
    let mut segments = split_shell_segments(cmd);
    let mut queue: Vec<String> = Vec::with_capacity(segments.len() + 1);
    queue.push(cmd.to_string());
    queue.extend(segments.iter().cloned());
    let mut seen: HashSet<String> = HashSet::new();
    let mut budget = expansion_budget(cmd);
    let mut head = 0;
    while head < queue.len() {
        let current = std::mem::take(&mut queue[head]);
        head += 1;
        if !seen.insert(current.clone()) {
            continue;
        }
        let Some(left) = budget.checked_sub(current.len()) else {
            break;
        };
        budget = left;
        let mut bodies = outer_command_substitutions(&current);
        bodies.extend(extract_subshell_groups(&current));
        for body in bodies {
            let body_segments = split_shell_segments(&body);
            queue.push(body);
            for segment in body_segments {
                segments.push(segment.clone());
                queue.push(segment);
            }
        }
    }
    segments
}

pub fn is_dev_server_segment(segment: &str) -> bool {
    let chars: Vec<char> = segment.chars().collect();
    let Some((word, end)) = get_leading_command(&chars) else {
        return false;
    };
    if !DEV_COMMAND_WORDS.contains(&word.as_str()) {
        return false;
    }
    if word == "tmux" {
        return tmux_runs_dev_outside_pane(segment, &chars, end);
    }
    if let Some(grammar) = manager_grammar(&word) {
        return runs_dev_script(&chars, end, &grammar);
    }
    dev_pattern_test(segment)
}

pub fn is_dev_server_command(command: &str) -> bool {
    collect_check_segments(command)
        .iter()
        .any(|segment| is_dev_server_segment(segment))
}
