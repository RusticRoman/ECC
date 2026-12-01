use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use crate::common::js::{is_js_space, js_trim, string_to_number, utf16_len, Json};
use crate::common::shell_scan::{
    at, is_identifier, len, scan_shell, slice, Budget, Exceeded, Redirect, Scan, Word, ROOT_SCOPE,
};
use crate::{Env, HookResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Budget,
    EnvSplit,
    Sed,
}

impl From<Exceeded> for Stop {
    fn from(_: Exceeded) -> Stop {
        Stop::Budget
    }
}

type R<T> = Result<T, Stop>;
type EnvMap = BTreeMap<String, String>;

fn is_hook_redirect_config_key(key: &str) -> bool {
    let normalized = key.to_lowercase();
    normalized == "core.hookspath"
        || normalized == "include.path"
        || normalized
            .strip_prefix("includeif.")
            .and_then(|rest| rest.strip_suffix(".path"))
            .is_some_and(|middle| !middle.contains(['\n', '\r', '\u{2028}', '\u{2029}']))
}

fn config_key(setting: &str) -> &str {
    setting.split('=').next().unwrap_or("")
}

const COMMIT_OPTIONS_WITH_VALUE: [&str; 15] = [
    "-m",
    "--message",
    "-F",
    "--file",
    "-C",
    "--reuse-message",
    "-c",
    "--reedit-message",
    "--author",
    "--date",
    "--template",
    "--fixup",
    "--squash",
    "--pathspec-from-file",
    "--trailer",
];

const COMMIT_OPTIONS_WITH_INLINE_VALUE: [&str; 11] = [
    "--message=",
    "--file=",
    "--reuse-message=",
    "--reedit-message=",
    "--author=",
    "--date=",
    "--template=",
    "--fixup=",
    "--squash=",
    "--pathspec-from-file=",
    "--trailer=",
];

const PUSH_OPTIONS_WITH_VALUE: [&str; 5] =
    ["-o", "--push-option", "--receive-pack", "--exec", "--repo"];

fn option_consumes_next_value(value: &str, options: &[&str]) -> bool {
    if options.contains(&value) {
        return true;
    }
    if !value.starts_with("--") || value.len() <= 2 || value.contains('=') {
        return false;
    }
    options
        .iter()
        .filter(|o| o.starts_with("--") && o.starts_with(value))
        .count()
        == 1
}

const COMMIT_SHORT_OPTIONS_WITH_VALUE: &str = "mFCct";
const COMMIT_SHORT_OPTIONS_WITH_OPTIONAL_VALUE: &str = "uS";

fn short_cluster(value: &str) -> Option<Vec<char>> {
    if !value.starts_with('-') || value.starts_with("--") || value == "-" {
        return None;
    }
    Some(value.chars().skip(1).collect())
}

fn commit_option_consumes_next_value(value: &str) -> bool {
    if is_commit_no_verify_short_flag(value) {
        return false;
    }
    if option_consumes_next_value(value, &COMMIT_OPTIONS_WITH_VALUE) {
        return true;
    }
    commit_short_value_option(value).is_some_and(|(consumes, _)| consumes)
}

fn commit_option_contains_inline_value(value: &str) -> bool {
    if is_commit_no_verify_short_flag(value) {
        return false;
    }
    if COMMIT_OPTIONS_WITH_INLINE_VALUE
        .iter()
        .any(|prefix| value.starts_with(prefix))
    {
        return true;
    }
    commit_short_value_option(value).is_some_and(|(_, inline)| inline)
}

fn commit_short_value_option(value: &str) -> Option<(bool, bool)> {
    let options = short_cluster(value)?;
    let index = options
        .iter()
        .position(|c| COMMIT_SHORT_OPTIONS_WITH_VALUE.contains(*c))?;
    Some((index == options.len() - 1, index < options.len() - 1))
}

fn is_commit_no_verify_short_flag(value: &str) -> bool {
    let Some(options) = short_cluster(value) else {
        return false;
    };
    for option in options {
        if option == 'n' {
            return true;
        }
        if COMMIT_SHORT_OPTIONS_WITH_VALUE.contains(option)
            || COMMIT_SHORT_OPTIONS_WITH_OPTIONAL_VALUE.contains(option)
        {
            return false;
        }
    }
    false
}

fn is_no_verify_long_flag(value: &str) -> bool {
    value.len() >= "--no-v".len() && "--no-verify".starts_with(value)
}

const GIT_BUILTINS_THAT_IGNORE_ALIASES: [&str; 3] = ["diff", "log", "status"];
const PROTECTED_GIT_COMMANDS: [&str; 6] =
    ["commit", "push", "merge", "cherry-pick", "rebase", "am"];
const GIT_GLOBAL_VALUES: [&str; 7] = [
    "-c",
    "-C",
    "--config-env",
    "--work-tree",
    "--git-dir",
    "--namespace",
    "--super-prefix",
];
const SHELLS: [&str; 5] = ["sh", "bash", "dash", "zsh", "ksh"];
const DATA_COMMANDS: [&str; 13] = [
    "echo", "printf", "cat", "tee", "grep", "head", "tail", "wc", "sort", "uniq", ":", "true",
    "false",
];
const CONTROL_WORDS: [&str; 8] = ["!", "if", "then", "elif", "while", "until", "do", "else"];

fn basename(value: &str) -> &str {
    value.rsplit(['/', '\\']).next().unwrap_or("")
}

fn is_git_executable(value: &str) -> bool {
    let name = basename(value).to_lowercase();
    name == "git" || name == "git.exe"
}

fn git_environment_matches_config(
    environment: &EnvMap,
    b: &mut Budget,
    matches: &dyn Fn(&str) -> bool,
) -> R<bool> {
    let count = environment
        .get("GIT_CONFIG_COUNT")
        .map(String::as_str)
        .unwrap_or("");
    b.spend(len(count) + environment.len() + 1)?;
    let digits = count.trim_start_matches([' ', '\t', '\r', '\n', '\u{b}', '\u{c}']);
    let digits = digits.strip_prefix('+').unwrap_or(digits);
    let configured = if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
        string_to_number(count)
    } else {
        0.0
    };
    if configured > 0.0
        && configured <= 2147483647.0
        && configured <= environment.len() as f64 / 2.0
    {
        let mut matched = false;
        let mut complete = true;
        for i in 0..configured as u64 {
            b.spend(1)?;
            let key = environment.get(&format!("GIT_CONFIG_KEY_{i}"));
            let Some(key) =
                key.filter(|_| environment.contains_key(&format!("GIT_CONFIG_VALUE_{i}")))
            else {
                complete = false;
                break;
            };
            b.spend(len(key) + 1)?;
            matched = matched || matches(key);
        }
        if complete && matched {
            return Ok(true);
        }
    }
    if let Some(parameters) = environment
        .get("GIT_CONFIG_PARAMETERS")
        .filter(|p| !p.is_empty())
    {
        b.spend(len(parameters) + 1)?;
        let scan = scan_shell(parameters, b)?;
        for command in scan.commands() {
            for word in &command.words {
                b.spend(len(&word.value) + 1)?;
                if matches(config_key(&word.value)) {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn value_at(words: &[Word], index: usize) -> Option<&str> {
    words.get(index).map(|w| w.value.as_str())
}

fn scan_git_global_options(
    words: &[Word],
    b: &mut Budget,
    start: usize,
) -> R<(usize, Vec<String>)> {
    let mut keys = Vec::new();
    let mut index = start + 1;
    while index < words.len() {
        let value = words[index].value.as_str();
        b.spend(len(value) + 1)?;
        if !value.starts_with('-') {
            break;
        }
        if value == "--" {
            index += 1;
            break;
        }
        if value == "-c" || value == "--config-env" {
            let setting = value_at(words, index + 1).unwrap_or("");
            b.spend(len(setting) + 1)?;
            keys.push(config_key(setting).to_string());
        } else if let Some(rest) = value.strip_prefix("-c") {
            keys.push(config_key(rest).to_string());
        } else if let Some(rest) = value.strip_prefix("--config-env=") {
            keys.push(config_key(rest).to_string());
        }
        if GIT_GLOBAL_VALUES.contains(&value) {
            index += 1;
        }
        index += 1;
    }
    Ok((index, keys))
}

fn find_git_bypass_flag(words: &[Word], b: &mut Budget, start: usize, command: &str) -> R<bool> {
    let mut skip_next = false;
    for word in words.iter().skip(start) {
        let value = word.value.as_str();
        b.spend(len(value) + 1)?;
        if skip_next {
            skip_next = false;
            continue;
        }
        if value == "--" {
            break;
        }
        if command == "commit" {
            if commit_option_consumes_next_value(value) {
                skip_next = true;
                continue;
            }
            if commit_option_contains_inline_value(value) {
                continue;
            }
        }
        if command == "push" && option_consumes_next_value(value, &PUSH_OPTIONS_WITH_VALUE) {
            skip_next = true;
            continue;
        }
        if is_no_verify_long_flag(value)
            || (command == "commit" && is_commit_no_verify_short_flag(value))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn check_git_words(
    words: &[Word],
    b: &mut Budget,
    start: usize,
    environment: &EnvMap,
) -> R<Option<String>> {
    let (index, keys) = scan_git_global_options(words, b, start)?;
    let command = value_at(words, index).unwrap_or("");
    b.spend(len(command) + 1)?;
    if command.is_empty() {
        return Ok(None);
    }
    if !PROTECTED_GIT_COMMANDS.contains(&command) {
        if GIT_BUILTINS_THAT_IGNORE_ALIASES.contains(&command) {
            return Ok(None);
        }
        let alias_key = format!("alias.{}", command.to_lowercase());
        let alias_command_key = format!("{alias_key}.command");
        let matches = |key: &str| {
            let normalized = key.to_lowercase();
            normalized == alias_key || normalized == alias_command_key
        };
        if keys.iter().any(|k| matches(k))
            || git_environment_matches_config(environment, b, &matches)?
        {
            return Ok(Some("BLOCKED: Invoking a command-supplied Git alias is not allowed. Run the underlying Git command directly so its flags can be checked.".to_string()));
        }
        return Ok(None);
    }
    if keys.iter().any(|k| is_hook_redirect_config_key(k))
        || git_environment_matches_config(environment, b, &is_hook_redirect_config_key)?
    {
        return Ok(Some(format!(
            "BLOCKED: Overriding core.hooksPath is not allowed with git {command}. Git hooks must not be bypassed."
        )));
    }
    if find_git_bypass_flag(words, b, index + 1, command)? {
        return Ok(Some(format!(
            "BLOCKED: --no-verify flag is not allowed with git {command}. Git hooks must not be bypassed."
        )));
    }
    Ok(None)
}

fn assignment_values(
    prior: Option<&str>,
    operand: &str,
    append: bool,
    dynamic: bool,
    b: &mut Budget,
) -> R<Vec<String>> {
    let base = prior.unwrap_or("");
    b.spend(if append { len(base) } else { 0 } + len(operand) + 1)?;
    let mut values = vec![if append {
        format!("{base}{operand}")
    } else {
        operand.to_string()
    }];
    let mut add = |value: String| {
        if !values.contains(&value) {
            values.push(value);
        }
    };
    if dynamic {
        if let Some(prior) = prior {
            add(prior.to_string());
        }
        add(if append {
            base.to_string()
        } else {
            String::new()
        });
    }
    Ok(values)
}

fn validate_env_split_escapes(payload: &str, b: &mut Budget) -> R<()> {
    let chars: Vec<char> = payload.chars().collect();
    let mut quote: Option<char> = None;
    for (index, &character) in chars.iter().enumerate() {
        b.spend(1)?;
        let next = at(&chars, index + 1);
        if character == '\\' && (quote != Some('\'') || next == Some('\\') || next == Some('\'')) {
            return Err(Stop::EnvSplit);
        }
        if character == '\'' && quote != Some('"') {
            quote = if quote == Some('\'') {
                None
            } else {
                Some('\'')
            };
        } else if character == '"' && quote != Some('\'') {
            quote = if quote == Some('"') { None } else { Some('"') };
        }
    }
    Ok(())
}

const ENV_VALUE_OPTIONS: [&str; 4] = ["-u", "--unset", "-C", "--chdir"];
const ENV_FLAG_OPTIONS: [&str; 4] = ["-i", "--ignore-environment", "-0", "--null"];
const SUDO_VALUE_OPTIONS: [&str; 12] = [
    "-u", "--user", "-g", "--group", "-h", "--host", "-p", "--prompt", "-C", "-T", "-R", "-D",
];
const SUDO_FLAG_OPTIONS: [&str; 7] = ["-n", "-E", "-H", "-S", "-k", "-K", "-b"];

fn is_shell_assignment(value: &str) -> bool {
    let Some(equals) = value.find('=') else {
        return false;
    };
    let name = &value[..equals];
    let name = name.strip_suffix('+').unwrap_or(name);
    is_identifier(name)
}

fn is_git_env_name(key: &str) -> bool {
    let Some(rest) = key.strip_prefix("GIT_CONFIG_") else {
        return false;
    };
    if rest == "COUNT" || rest == "PARAMETERS" {
        return true;
    }
    rest.strip_prefix("KEY_")
        .or_else(|| rest.strip_prefix("VALUE_"))
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

fn is_env_split_flag(flag: &str) -> bool {
    flag == "-S"
        || flag == "--split-string"
        || flag.starts_with("--split-string=")
        || flag.starts_with("-S")
}

fn has_attached_operand(flag: &str, values: &[&str]) -> bool {
    values.iter().any(|value| {
        if value.starts_with("--") {
            flag.starts_with(&format!("{value}="))
        } else {
            flag.starts_with(value) && flag.len() > value.len()
        }
    })
}

fn is_literal_word_list(scan: &Scan) -> bool {
    if scan.commands.len() != 1 {
        return false;
    }
    let command = scan.command(scan.commands[0]);
    command.nested.is_empty()
        && command.redirects.is_empty()
        && !command.words.iter().any(|w| w.dynamic)
}

fn flag_matches(flag: &str, signs: &str, letters: &str) -> bool {
    let mut chars = flag.chars();
    chars.next().is_some_and(|c| signs.contains(c)) && {
        let rest = chars.as_str();
        !rest.is_empty() && rest.chars().all(|c| letters.contains(c))
    }
}

#[derive(Debug, Clone)]
struct Op {
    value: String,
    append: bool,
    dynamic: bool,
}

struct Normalized {
    words: Vec<Word>,
    environments: Vec<EnvMap>,
    prefix_assignments: Vec<(String, Vec<Op>)>,
    local: bool,
    assignment_only: bool,
    dynamic_assignments: BTreeSet<String>,
}

struct Exec<'a> {
    b: &'a mut Budget,
    caller: &'a EnvMap,
    words: Vec<Word>,
    environments: Vec<EnvMap>,
    prefix_assignments: Vec<(String, Vec<Op>)>,
    dynamic_assignments: BTreeSet<String>,
    local: bool,
    assignment_only: bool,
    i: usize,
    assignments: bool,
    environment_assignments: bool,
}

impl Exec<'_> {
    fn suffix(&mut self, start: usize) -> R<Option<Vec<Word>>> {
        self.b.spend(self.words.len().saturating_sub(start))?;
        self.assignment_only = false;
        Ok(Some(self.words[start.min(self.words.len())..].to_vec()))
    }

    fn has_prefix(&self, key: &str) -> bool {
        self.prefix_assignments.iter().any(|(k, _)| k == key)
    }

    fn assignment(&mut self, token: &Word) -> R<()> {
        let value = token.value.as_str();
        let Some(equals) = value.find('=') else {
            return Ok(());
        };
        let append = !self.environment_assignments && value[..equals].ends_with('+');
        let key = &value[..if append { equals - 1 } else { equals }];
        if !is_git_env_name(key) {
            return Ok(());
        }
        let operand = &value[equals + 1..];
        let count = self.environments.len();
        self.b.spend(count + 1)?;
        let known = self.has_prefix(key);
        for n in 0..count {
            let prior = if known && self.environments[n].contains_key(key) {
                self.environments[n].get(key).cloned()
            } else {
                self.caller.get(key).cloned()
            };
            let values =
                assignment_values(prior.as_deref(), operand, append, token.dynamic, self.b)?;
            for alternative in &values[1..] {
                self.b.spend(self.environments[n].len() + 1)?;
                let mut variant = self.environments[n].clone();
                variant.insert(key.to_string(), alternative.clone());
                self.environments.push(variant);
            }
            self.environments[n].insert(key.to_string(), values[0].clone());
        }
        let op = Op {
            value: operand.to_string(),
            append,
            dynamic: token.dynamic,
        };
        match self.prefix_assignments.iter_mut().find(|(k, _)| k == key) {
            Some((_, ops)) => ops.push(op),
            None => self.prefix_assignments.push((key.to_string(), vec![op])),
        }
        if token.dynamic {
            self.dynamic_assignments.insert(key.to_string());
        }
        Ok(())
    }

    fn reset_environment(&mut self, name: Option<&str>) -> R<()> {
        self.b.spend(self.environments.len() + 1)?;
        for environment in &mut self.environments {
            match name {
                None => environment.clear(),
                Some(name) => {
                    environment.remove(name);
                }
            }
        }
        Ok(())
    }

    fn flag_word(&self) -> Option<String> {
        self.words
            .get(self.i)
            .filter(|w| w.value.starts_with('-'))
            .map(|w| w.value.clone())
    }

    fn command_builtin(&mut self, token: &Word) -> R<Option<Vec<Word>>> {
        self.assignment_only = false;
        self.local = self.local && token.value == "command";
        self.i += 1;
        while let Some(flag) = self.flag_word() {
            self.i += 1;
            self.b.spend(len(&flag) + 1)?;
            if flag == "--" {
                break;
            }
            if flag_matches(&flag, "-", "pvV") && flag.contains(['v', 'V']) {
                return Ok(Some(Vec::new()));
            }
            if !flag_matches(&flag, "-", "p") {
                return self.suffix(self.i - 1);
            }
        }
        self.assignments = false;
        Ok(None)
    }

    fn exec_builtin(&mut self) -> R<Option<Vec<Word>>> {
        self.assignment_only = false;
        self.local = false;
        self.i += 1;
        while let Some(flag) = self.flag_word() {
            self.i += 1;
            self.b.spend(len(&flag) + 1)?;
            if flag == "--" {
                break;
            }
            let rest = &flag[1..];
            let before_a = rest.split('a').next().unwrap_or("");
            let cl = |s: &str| s.chars().all(|c| c == 'c' || c == 'l');
            if rest.ends_with('a') && cl(&rest[..rest.len() - 1]) {
                self.i += 1;
            } else {
                let attached = rest.find('a').is_some_and(|a| {
                    cl(&rest[..a])
                        && !rest[a + 1..].is_empty()
                        && !rest[a + 1..].contains(['\n', '\r', '\u{2028}', '\u{2029}'])
                });
                let only_cl = !rest.is_empty() && cl(rest);
                if !attached && !only_cl {
                    return self.suffix(self.i - 1);
                }
            }
            if before_a.contains('c') {
                self.reset_environment(None)?;
            }
        }
        self.assignments = false;
        Ok(None)
    }

    fn env_split_string(&mut self, flag: &str) -> R<Option<Vec<Word>>> {
        let separated = flag == "-S" || flag == "--split-string";
        let payload = if separated {
            value_at(&self.words, self.i + 1).unwrap_or("").to_string()
        } else if let Some(rest) = flag.strip_prefix("--split-string=") {
            rest.to_string()
        } else {
            flag[2..].to_string()
        };
        self.b.spend(len(&payload) + 1)?;
        validate_env_split_escapes(&payload, self.b)?;
        let scan = scan_shell(&payload, self.b)?;
        if !is_literal_word_list(&scan) {
            return self.suffix(self.i - 1);
        }
        let split = &scan.command(scan.commands[0]).words;
        self.b.spend(2 * self.words.len() + split.len())?;
        let skip = (self.i + if separated { 2 } else { 1 }).min(self.words.len());
        let mut words = self.words[..self.i].to_vec();
        words.extend(split.iter().cloned());
        words.extend(self.words[skip..].iter().cloned());
        self.words = words;
        Ok(None)
    }

    fn env_reset_flag(&mut self, flag: &str) -> R<()> {
        if flag == "-i" || flag == "--ignore-environment" {
            self.reset_environment(None)?;
        }
        if flag == "-u" || flag == "--unset" {
            let name = value_at(&self.words, self.i + 1).unwrap_or("").to_string();
            self.reset_environment(Some(&name))?;
        } else if let Some(name) = flag.strip_prefix("--unset=") {
            self.reset_environment(Some(name))?;
        } else if let Some(name) = flag.strip_prefix("-u") {
            self.reset_environment(Some(name))?;
        }
        Ok(())
    }

    fn env_wrapper(&mut self, name: &str) -> R<Option<Vec<Word>>> {
        self.assignment_only = false;
        self.local = false;
        let env = name == "env";
        let values: &[&str] = if env {
            &ENV_VALUE_OPTIONS
        } else {
            &SUDO_VALUE_OPTIONS
        };
        let flags: &[&str] = if env {
            &ENV_FLAG_OPTIONS
        } else {
            &SUDO_FLAG_OPTIONS
        };
        self.i += 1;
        while let Some(flag) = self.flag_word() {
            self.b.spend(len(&flag) + 1)?;
            if flag == "--" {
                self.i += 1;
                break;
            }
            if env && is_env_split_flag(&flag) {
                if let Some(stop) = self.env_split_string(&flag)? {
                    return Ok(Some(stop));
                }
                continue;
            }
            if env {
                self.env_reset_flag(&flag)?;
            }
            if values.contains(&flag.as_str()) {
                self.i += 2;
            } else if flags.contains(&flag.as_str()) || has_attached_operand(&flag, values) {
                self.i += 1;
            } else {
                return self.suffix(self.i - 1);
            }
        }
        self.assignments = true;
        self.environment_assignments = true;
        Ok(None)
    }

    fn run(&mut self) -> R<Vec<Word>> {
        while self.i < self.words.len() {
            let token = self.words[self.i].clone();
            self.b.spend(len(&token.value) + len(&token.raw) + 1)?;
            let tested = if self.environment_assignments {
                &token.value
            } else {
                &token.raw
            };
            if self.assignments && is_shell_assignment(tested) {
                self.assignment(&token)?;
                self.i += 1;
                continue;
            }
            if !token.quoted && CONTROL_WORDS.contains(&token.value.as_str()) {
                self.i += 1;
                continue;
            }
            let stop = match basename(&token.value) {
                "command" => self.command_builtin(&token)?,
                "exec" => self.exec_builtin()?,
                name @ ("env" | "sudo" | "doas") => self.env_wrapper(name)?,
                _ => return Ok(self.suffix(self.i)?.unwrap_or_default()),
            };
            if let Some(words) = stop {
                return Ok(words);
            }
        }
        Ok(Vec::new())
    }
}

fn executable_words(
    words: &[Word],
    b: &mut Budget,
    inherited: &EnvMap,
    caller: &EnvMap,
) -> R<Normalized> {
    b.spend(inherited.len() + 1)?;
    let mut exec = Exec {
        b,
        caller,
        words: words.to_vec(),
        environments: vec![inherited.clone()],
        prefix_assignments: Vec::new(),
        dynamic_assignments: BTreeSet::new(),
        local: true,
        assignment_only: true,
        i: 0,
        assignments: true,
        environment_assignments: false,
    };
    let words = exec.run()?;
    Ok(Normalized {
        words,
        environments: exec.environments,
        prefix_assignments: exec.prefix_assignments,
        local: exec.local,
        assignment_only: exec.assignment_only,
        dynamic_assignments: exec.dynamic_assignments,
    })
}

const SHELL_LONG_FLAGS: [&str; 6] = [
    "--noprofile",
    "--norc",
    "--posix",
    "--restricted",
    "--verbose",
    "--login",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Data,
    Git,
    Shell,
    Opaque,
    SedExec,
}

#[derive(Debug, Clone)]
struct Role {
    kind: Kind,
    code: Option<String>,
    stdin: bool,
    parts: Vec<String>,
}

impl Role {
    fn of(kind: Kind, stdin: bool) -> Role {
        Role {
            kind,
            code: None,
            stdin,
            parts: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlagKind {
    Opaque,
    Code,
    Stdin,
    ZshOption,
    Operand,
    Plain,
}

fn classify_shell_flag(flag: char, shell: &str) -> FlagKind {
    let bash_or_zsh = shell == "bash" || shell == "zsh";
    if (flag == 'o' || flag == 'O') && !bash_or_zsh {
        return FlagKind::Opaque;
    }
    if flag == 'c' {
        return FlagKind::Code;
    }
    if flag == 's' {
        return FlagKind::Stdin;
    }
    if shell == "zsh" && flag == 'o' {
        return FlagKind::ZshOption;
    }
    if shell == "zsh" && (flag == 'O' || flag == 'b') {
        return FlagKind::Opaque;
    }
    if flag == 'o' || flag == 'O' {
        return FlagKind::Operand;
    }
    if "abefhiklmnprtuvxBCEHPTD".contains(flag) {
        FlagKind::Plain
    } else {
        FlagKind::Opaque
    }
}

fn scan_shell_option_cluster(
    option: &str,
    words: &[Word],
    start: usize,
    shell: &str,
    b: &mut Budget,
) -> R<Option<(usize, bool, bool)>> {
    let mut next = start + 1;
    let mut code = false;
    let mut stdin = false;
    let flags: Vec<char> = option.chars().collect();
    for j in 1..flags.len() {
        b.spend(1)?;
        match classify_shell_flag(flags[j], shell) {
            FlagKind::Opaque => return Ok(None),
            FlagKind::Code => code = true,
            FlagKind::Stdin => stdin = true,
            FlagKind::ZshOption => {
                if j + 1 == flags.len() && next < words.len() {
                    next += 1;
                }
                return Ok(Some((next, code, stdin)));
            }
            FlagKind::Operand => {
                if next < words.len() {
                    next += 1;
                }
            }
            FlagKind::Plain => {}
        }
    }
    Ok(Some((next, code, stdin)))
}

fn shell_role(words: &[Word], b: &mut Budget, shell: &str) -> R<Role> {
    let mut i = 1;
    let mut stdin = false;
    let mut code = false;
    while i < words.len() {
        let option = words[i].value.as_str();
        b.spend(len(option) + 1)?;
        if option == "--" || option == "-" {
            i += 1;
            break;
        }
        if !option.starts_with(['+', '-']) {
            break;
        }
        if option == "--rcfile" || option == "--init-file" {
            i += 2;
            continue;
        }
        if option.starts_with("--") {
            if !SHELL_LONG_FLAGS.contains(&option) {
                return Ok(Role::of(Kind::Opaque, true));
            }
            i += 1;
            continue;
        }
        let Some((next, c, s)) = scan_shell_option_cluster(option, words, i, shell, b)? else {
            return Ok(Role::of(Kind::Opaque, true));
        };
        code = code || c;
        stdin = stdin || s;
        i = next;
    }
    if code {
        return Ok(Role {
            code: value_at(words, i).map(str::to_string),
            ..Role::of(Kind::Shell, false)
        });
    }
    Ok(Role::of(Kind::Shell, stdin || i == words.len()))
}

fn skip_sed_address(s: &[char], i: usize, b: &mut Budget) -> R<Option<usize>> {
    let n = s.len();
    let one = |i: usize, b: &mut Budget| -> R<Option<usize>> {
        if i >= n {
            return Ok(None);
        }
        let c = s[i];
        if c == '$' {
            return Ok(Some(i + 1));
        }
        if c.is_ascii_digit() {
            let mut j = i;
            while j < n && s[j].is_ascii_digit() {
                b.spend(1)?;
                j += 1;
            }
            return Ok(Some(j));
        }
        let delim = if c == '/' {
            Some('/')
        } else if c == '\\' {
            at(s, i + 1)
        } else {
            None
        };
        if let Some(delim) = delim {
            let mut j = if c == '/' { i + 1 } else { i + 2 };
            while j < n {
                b.spend(1)?;
                if s[j] == '\\' {
                    j += 2;
                    continue;
                }
                if s[j] == delim {
                    return Ok(Some(j + 1));
                }
                if s[j] == '\n' {
                    return Ok(None);
                }
                j += 1;
            }
        }
        Ok(None)
    };
    let Some(mut j) = one(i, b)? else {
        return Ok(Some(i));
    };
    if at(s, j) == Some(',') {
        match one(j + 1, b)? {
            Some(second) => j = second,
            None => return Ok(None),
        }
    }
    if at(s, j) == Some('!') {
        j += 1;
    }
    Ok(Some(j))
}

fn read_sed_delimited(s: &[char], start: usize, delim: char, b: &mut Budget) -> R<Option<usize>> {
    let mut j = start;
    while j < s.len() {
        b.spend(1)?;
        if s[j] == '\\' {
            j += 2;
            continue;
        }
        if s[j] == delim {
            return Ok(Some(j));
        }
        if s[j] == '\n' {
            return Ok(None);
        }
        j += 1;
    }
    Ok(None)
}

struct SedStep {
    end: usize,
    parts: Vec<String>,
    stdin_exec: bool,
}

impl SedStep {
    fn data(end: usize) -> SedStep {
        SedStep {
            end,
            parts: Vec::new(),
            stdin_exec: false,
        }
    }
}

fn parse_sed_substitution(
    s: &[char],
    i: usize,
    b: &mut Budget,
    transliterate: bool,
) -> R<Option<(usize, String, bool)>> {
    let Some(delim) = at(s, i + 1) else {
        return Ok(None);
    };
    if delim.is_ascii_alphanumeric() || delim == '\\' || is_js_space(delim) {
        return Ok(None);
    }
    let Some(pattern_end) = read_sed_delimited(s, i + 2, delim, b)? else {
        return Ok(None);
    };
    let Some(replacement_end) = read_sed_delimited(s, pattern_end + 1, delim, b)? else {
        return Ok(None);
    };
    let replacement = slice(s, pattern_end + 1, replacement_end);
    let mut j = replacement_end + 1;
    if transliterate {
        return Ok(Some((j, String::new(), false)));
    }
    let mut exec = false;
    while j < s.len() && "0123456789gGpPiImMe".contains(s[j]) {
        b.spend(1)?;
        if s[j] == 'e' {
            exec = true;
        }
        j += 1;
    }
    if at(s, j) == Some('w') {
        while j < s.len() && s[j] != '\n' {
            b.spend(1)?;
            j += 1;
        }
    }
    Ok(Some((j, replacement, exec)))
}

fn assert_sed_literal(text: &str) -> R<()> {
    if text.contains('\\') {
        return Err(Stop::Sed);
    }
    Ok(())
}

fn read_sed_execute(s: &[char], i: usize, b: &mut Budget) -> R<SedStep> {
    let mut j = i + 1;
    while j < s.len() && (s[j] == ' ' || s[j] == '\t') {
        b.spend(1)?;
        j += 1;
    }
    if j < s.len() && s[j] != '\n' && s[j] != ';' {
        let mut end = j;
        while end < s.len() && s[end] != '\n' {
            b.spend(1)?;
            end += 1;
        }
        let operand = slice(s, j, end);
        assert_sed_literal(&operand)?;
        return Ok(SedStep {
            end,
            parts: vec![operand],
            stdin_exec: true,
        });
    }
    Ok(SedStep {
        end: j,
        parts: Vec::new(),
        stdin_exec: true,
    })
}

fn read_sed_until(s: &[char], i: usize, stops: &str, b: &mut Budget) -> R<SedStep> {
    let mut end = i + 1;
    while end < s.len() && !stops.contains(s[end]) {
        b.spend(1)?;
        end += 1;
    }
    Ok(SedStep::data(end))
}

fn read_sed_command(s: &[char], i: usize, b: &mut Budget) -> R<Option<SedStep>> {
    let letter = s[i];
    if letter == 's' {
        let Some((end, replacement, exec)) = parse_sed_substitution(s, i, b, false)? else {
            return Ok(None);
        };
        if !exec {
            return Ok(Some(SedStep::data(end)));
        }
        assert_sed_literal(&replacement)?;
        let parts = if replacement.is_empty() {
            Vec::new()
        } else {
            vec![replacement]
        };
        return Ok(Some(SedStep {
            end,
            parts,
            stdin_exec: true,
        }));
    }
    if letter == 'y' {
        return Ok(parse_sed_substitution(s, i, b, true)?.map(|(end, _, _)| SedStep::data(end)));
    }
    if letter == 'e' {
        return read_sed_execute(s, i, b).map(Some);
    }
    if "btT:".contains(letter) {
        return read_sed_until(s, i, ";\n", b).map(Some);
    }
    if "acirwWqQ".contains(letter) {
        return read_sed_until(s, i, "\n", b).map(Some);
    }
    if "dDgGhHlnNpPxFzv=".contains(letter) {
        return Ok(Some(SedStep::data(i + 1)));
    }
    Ok(None)
}

fn sed_exec_parts(script: &str, b: &mut Budget) -> R<Option<(Vec<String>, bool)>> {
    if script.contains('\0') {
        return Ok(None);
    }
    let s: Vec<char> = script.chars().collect();
    let mut parts = Vec::new();
    let mut stdin_exec = false;
    let mut i = 0;
    while i < s.len() {
        b.spend(1)?;
        let c = s[i];
        if " \t\n;{}".contains(c) {
            i += 1;
            continue;
        }
        if c == '#' {
            while i < s.len() && s[i] != '\n' {
                b.spend(1)?;
                i += 1;
            }
            continue;
        }
        if c == '\\' {
            return Ok(None);
        }
        let Some(addressed) = skip_sed_address(&s, i, b)? else {
            return Ok(None);
        };
        if addressed >= s.len() {
            break;
        }
        let Some(step) = read_sed_command(&s, addressed, b)?.filter(|step| step.end > addressed)
        else {
            return Ok(None);
        };
        parts.extend(step.parts);
        stdin_exec = stdin_exec || step.stdin_exec;
        i = step.end;
    }
    Ok(Some((parts, stdin_exec)))
}

const SED_LONG_FLAGS: [&str; 10] = [
    "--quiet",
    "--silent",
    "--null-data",
    "--zero-terminated",
    "--posix",
    "--regexp-extended",
    "--sandbox",
    "--separate",
    "--unbuffered",
    "--follow-symlinks",
];

fn sed_script_parts(words: &[Word], b: &mut Budget) -> R<Option<Vec<String>>> {
    let mut scripts = Vec::new();
    let mut positionals: Vec<String> = Vec::new();
    let mut i = 1;
    while i < words.len() {
        let raw = words[i].value.as_str();
        b.spend(len(raw) + 1)?;
        if raw == "--" {
            i += 1;
            while i < words.len() {
                positionals.push(words[i].value.clone());
                b.spend(len(&words[i].value) + 1)?;
                i += 1;
            }
            break;
        }
        if raw == "--expression" {
            let Some(next) = words.get(i + 1) else {
                return Ok(None);
            };
            scripts.push(next.value.clone());
            i += 2;
            continue;
        }
        if let Some(rest) = raw.strip_prefix("--expression=") {
            scripts.push(rest.to_string());
            i += 1;
            continue;
        }
        if raw.starts_with("--") {
            if SED_LONG_FLAGS.contains(&raw) {
                i += 1;
                continue;
            }
            return Ok(None);
        }
        if raw.starts_with('-') && raw.len() > 1 {
            if raw == "-e" {
                let Some(next) = words.get(i + 1) else {
                    return Ok(None);
                };
                scripts.push(next.value.clone());
                i += 2;
                continue;
            }
            if raw == "-f" {
                return Ok(None);
            }
            if flag_matches(raw, "-", "nsEruzb")
                || raw
                    .strip_prefix("-l")
                    .is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
            {
                i += 1;
                continue;
            }
            return Ok(None);
        }
        positionals.push(raw.to_string());
        i += 1;
    }
    if scripts.is_empty() {
        let Some(first) = positionals.into_iter().next() else {
            return Ok(None);
        };
        scripts.push(first);
    }
    Ok(Some(scripts))
}

fn is_literal_node_script(words: &[Word], name: &str) -> bool {
    (name == "node" || name == "node.exe")
        && !words[0].dynamic
        && words.get(1).is_some_and(|w| {
            !w.dynamic && !w.value.is_empty() && w.value != "-" && !w.value.starts_with('-')
        })
}

fn command_role(words: &[Word], b: &mut Budget) -> R<Role> {
    if words.is_empty() {
        return Ok(Role::of(Kind::Data, false));
    }
    b.spend(len(&words[0].value) + 1)?;
    let name = basename(&words[0].value);
    if is_git_executable(&words[0].value) {
        return Ok(Role::of(Kind::Git, false));
    }
    if SHELLS.contains(&name) {
        return shell_role(words, b, name);
    }
    if name == "eval" {
        for word in words {
            b.spend(len(&word.value) + 3)?;
        }
        let skip = if value_at(words, 1) == Some("--") {
            2
        } else {
            1
        };
        let code = words[skip..]
            .iter()
            .map(|w| w.value.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        return Ok(Role {
            code: Some(code),
            ..Role::of(Kind::Shell, false)
        });
    }
    if name == "sed" {
        let Some(scripts) = sed_script_parts(words, b)? else {
            return Ok(Role::of(Kind::Opaque, true));
        };
        let mut parts = Vec::new();
        let mut stdin_exec = false;
        for script in scripts {
            let Some((found, exec)) = sed_exec_parts(&script, b)? else {
                return Ok(Role::of(Kind::Opaque, true));
            };
            parts.extend(found);
            stdin_exec = stdin_exec || exec;
        }
        if !parts.is_empty() || stdin_exec {
            return Ok(Role {
                parts,
                ..Role::of(Kind::SedExec, true)
            });
        }
        return Ok(Role::of(Kind::Data, false));
    }
    if DATA_COMMANDS.contains(&name) || is_literal_node_script(words, name) {
        return Ok(Role::of(Kind::Data, false));
    }
    Ok(Role::of(Kind::Opaque, true))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Out,
    Away,
    Next,
    Unknown,
}

type Fds = BTreeMap<String, Target>;

fn to_reader() -> Fds {
    Fds::from([
        ("1".to_string(), Target::Out),
        ("2".to_string(), Target::Away),
    ])
}

fn reaches(target: Option<Target>, downstream: bool) -> bool {
    matches!(target, Some(Target::Out | Target::Unknown))
        || (target == Some(Target::Next) && downstream)
}

fn descriptor_number(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit())
}

fn file_target(path: &str, fds: &Fds) -> Target {
    let fd = match path {
        "/dev/stdout" => Some("1"),
        "/dev/stderr" => Some("2"),
        _ => path
            .strip_prefix("/dev/fd/")
            .or_else(|| path.strip_prefix("/proc/self/fd/"))
            .filter(|d| descriptor_number(d)),
    };
    fd.map_or(Target::Away, |fd| {
        fds.get(fd).copied().unwrap_or(Target::Away)
    })
}

fn redirected_fds(fds: &Fds, redirects: &[Redirect], b: &mut Budget) -> R<Fds> {
    let mut result = fds.clone();
    for redirect in redirects {
        b.spend(1)?;
        apply_redirect(&mut result, redirect);
    }
    Ok(result)
}

fn copy_descriptor(fds: &mut Fds, fd: &str, source: &str, moved: bool) {
    let target = fds.get(source).copied().unwrap_or(Target::Away);
    if moved && source != fd {
        fds.insert(source.to_string(), Target::Away);
    }
    fds.insert(fd.to_string(), target);
}

fn apply_redirect(fds: &mut Fds, redirect: &Redirect) {
    let operator = redirect.operator.as_str();
    let copies = operator == ">&" || (operator == "<&" && redirect.fd.is_some());
    if operator != ">" && operator != ">>" && !copies {
        return;
    }
    let fd = redirect.fd.clone().unwrap_or_else(|| "1".to_string());
    let target = redirect.word.value.as_str();
    let copied = if copies {
        let digits = target.strip_suffix('-').unwrap_or(target);
        descriptor_number(digits).then_some((digits, digits.len() != target.len()))
    } else {
        None
    };
    if redirect.word.dynamic {
        fds.insert(fd, Target::Unknown);
    } else if copies && target == "-" {
        fds.insert(fd, Target::Away);
    } else if let Some((source, moved)) = copied {
        copy_descriptor(fds, &fd, source, moved);
    } else if operator == "<&" {
        fds.insert(fd, Target::Unknown);
    } else {
        let file = file_target(target, fds);
        fds.insert(fd, file);
        if operator == ">&" && redirect.fd.is_none() {
            fds.insert("2".to_string(), file);
        }
    }
}

const IGNORES_STDIN: [&str; 5] = ["echo", "printf", ":", "true", "false"];

#[derive(Debug, Clone)]
struct Source {
    text: String,
    opaque: bool,
}

fn group_sources(body: &str, b: &mut Budget, fds: &Fds) -> R<Vec<Source>> {
    let mut written: Vec<Source> = Vec::new();
    let mut group_fds = fds.clone();
    let scan = scan_shell(body, b)?;
    for &id in &scan.commands {
        let inner = scan.command(id);
        if inner.words.len() == 1
            && inner.words[0].value == "exec"
            && inner.pipe_from.is_none()
            && !inner.pipe_to
        {
            let redirected = redirected_fds(&group_fds, &inner.redirects, b)?;
            for (fd, target) in redirected {
                if reaches(Some(target), false) && !reaches(group_fds.get(&fd).copied(), false) {
                    group_fds.insert(fd, target);
                }
            }
            continue;
        }
        if !inner.pipe_to {
            written.extend(pipeline_sources(&scan, id, b, &group_fds)?);
        }
    }
    if written.len() > 1 {
        let text = written.iter().map(|s| s.text.as_str()).collect();
        let opaque = written.iter().any(|s| s.opaque);
        written.push(Source { text, opaque });
    }
    Ok(written)
}

fn decode_space_escapes(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let decoded = match chars.peek() {
                Some('n') => Some('\n'),
                Some('t') => Some('\t'),
                Some('r') => Some('\r'),
                Some('v') => Some('\u{b}'),
                Some('f') => Some('\u{c}'),
                Some('\\') => Some('\\'),
                _ => None,
            };
            if let Some(decoded) = decoded {
                chars.next();
                out.push(decoded);
                continue;
            }
        }
        out.push(c);
    }
    out
}

fn echo_text(words: &[Word]) -> String {
    let mut first = 1;
    while first < words.len() && flag_matches(&words[first].value, "-", "neE") {
        first += 1;
    }
    let text = words[first.min(words.len())..]
        .iter()
        .map(|w| w.value.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if words[1.min(first)..first]
        .iter()
        .any(|w| w.value.contains('n'))
    {
        text
    } else {
        format!("{text}\n")
    }
}

fn printf_pieces(format: &str) -> Vec<String> {
    let mut pieces = vec![String::new()];
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars
            .peek()
            .copied()
            .filter(|n| !matches!(n, '\n' | '\r' | '\u{2028}' | '\u{2029}'));
        match (c, next) {
            ('%', Some(n)) => {
                chars.next();
                pieces.push(format!("%{n}"));
                pieces.push(String::new());
            }
            _ => pieces.last_mut().map_or((), |p| p.push(c)),
        }
    }
    pieces
}

fn printf_text(words: &[Word], b: &mut Budget) -> R<Option<String>> {
    let mut index = 1;
    if value_at(words, index) == Some("--") {
        index += 1;
    }
    let format = value_at(words, index).unwrap_or("");
    let args: Vec<&str> = words
        .iter()
        .skip(index + 1)
        .map(|w| w.value.as_str())
        .collect();
    let pieces = printf_pieces(format);
    let conversions = || pieces.iter().skip(1).step_by(2);
    if conversions().any(|c| !["%s", "%b", "%c", "%%"].contains(&c.as_str())) {
        return Ok(None);
    }
    let consumes = conversions().any(|c| c != "%%");
    let mut output = String::new();
    let mut next = 0;
    loop {
        for (i, piece) in pieces.iter().enumerate() {
            let text = if i % 2 == 0 {
                decode_space_escapes(piece)
            } else if piece == "%%" {
                "%".to_string()
            } else {
                let arg = args.get(next).copied().unwrap_or("");
                next += 1;
                match piece.as_str() {
                    "%c" => arg.chars().take(1).collect(),
                    "%b" => decode_space_escapes(arg),
                    _ => arg.to_string(),
                }
            };
            b.spend(len(&text) + 1)?;
            output.push_str(&text);
        }
        if !(consumes && next < args.len()) {
            break;
        }
    }
    Ok(Some(output))
}

fn group_context(stage_fds: &Fds, downstream: bool) -> Fds {
    stage_fds
        .iter()
        .map(|(fd, target)| {
            let mapped = if !reaches(Some(*target), downstream) {
                Target::Away
            } else if *target == Target::Unknown {
                Target::Unknown
            } else {
                Target::Out
            };
            (fd.clone(), mapped)
        })
        .collect()
}

fn opaque_source(words: &[Word], b: &mut Budget) -> R<Source> {
    let text = words
        .iter()
        .map(|w| w.value.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    b.spend(2 * len(&text) + 1)?;
    let text = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_$=.+-".contains(c) {
                c
            } else {
                ' '
            }
        })
        .collect();
    Ok(Source { text, opaque: true })
}

enum Literal {
    Text(String),
    Null,
    Undefined,
}

fn literal_text(name: &str, words: &[Word], b: &mut Budget) -> R<Literal> {
    if name == "echo" {
        return Ok(Literal::Text(echo_text(words)));
    }
    if name == "printf" && value_at(words, 1) != Some("-v") {
        return Ok(printf_text(words, b)?.map_or(Literal::Null, Literal::Text));
    }
    Ok(Literal::Undefined)
}

fn here_sources(redirects: &[Redirect]) -> Vec<Source> {
    redirects
        .iter()
        .filter_map(|r| match r.operator.as_str() {
            "<<<" => Some(r.word.value.clone()),
            "<<" | "<<-" => Some(r.body.clone()),
            _ => None,
        })
        .map(|text| Source {
            text,
            opaque: false,
        })
        .collect()
}

fn stage_sources(
    scan: &Scan,
    id: usize,
    b: &mut Budget,
    stage_fds: &Fds,
    downstream: bool,
) -> R<(Vec<Source>, bool)> {
    let current = scan.command(id);
    let mut sources = Vec::new();
    let stdout_reaches = reaches(stage_fds.get("1").copied(), downstream);
    if let Some(closed) = current.closed_scope {
        let context = group_context(stage_fds, downstream);
        sources.extend(group_sources(&scan.scopes[closed].body, b, &context)?);
    }
    b.spend(current.words.len() + 1)?;
    let empty = EnvMap::new();
    let words = executable_words(&current.words, b, &empty, &empty)?.words;
    for word in &words {
        b.spend(len(&word.value) + 3)?;
    }
    let name = basename(value_at(&words, 0).unwrap_or(""));
    let literal = literal_text(name, &words, b)?;
    if let (true, Literal::Text(text)) = (stdout_reaches, &literal) {
        sources.push(Source {
            text: text.clone(),
            opaque: false,
        });
    }
    let unmodeled = !DATA_COMMANDS.contains(&name) || matches!(literal, Literal::Null);
    if unmodeled && (stdout_reaches || reaches(stage_fds.get("2").copied(), downstream)) {
        sources.push(opaque_source(&words, b)?);
    }
    let forwards = stdout_reaches && !IGNORES_STDIN.contains(&name);
    if forwards {
        sources.extend(here_sources(&current.redirects));
    }
    let own_stdin = current
        .redirects
        .iter()
        .any(|r| r.operator.starts_with('<') && r.fd.as_deref().unwrap_or("0") == "0");
    Ok((sources, forwards && !own_stdin))
}

fn pipeline_sources(scan: &Scan, command: usize, b: &mut Budget, fds: &Fds) -> R<Vec<Source>> {
    let mut sources = Vec::new();
    let mut downstream = true;
    let mut current = Some(command);
    while let Some(id) = current {
        let mut base = fds.clone();
        if id != command {
            base.insert("1".to_string(), Target::Next);
        }
        let stage_fds = redirected_fds(&base, &scan.command(id).redirects, b)?;
        let (stage, next) = stage_sources(scan, id, b, &stage_fds, downstream)?;
        sources.extend(stage);
        downstream = next;
        current = scan.command(id).pipe_from;
    }
    Ok(sources)
}

const DECLARATIONS: [&str; 5] = ["export", "declare", "typeset", "readonly", "unset"];

#[derive(Debug, Clone, Default)]
struct ShellState {
    variables: EnvMap,
    exported: BTreeSet<String>,
    readonly: BTreeSet<String>,
}

type State = Rc<ShellState>;

fn shell_state(environment: &EnvMap, b: &mut Budget) -> R<State> {
    b.spend(2 * environment.len() + 1)?;
    Ok(Rc::new(ShellState {
        variables: environment.clone(),
        exported: environment.keys().cloned().collect(),
        readonly: BTreeSet::new(),
    }))
}

fn copy_shell_state(state: &ShellState, b: &mut Budget) -> R<ShellState> {
    b.spend(state.variables.len() + state.exported.len() + state.readonly.len() + 1)?;
    Ok(state.clone())
}

fn exported_environment(state: &ShellState, b: &mut Budget) -> R<EnvMap> {
    b.spend(state.exported.len() + 1)?;
    Ok(state
        .exported
        .iter()
        .filter_map(|name| Some((name.clone(), state.variables.get(name)?.clone())))
        .collect())
}

struct Declaration {
    name: String,
    exported: Option<bool>,
    readonly: bool,
    passive: bool,
    uncertain: bool,
    index: usize,
}

fn apply_declaration_flag(declaration: &mut Declaration, flag: &str) {
    let name = declaration.name.as_str();
    if name == "export" && flag_matches(flag, "-", "npf") {
        if flag.contains('n') {
            declaration.exported = Some(false);
        }
        declaration.passive = declaration.passive || flag.contains('f');
        return;
    }
    if (name == "declare" || name == "typeset") && flag_matches(flag, "+-", "xrgpf") {
        if flag.contains('x') {
            declaration.exported = Some(flag.starts_with('-'));
        }
        if flag.starts_with('-') && flag.contains('r') {
            declaration.readonly = true;
        }
        declaration.passive = declaration.passive || flag.contains(['p', 'f']);
        return;
    }
    if name == "readonly" && flag_matches(flag, "-", "pf") {
        declaration.passive = declaration.passive || flag.contains('f');
        return;
    }
    if name == "unset" && flag_matches(flag, "-", "vf") {
        declaration.passive = declaration.passive || flag.contains('f');
        return;
    }
    declaration.uncertain = true;
}

fn parse_declaration_flags(
    name: &str,
    words: &[Word],
    b: &mut Budget,
    uncertain: bool,
) -> R<Declaration> {
    let mut declaration = Declaration {
        name: name.to_string(),
        exported: (name == "export").then_some(true),
        readonly: name == "readonly",
        passive: false,
        uncertain,
        index: 1,
    };
    while declaration.index < words.len() {
        let flag = words[declaration.index].value.as_str();
        b.spend(len(flag) + 1)?;
        if flag == "--" {
            declaration.index += 1;
            break;
        }
        if !flag.starts_with(['+', '-']) {
            break;
        }
        apply_declaration_flag(&mut declaration, flag);
        declaration.index += 1;
    }
    Ok(declaration)
}

fn apply_declaration(
    current: &mut ShellState,
    key: &str,
    has_equals: bool,
    declaration: &Declaration,
) {
    if declaration.name == "unset" {
        if !has_equals && !current.readonly.contains(key) {
            current.variables.remove(key);
            current.exported.remove(key);
        }
        return;
    }
    if declaration.exported == Some(true) || declaration.uncertain {
        current.exported.insert(key.to_string());
    } else if declaration.exported == Some(false) {
        current.exported.remove(key);
    }
    if declaration.readonly || declaration.uncertain {
        current.readonly.insert(key.to_string());
    }
}

struct Mutation {
    handled: bool,
    changed: bool,
    uncertain: bool,
    states: Vec<ShellState>,
}

fn assign(
    states: &mut Vec<ShellState>,
    name: &str,
    value: &str,
    dynamic: bool,
    append: bool,
    b: &mut Budget,
) -> R<()> {
    let count = states.len();
    b.spend(count + 1)?;
    for n in 0..count {
        if states[n].readonly.contains(name) {
            continue;
        }
        let prior = states[n].variables.get(name).cloned();
        let values = assignment_values(prior.as_deref(), value, append, dynamic, b)?;
        for alternative in &values[1..] {
            let mut variant = copy_shell_state(&states[n], b)?;
            variant
                .variables
                .insert(name.to_string(), alternative.clone());
            states.push(variant);
        }
        states[n]
            .variables
            .insert(name.to_string(), values[0].clone());
    }
    Ok(())
}

fn assign_prefixes(
    states: &mut Vec<ShellState>,
    prefix: &[(String, Vec<Op>)],
    b: &mut Budget,
) -> R<()> {
    b.spend(prefix.len() + 1)?;
    for (key, operations) in prefix {
        b.spend(operations.len() + 1)?;
        for op in operations {
            assign(states, key, &op.value, op.dynamic, op.append, b)?;
        }
    }
    Ok(())
}

fn update_shell_state(
    state: ShellState,
    normalized: &Normalized,
    assignment_only: bool,
    b: &mut Budget,
) -> R<Mutation> {
    let mut states = vec![state];
    let result = |handled, changed, uncertain, states| Mutation {
        handled,
        changed,
        uncertain,
        states,
    };
    if !normalized.local {
        return Ok(result(false, false, false, states));
    }
    let prefix = &normalized.prefix_assignments;
    if assignment_only {
        assign_prefixes(&mut states, prefix, b)?;
        return Ok(result(
            true,
            !prefix.is_empty(),
            !normalized.dynamic_assignments.is_empty(),
            states,
        ));
    }
    let words = &normalized.words;
    let Some(name) = value_at(words, 0).filter(|n| DECLARATIONS.contains(n)) else {
        return Ok(result(false, false, false, states));
    };
    let declaration =
        parse_declaration_flags(name, words, b, !normalized.dynamic_assignments.is_empty())?;
    if declaration.passive && !declaration.uncertain {
        return Ok(result(true, false, false, states));
    }
    let mut changed = !prefix.is_empty();
    assign_prefixes(&mut states, prefix, b)?;
    for word in words.iter().skip(declaration.index) {
        let value = word.value.as_str();
        b.spend(2 * len(value) + 1)?;
        let equals = value.find('=');
        let append = equals.is_some_and(|e| e > 0 && value[..e].ends_with('+'));
        let key = match equals {
            None => value,
            Some(e) => &value[..if append { e - 1 } else { e }],
        };
        if !is_git_env_name(key) {
            continue;
        }
        changed = true;
        if let Some(e) = equals.filter(|_| name != "unset") {
            assign(&mut states, key, &value[e + 1..], word.dynamic, append, b)?;
        }
        b.spend(states.len() + 1)?;
        for current in &mut states {
            apply_declaration(current, key, equals.is_some(), &declaration);
        }
    }
    Ok(result(true, changed, declaration.uncertain, states))
}

struct Context {
    states: Vec<State>,
}

#[derive(Clone)]
struct CommandTask {
    text: Rc<str>,
    opaque: bool,
    scan: Rc<Scan>,
    map: usize,
    command: usize,
    nested_done: bool,
    command_context: Option<usize>,
}

enum Task {
    Text {
        text: Rc<str>,
        opaque: bool,
        context: usize,
    },
    Command(CommandTask),
    Merge {
        into: usize,
        context: usize,
    },
}

struct Child {
    code: String,
    opaque: bool,
    environment: EnvMap,
}

struct Frame {
    task: CommandTask,
    context: usize,
    parent: usize,
    conditional: bool,
    alternatives: Vec<State>,
    children: Vec<Child>,
    same_shell_code: Option<String>,
    changed: bool,
}

struct Checker<'a> {
    b: &'a mut Budget,
    pending: Vec<Task>,
    contexts: Vec<Context>,
    maps: Vec<HashMap<usize, usize>>,
}

impl Checker<'_> {
    fn new_context(&mut self, states: Vec<State>) -> usize {
        self.contexts.push(Context { states });
        self.contexts.len() - 1
    }

    fn fresh_context(&mut self, environment: &EnvMap) -> R<usize> {
        let state = shell_state(environment, self.b)?;
        Ok(self.new_context(vec![state]))
    }

    fn copy_context(&mut self, context: usize) -> R<usize> {
        let states = self.contexts[context].states.clone();
        self.b.spend(states.len() + 1)?;
        let mut copied = Vec::with_capacity(states.len());
        for state in states {
            copied.push(Rc::new(copy_shell_state(&state, self.b)?));
        }
        Ok(self.new_context(copied))
    }

    fn enqueue(&mut self, text: &str, opaque: bool, context: usize) -> R<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.b.spend(len(text) + 1)?;
        self.pending.push(Task::Text {
            text: Rc::from(text),
            opaque,
            context,
        });
        Ok(())
    }

    fn inspect_opaque(
        &mut self,
        words: &[Word],
        text: &str,
        environment: &EnvMap,
    ) -> R<Option<String>> {
        for index in 0..words.len() {
            let value = words[index].value.as_str();
            self.b.spend(len(value) + 1)?;
            if is_git_executable(value) {
                if let Some(reason) = check_git_words(words, self.b, index, environment)? {
                    return Ok(Some(reason));
                }
            }
            if value != text
                && value.to_ascii_lowercase().contains("git")
                && value.chars().any(|c| is_js_space(c) || "'\"()".contains(c))
            {
                let context = self.fresh_context(environment)?;
                self.enqueue(value, true, context)?;
            }
        }
        Ok(None)
    }

    fn expand_text(&mut self, text: Rc<str>, opaque: bool, context: usize) -> R<()> {
        let scan = Rc::new(scan_shell(&text, self.b)?);
        self.maps.push(HashMap::from([(ROOT_SCOPE, context)]));
        let map = self.maps.len() - 1;
        self.b.spend(scan.commands.len() + 1)?;
        for &command in scan.commands.iter().rev() {
            self.pending.push(Task::Command(CommandTask {
                text: text.clone(),
                opaque,
                scan: scan.clone(),
                map,
                command,
                nested_done: false,
                command_context: None,
            }));
        }
        Ok(())
    }

    fn exit_scope(&mut self, task: &CommandTask, closing: usize) -> R<()> {
        let scope = &task.scan.scopes[closing];
        let map = &self.maps[task.map];
        let exited = map.get(&closing).copied();
        let enclosing = scope.parent.and_then(|p| map.get(&p).copied());
        if let (true, Some(exited), Some(enclosing)) = (scope.pipeline_last, exited, enclosing) {
            let states = self.contexts[exited].states.clone();
            self.b.spend(states.len() + 1)?;
            self.contexts[enclosing].states.extend(states);
        }
        Ok(())
    }

    fn resolve_scope(&mut self, task: &CommandTask) -> R<usize> {
        let scopes = &task.scan.scopes;
        let own = task.scan.command(task.command).scope;
        let mut missing = Vec::new();
        let mut scope = own;
        while !self.maps[task.map].contains_key(&scope) {
            self.b.spend(1)?;
            missing.push(scope);
            scope = scopes[scope].parent.unwrap_or(ROOT_SCOPE);
        }
        while let Some(scope) = missing.pop() {
            let parent = self.maps[task.map][&scopes[scope].parent.unwrap_or(ROOT_SCOPE)];
            let context = if scopes[scope].isolated {
                self.copy_context(parent)?
            } else {
                parent
            };
            self.maps[task.map].insert(scope, context);
        }
        Ok(self.maps[task.map][&own])
    }

    fn is_conditional(&mut self, scan: &Scan, scope: usize) -> R<bool> {
        let mut conditional = false;
        let mut current = Some(scope);
        while let Some(id) = current {
            self.b.spend(1)?;
            conditional = conditional || scan.scopes[id].conditional;
            current = scan.scopes[id].parent;
        }
        Ok(conditional)
    }

    fn collect_stdin_sources(
        &mut self,
        frame: &mut Frame,
        role: &Role,
        environment: &EnvMap,
    ) -> R<()> {
        let opaque = role.kind == Kind::Opaque;
        let scan = frame.task.scan.clone();
        let command = scan.command(frame.task.command);
        for code in here_sources(&command.redirects) {
            frame.children.push(Child {
                code: code.text,
                opaque,
                environment: environment.clone(),
            });
        }
        if let Some(from) = command.pipe_from {
            for source in pipeline_sources(&scan, from, self.b, &to_reader())? {
                frame.children.push(Child {
                    code: source.text,
                    opaque: source.opaque || opaque,
                    environment: environment.clone(),
                });
            }
        }
        Ok(())
    }

    fn inspect_environment(
        &mut self,
        frame: &mut Frame,
        role: &Role,
        normalized: &Normalized,
        environment: &EnvMap,
    ) -> R<Option<String>> {
        let scan = frame.task.scan.clone();
        let command = scan.command(frame.task.command);
        let words = &normalized.words;
        let reason = if frame.task.opaque || role.kind == Kind::Opaque {
            let text = frame.task.text.clone();
            self.inspect_opaque(&command.words, &text, environment)?
        } else if role.kind == Kind::Git {
            check_git_words(words, self.b, 0, environment)?
        } else {
            None
        };
        if reason.is_some() {
            return Ok(reason);
        }
        if let Some(code) = role.code.as_ref().filter(|c| !c.is_empty()) {
            if normalized.local && value_at(words, 0) == Some("eval") {
                frame.same_shell_code = Some(code.clone());
            } else {
                frame.children.push(Child {
                    code: code.clone(),
                    opaque: false,
                    environment: environment.clone(),
                });
            }
        }
        if role.kind == Kind::SedExec {
            for part in &role.parts {
                self.b.spend(len(part) + 1)?;
                frame.children.push(Child {
                    code: part.clone(),
                    opaque: false,
                    environment: environment.clone(),
                });
            }
        }
        if role.stdin {
            self.collect_stdin_sources(frame, role, environment)?;
        }
        Ok(None)
    }

    fn inspect_state(&mut self, frame: &mut Frame, state: &State) -> R<Option<String>> {
        let scan = frame.task.scan.clone();
        let command = scan.command(frame.task.command);
        let inherited = exported_environment(state, self.b)?;
        let normalized = executable_words(&command.words, self.b, &inherited, &state.variables)?;
        let next = copy_shell_state(state, self.b)?;
        let eval_prefix = normalized.local
            && value_at(&normalized.words, 0) == Some("eval")
            && !normalized.prefix_assignments.is_empty();
        let assignment_only = normalized.assignment_only || eval_prefix;
        let mut mutation = update_shell_state(next, &normalized, assignment_only, self.b)?;
        if eval_prefix {
            frame.alternatives.push(state.clone());
            self.b
                .spend(mutation.states.len() * (normalized.prefix_assignments.len() + 1))?;
            for variant in &mut mutation.states {
                for (name, _) in &normalized.prefix_assignments {
                    variant.exported.insert(name.clone());
                }
            }
        }
        self.b.spend(mutation.states.len() + 1)?;
        frame
            .alternatives
            .extend(mutation.states.into_iter().map(Rc::new));
        if mutation.changed && (frame.conditional || mutation.uncertain) {
            frame.alternatives.push(state.clone());
        }
        frame.changed = frame.changed || mutation.changed;
        if mutation.handled && !eval_prefix {
            return Ok(None);
        }
        let role = command_role(&normalized.words, self.b)?;
        self.b.spend(normalized.environments.len() + 1)?;
        for environment in &normalized.environments {
            if let Some(reason) =
                self.inspect_environment(frame, &role, &normalized, environment)?
            {
                return Ok(Some(reason));
            }
        }
        Ok(None)
    }

    fn finish_command(&mut self, frame: Frame) -> R<()> {
        let command = frame.task.scan.command(frame.task.command);
        self.contexts[frame.context].states = frame.alternatives;
        if command.pipe_from.is_some()
            && !command.pipe_to
            && !command.background
            && (frame.changed || frame.same_shell_code.is_some())
        {
            self.pending.push(Task::Merge {
                into: frame.parent,
                context: frame.context,
            });
        }
        for child in frame.children {
            let context = self.fresh_context(&child.environment)?;
            self.enqueue(&child.code, child.opaque, context)?;
        }
        if let Some(code) = frame.same_shell_code {
            let evaluated = if frame.conditional {
                self.copy_context(frame.context)?
            } else {
                frame.context
            };
            if frame.conditional {
                self.pending.push(Task::Merge {
                    into: frame.context,
                    context: evaluated,
                });
            }
            self.enqueue(&code, false, evaluated)?;
        }
        Ok(())
    }

    fn process_command(&mut self, task: CommandTask) -> R<Option<String>> {
        let scan = task.scan.clone();
        let command = scan.command(task.command);
        if let Some(closing) = command.scope_exit {
            self.exit_scope(&task, closing)?;
            return Ok(None);
        }
        let parent = self.resolve_scope(&task)?;
        let isolated = command.pipe_from.is_some() || command.pipe_to || command.background;
        let context = match task.command_context {
            Some(context) => context,
            None if isolated => self.copy_context(parent)?,
            None => parent,
        };
        if !task.nested_done && !command.nested.is_empty() {
            self.pending.push(Task::Command(CommandTask {
                nested_done: true,
                command_context: Some(context),
                ..task.clone()
            }));
            self.b.spend(command.nested.len() + 1)?;
            for nested in command.nested.iter().rev() {
                let copied = self.copy_context(context)?;
                self.enqueue(nested, false, copied)?;
            }
            return Ok(None);
        }
        let conditional = self.is_conditional(&scan, command.scope)?;
        let mut frame = Frame {
            task,
            context,
            parent,
            conditional,
            alternatives: Vec::new(),
            children: Vec::new(),
            same_shell_code: None,
            changed: false,
        };
        let states = self.contexts[context].states.clone();
        self.b.spend(states.len() + 1)?;
        for state in &states {
            if let Some(reason) = self.inspect_state(&mut frame, state)? {
                return Ok(Some(reason));
            }
        }
        self.finish_command(frame)?;
        Ok(None)
    }

    fn run(&mut self) -> R<Option<String>> {
        while let Some(task) = self.pending.pop() {
            match task {
                Task::Merge { into, context } => {
                    let states = self.contexts[context].states.clone();
                    self.b.spend(states.len() + 1)?;
                    self.contexts[into].states.extend(states);
                }
                Task::Text {
                    text,
                    opaque,
                    context,
                } => self.expand_text(text, opaque, context)?,
                Task::Command(task) => {
                    if let Some(reason) = self.process_command(task)? {
                        return Ok(Some(reason));
                    }
                }
            }
        }
        Ok(None)
    }
}

pub fn check_command_with_budget(input: &str, budget: &mut Budget) -> Option<String> {
    let mut checker = Checker {
        b: budget,
        pending: Vec::new(),
        contexts: Vec::new(),
        maps: Vec::new(),
    };
    let outcome = checker.fresh_context(&EnvMap::new()).and_then(|context| {
        checker.pending.push(Task::Text {
            text: Rc::from(input),
            opaque: false,
            context,
        });
        checker.run()
    });
    match outcome {
        Ok(reason) => reason,
        Err(Stop::EnvSplit) => Some("BLOCKED: Unsupported env split-string escape; hook-bypass safety could not be established.".to_string()),
        Err(Stop::Sed) => Some("BLOCKED: Unsupported sed script escape; hook-bypass safety could not be established.".to_string()),
        Err(Stop::Budget) => Some("BLOCKED: Shell analysis work budget exceeded; hook-bypass safety could not be established.".to_string()),
    }
}

pub fn check_command(input: &str) -> Option<String> {
    check_command_with_budget(input, &mut Budget::new(utf16_len(input)))
}

pub fn extract_command(raw: &str) -> String {
    let trimmed = js_trim(raw);
    if !trimmed.starts_with('{') {
        return trimmed.to_string();
    }
    let Some(parsed @ Json::Obj(_)) = Json::parse(trimmed) else {
        return trimmed.to_string();
    };
    if let Some(command) = parsed
        .get("tool_input")
        .and_then(|t| t.get("command"))
        .and_then(Json::as_str)
    {
        return command.to_string();
    }
    ["command", "cmd", "input", "shell", "script"]
        .iter()
        .find_map(|key| parsed.get(key).and_then(Json::as_str))
        .unwrap_or(trimmed)
        .to_string()
}

pub fn run(raw: &str, _env: &Env) -> HookResult {
    let stderr = check_command(&extract_command(raw));
    HookResult::Object {
        stdout: None,
        exit_code: Some(if stderr.is_some() { 2 } else { 0 }),
        stderr,
        additional_context: None,
    }
}
