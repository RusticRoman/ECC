use crate::common::js::{is_js_space, utf16_len};

pub const MAX_COMMAND_CHARS: usize = 4096;

pub type Segmenter = fn(&str) -> Vec<Vec<String>>;

struct Dialect {
    unquoted: &'static [char],
    double: &'static [char],
    single: &'static [char],
}

const BASH: Dialect = Dialect {
    unquoted: &['\\', '`', '$', '<', '>', '(', ')', '{', '}'],
    double: &['\\', '`', '$'],
    single: &['\\'],
};
const POWERSHELL: Dialect = Dialect {
    unquoted: &['`', '$', '<', '>', '(', ')', '{', '}', '@', '[', ']'],
    double: &['`', '$'],
    single: &[],
};

fn dialect_for(tool: &str) -> Option<&'static Dialect> {
    match tool {
        "Bash" => Some(&BASH),
        "PowerShell" => Some(&POWERSHELL),
        _ => None,
    }
}

fn is_plain_ascii(ch: char) -> bool {
    ch == '\t' || (' '..='~').contains(&ch)
}

fn passes_character_screen(command: &str, dialect: &Dialect) -> bool {
    let chars: Vec<char> = command.chars().collect();
    let mut quote: Option<char> = None;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        index += 1;
        if !is_plain_ascii(ch) {
            return false;
        }
        match quote {
            Some('\'') => {
                if dialect.single.contains(&ch) {
                    return false;
                }
                if ch == '\'' {
                    quote = None;
                }
                continue;
            }
            Some(_) => {
                if dialect.double.contains(&ch) {
                    return false;
                }
                if ch == '"' {
                    quote = None;
                }
                continue;
            }
            None => {}
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            continue;
        }
        if dialect.unquoted.contains(&ch) {
            return false;
        }
        if ch == '&' {
            if chars.get(index) != Some(&'&') {
                return false;
            }
            index += 1;
        }
    }
    quote.is_none()
}

fn short_flags_contain(arg: &str, letters: &[char]) -> bool {
    arg.strip_prefix('-').is_some_and(|rest| {
        rest.chars()
            .take_while(|&c| c != '-')
            .any(|c| letters.contains(&c))
    })
}

fn rg_exec(arg: &str) -> bool {
    ["--pre", "--hostname-bin", "--search-zip"]
        .iter()
        .any(|p| arg.starts_with(p))
        || short_flags_contain(arg, &['z'])
}

fn find_action(arg: &str) -> bool {
    ["-exec", "-ok", "-delete", "-fprint", "-fls"]
        .iter()
        .any(|p| arg.starts_with(p))
}

fn fd_exec(arg: &str) -> bool {
    arg.starts_with("--exec") || short_flags_contain(arg, &['x', 'X'])
}

fn tree_write(arg: &str) -> bool {
    arg.starts_with("--o") || short_flags_contain(arg, &['o', 'R'])
}

enum Rule {
    Any,
    NoArg(fn(&str) -> bool),
    Git,
}

fn bash_rule(name: &str) -> Option<Rule> {
    Some(match name {
        "ls" | "pwd" | "cat" | "head" | "tail" | "wc" | "grep" => Rule::Any,
        "rg" => Rule::NoArg(rg_exec),
        "find" => Rule::NoArg(find_action),
        "fd" => Rule::NoArg(fd_exec),
        "tree" => Rule::NoArg(tree_write),
        "git" => Rule::Git,
        _ => return None,
    })
}

fn powershell_rule(name: &str) -> Option<Rule> {
    Some(match name {
        "get-childitem" | "gci" | "dir" | "ls" | "get-content" | "gc" | "cat" | "type"
        | "select-string" | "sls" | "get-location" | "gl" | "pwd" => Rule::Any,
        "rg" => Rule::NoArg(rg_exec),
        "git" => Rule::Git,
        _ => return None,
    })
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn git_log_value(value: &str) -> bool {
    if value.strip_prefix('-').is_some_and(is_digits) {
        return true;
    }
    let Some(rest) = value.strip_prefix("--") else {
        return false;
    };
    if let Some(count) = rest.strip_prefix("max-count=") {
        return is_digits(count);
    }
    [
        "since=", "until=", "author=", "grep=", "format=", "pretty=", "date=",
    ]
    .iter()
    .any(|p| rest.starts_with(p))
}

fn git_diff_value(value: &str) -> bool {
    value.strip_prefix("-U").is_some_and(is_digits)
        || value.strip_prefix("--unified=").is_some_and(is_digits)
}

fn git_show_value(value: &str) -> bool {
    value.starts_with("--format=") || value.starts_with("--pretty=")
}

type ValueCheck = fn(&str) -> bool;

struct GitRule {
    positional: bool,
    flags: &'static [&'static str],
    pattern: Option<ValueCheck>,
}

fn git_rule(subcommand: &str) -> Option<GitRule> {
    let (positional, flags, pattern): (bool, &'static [&'static str], Option<ValueCheck>) =
        match subcommand {
            "status" => (
                true,
                &[
                    "--short",
                    "-s",
                    "--branch",
                    "-b",
                    "--porcelain",
                    "--porcelain=v1",
                    "--porcelain=v2",
                    "-uno",
                    "-unormal",
                    "-uall",
                ],
                None,
            ),
            "log" => (
                true,
                &[
                    "--oneline",
                    "--stat",
                    "--name-only",
                    "--name-status",
                    "--graph",
                    "--decorate",
                    "--all",
                    "-p",
                    "--patch",
                    "--no-color",
                    "--reverse",
                    "--first-parent",
                    "--no-merges",
                    "--merges",
                    "--follow",
                    "--abbrev-commit",
                    "-n",
                ],
                Some(git_log_value),
            ),
            "diff" => (
                true,
                &[
                    "--name-only",
                    "--name-status",
                    "--cached",
                    "--staged",
                    "--stat",
                    "--numstat",
                    "--shortstat",
                    "--no-color",
                    "-w",
                    "--ignore-all-space",
                    "--word-diff",
                    "--merge-base",
                    "--check",
                ],
                Some(git_diff_value),
            ),
            "show" => (
                true,
                &[
                    "--stat",
                    "--name-only",
                    "--name-status",
                    "--oneline",
                    "--no-color",
                    "-p",
                    "--patch",
                    "--no-patch",
                    "-s",
                ],
                Some(git_show_value),
            ),
            "ls-files" => (
                true,
                &[
                    "--others",
                    "-o",
                    "--exclude-standard",
                    "--cached",
                    "-c",
                    "--modified",
                    "-m",
                    "--deleted",
                    "-d",
                    "--stage",
                    "-s",
                ],
                None,
            ),
            "rev-parse" => (
                true,
                &[
                    "--abbrev-ref",
                    "--show-toplevel",
                    "--git-dir",
                    "--short",
                    "--verify",
                    "--is-inside-work-tree",
                    "--show-prefix",
                    "--symbolic-full-name",
                ],
                None,
            ),
            "branch" => (
                false,
                &[
                    "--show-current",
                    "-a",
                    "--all",
                    "-r",
                    "--remotes",
                    "--list",
                    "-v",
                    "-vv",
                    "--no-color",
                ],
                None,
            ),
            _ => return None,
        };
    Some(GitRule {
        positional,
        flags,
        pattern,
    })
}

fn is_read_only_git(args: &[String]) -> bool {
    let Some(rule) = args.first().and_then(|a| git_rule(a)) else {
        return false;
    };
    let mut pathspec = false;
    for arg in &args[1..] {
        if pathspec {
            continue;
        }
        if arg == "--" {
            if !rule.positional {
                return false;
            }
            pathspec = true;
            continue;
        }
        if arg.starts_with('-') {
            if rule.flags.contains(&arg.as_str()) || rule.pattern.is_some_and(|p| p(arg)) {
                continue;
            }
            return false;
        }
        if !rule.positional {
            return false;
        }
    }
    true
}

fn is_read_only_segment(words: &[String], tool: &str) -> bool {
    let Some((name, args)) = words.split_first() else {
        return false;
    };
    if name.is_empty() || name.contains(['=', '/', '\\', '*', '?', '[']) {
        return false;
    }
    let powershell = tool == "PowerShell";
    let rule = if powershell {
        powershell_rule(&name.to_lowercase())
    } else {
        bash_rule(name)
    };
    let Some(rule) = rule else { return false };
    if powershell && args.iter().any(|a| a == "--%") {
        return false;
    }
    match rule {
        Rule::Any => true,
        Rule::NoArg(matches) => !args.iter().any(|a| matches(a)),
        Rule::Git => is_read_only_git(args),
    }
}

pub fn quote_aware_segments(input: &str) -> Vec<Vec<String>> {
    let source: Vec<char> = input.chars().collect();
    let mut segments = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut has_word = false;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut i = 0;
    while i < source.len() {
        let ch = source[i];
        i += 1;
        if escaped {
            current.push(ch);
            has_word = true;
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            let next = source.get(i).copied();
            if quote == Some('"')
                && next.is_some_and(|n| !matches!(n, '$' | '`' | '"' | '\\' | '\n'))
            {
                current.push(ch);
                has_word = true;
                continue;
            }
            if next == Some('\n') {
                i += 1;
                continue;
            }
            escaped = true;
            has_word = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            has_word = true;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            has_word = true;
            continue;
        }
        let separator = matches!(ch, ';' | '|' | '&' | '\n' | '\r');
        if separator || is_js_space(ch) {
            if has_word {
                words.push(std::mem::take(&mut current));
            }
            current.clear();
            has_word = false;
            if separator && !words.is_empty() {
                segments.push(std::mem::take(&mut words));
            }
            continue;
        }
        current.push(ch);
        has_word = true;
    }
    if has_word {
        words.push(current);
    }
    if !words.is_empty() {
        segments.push(words);
    }
    segments
}

pub struct ReadOnlyShell {
    quote_aware_segments: Segmenter,
}

pub fn create_read_only_shell(quote_aware_segments: Segmenter) -> ReadOnlyShell {
    ReadOnlyShell {
        quote_aware_segments,
    }
}

impl ReadOnlyShell {
    fn segments_for(&self, command: &str, tool: &str) -> Vec<Vec<String>> {
        if tool == "PowerShell" {
            (self.quote_aware_segments)(&command.replace('\\', "\\\\"))
        } else {
            (self.quote_aware_segments)(command)
        }
    }

    pub fn is_read_only_shell_command(&self, tool: &str, command: Option<&str>) -> bool {
        let Some(dialect) = dialect_for(tool) else {
            return false;
        };
        let Some(command) = command else { return false };
        if utf16_len(command) > MAX_COMMAND_CHARS || !passes_character_screen(command, dialect) {
            return false;
        }
        let segments = self.segments_for(command, tool);
        !segments.is_empty()
            && segments
                .iter()
                .all(|words| is_read_only_segment(words, tool))
    }
}

pub fn is_read_only_shell_command(tool: &str, command: Option<&str>) -> bool {
    create_read_only_shell(quote_aware_segments).is_read_only_shell_command(tool, command)
}
