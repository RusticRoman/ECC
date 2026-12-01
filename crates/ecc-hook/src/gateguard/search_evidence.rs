use std::fs;
use std::sync::OnceLock;

use crate::common::js::{is_js_space, utf16_len, Json};
use crate::common::node_path::{posix, process_cwd, win32};
use crate::common::project::regex;
use crate::gateguard::search_filters::{
    confined_to_target_name, contains_word, filters_admit_target, grep_tool_filters,
    has_glob_chars, includes_admit_target, is_inside_dir, is_powershell_search, is_redirect_arg,
    is_value_flag, path_pattern_for, powershell_filter_arg, shell_search_filters, PathPattern,
    ResolveDir, SearchCtx, SearchItem,
};
use crate::gateguard::shell_segments::{
    command_basename, quote_aware_segments, SHELL_SEGMENT_SEPARATORS,
};
use crate::gateguard::target_class::{classify_target_for, is_windows_path};
use crate::gateguard::turn_scan::{excluded_batch_id, Search, TurnScan};
use crate::Env;

const SHELL_SEARCH_COMMANDS: [&str; 13] = [
    "rg",
    "grep",
    "egrep",
    "fgrep",
    "git",
    "find",
    "fd",
    "ls",
    "tree",
    "get-childitem",
    "gci",
    "select-string",
    "sls",
];
const GIT_SEARCH_SUBCOMMANDS: [&str; 2] = ["grep", "ls-files"];
const DIRECTORY_CHANGE_COMMANDS: [&str; 8] = [
    "cd",
    "pushd",
    "popd",
    "chdir",
    "set-location",
    "sl",
    "push-location",
    "pop-location",
];
const PATTERN_FIRST_SEARCHES: [&str; 8] = [
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "git grep",
    "select-string",
    "sls",
    "fd",
];
const RECURSIVE_BY_DEFAULT: [&str; 6] = ["rg", "git grep", "git ls-files", "find", "fd", "tree"];
const GREP_FAMILY: [&str; 3] = ["grep", "egrep", "fgrep"];
const PATTERN_VALUE_FLAGS: [&str; 4] = ["-e", "-f", "--regexp", "--file"];
const PATTERN_FLAG_SEARCHES: [&str; 5] = ["grep", "egrep", "fgrep", "rg", "git grep"];
const POWERSHELL_VALUE_FLAGS: [&str; 4] = ["-path", "-literalpath", "-depth", "-pattern"];
const POWERSHELL_PATH_FLAGS: [&str; 2] = ["-path", "-literalpath"];
const GENERIC_STEMS: [&str; 18] = [
    "index", "main", "init", "__init__", "utils", "util", "types", "readme", "test", "tests",
    "config", "mod", "lib", "setup", "app", "spec", "helpers", "common",
];
const MIN_STEM_LENGTH: usize = 4;
const MAX_SEARCH_COMMAND_CHARS: usize = 8192;
const MIN_GENERIC_MISS_STEM: usize = 3;
const MISS_RANK: [&str; 7] = [
    "same-batch",
    "lookup",
    "excluded",
    "out-of-scope",
    "stdin-only",
    "not-a-search",
    "generic-stem",
];

fn is_ambiguous_shell(command: &str) -> bool {
    command.contains('`')
        || command.contains("$(")
        || command.contains("<(")
        || command.contains(">(")
        || command.contains("<<")
}

fn last_path_segment(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or("")
}

fn bare_stem(file_path: &str, data: &Json, env: &Env) -> String {
    let base = last_path_segment(file_path).to_lowercase();
    let ext = posix::extname(&base);
    let stem = &base[..base.len() - ext.len()];
    if classify_target_for(file_path, data, env) != "test" {
        return stem.to_string();
    }
    if let Some(module) = stem
        .strip_suffix(".test")
        .or_else(|| stem.strip_suffix(".spec"))
    {
        return module.to_string();
    }
    if ext == ".py" {
        if let Some(module) = stem.strip_prefix("test_") {
            return module.to_string();
        }
    }
    if ext == ".py" || ext == ".go" {
        if let Some(module) = stem.strip_suffix("_test") {
            return module.to_string();
        }
    }
    stem.to_string()
}

fn eligible_stem(file_path: &str, data: &Json, env: &Env) -> Option<String> {
    let stem = bare_stem(file_path, data, env);
    (utf16_len(&stem) >= MIN_STEM_LENGTH && !GENERIC_STEMS.contains(&stem.as_str())).then_some(stem)
}

fn input_may_mention(input: &Json, word: &str) -> bool {
    let values: Vec<&Json> = match input {
        Json::Obj(entries) => entries.iter().map(|(_, v)| v).collect(),
        Json::Arr(items) => items.iter().collect(),
        _ => return false,
    };
    let mut text = String::new();
    for value in values {
        if let Json::Str(s) = value {
            text.push('\n');
            text.push_str(s);
        }
    }
    text.to_lowercase()
        .replace(['"', '\'', '\\'], "")
        .contains(word)
}

fn stem_matches(stem: &str, text: &str) -> bool {
    contains_word(text, stem)
}

struct DirContext {
    ctx: SearchCtx,
    resolve_native: ResolveDir,
    target_dir: String,
}

fn dir_context(target_path: &str, data: &Json, env: &Env) -> Option<DirContext> {
    let base = data
        .get("cwd")
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            env.get("CLAUDE_PROJECT_DIR")
                .filter(|s| !s.is_empty())
                .cloned()
        })
        .unwrap_or_else(process_cwd);
    let is_win = is_windows_path(&base) || is_windows_path(target_path);
    let absolute = if is_win {
        win32::is_absolute(&base)
    } else {
        posix::is_absolute(&base)
    };
    if !absolute {
        return None;
    }
    let native = move |parts: &[String]| {
        let mut all: Vec<&str> = vec![base.as_str()];
        all.extend(parts.iter().map(String::as_str));
        if is_win {
            win32::resolve(&all)
        } else {
            posix::resolve(&all)
        }
    };
    let native_for_dir = native.clone();
    let resolve_dir = move |parts: &[String]| {
        let dir = native_for_dir(parts).replace('\\', "/");
        if is_win {
            dir.to_lowercase()
        } else {
            dir
        }
    };
    let target_key = resolve_dir(&[target_path.to_string()]);
    let target_dir = posix::dirname(&target_key);
    Some(DirContext {
        ctx: SearchCtx {
            target_key,
            resolve_dir: Box::new(resolve_dir),
        },
        resolve_native: Box::new(native),
        target_dir,
    })
}

fn is_directory_now(native_path: &str) -> bool {
    fs::metadata(native_path).is_ok_and(|m| m.is_dir())
}

fn glob_literal_prefix(pattern: &str) -> String {
    let segments: Vec<&str> = pattern.split(['/', '\\']).collect();
    let literal = match segments.iter().position(|s| has_glob_chars(s)) {
        Some(first) => &segments[..first],
        None => &segments[..segments.len() - 1],
    };
    let joined = literal.join("/");
    if !joined.is_empty() {
        joined
    } else if !literal.is_empty() && pattern.starts_with('/') {
        "/".to_string()
    } else {
        String::new()
    }
}

fn str_field<'a>(input: &'a Json, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
}

fn grep_detail(pattern: &str, input: &Json) -> String {
    let mut parts = vec![pattern.to_string()];
    for (flag, key) in [("--glob", "glob"), ("--type", "type")] {
        if let Some(value) = str_field(input, key) {
            parts.push(format!("{flag} {value}"));
        }
    }
    parts.join(" ")
}

fn base_after_directory_change(
    base: Option<Vec<String>>,
    lead: &str,
    tokens: &[String],
) -> Option<Vec<String>> {
    if !["cd", "chdir", "set-location", "sl"].contains(&lead) || tokens.len() != 2 {
        return None;
    }
    let dir = &tokens[1];
    if dir.is_empty() || dir.starts_with(['-', '$', '~']) || has_glob_chars(dir) {
        return None;
    }
    if is_absolute_shell_path(dir) {
        return Some(vec![dir.clone()]);
    }
    let mut base = base?;
    base.push(dir.clone());
    Some(base)
}

fn is_absolute_shell_path(arg: &str) -> bool {
    posix::is_absolute(arg) || is_windows_path(arg)
}

fn operand_scope_path(arg: &str) -> String {
    if !has_glob_chars(arg) {
        return arg.to_string();
    }
    let segments: Vec<&str> = arg.split(['/', '\\']).collect();
    let first = segments.iter().position(|s| has_glob_chars(s)).unwrap_or(0);
    if first == 0 {
        return ".".to_string();
    }
    let joined = segments[..first].join("/");
    if joined.is_empty() {
        "/".to_string()
    } else {
        joined
    }
}

struct Parsed {
    operands: Vec<String>,
    dir_operands: Vec<String>,
    recursive: bool,
    stdin: bool,
}

type Scopes = (Vec<Vec<String>>, Vec<Option<PathPattern>>);

fn shell_search_scopes(kind: &str, parsed: &Parsed, base: Option<&Vec<String>>) -> Scopes {
    if parsed.operands.is_empty() {
        return (base.into_iter().cloned().collect(), Vec::new());
    }
    let mut scopes = Vec::new();
    let mut patterns = Vec::new();
    let cross_segments = kind.starts_with("git ");
    for operand in &parsed.operands {
        if operand.is_empty() || operand == "-" || operand.starts_with(['$', '~']) {
            continue;
        }
        let scoped = operand_scope_path(operand);
        let root: Vec<String> = if is_absolute_shell_path(&scoped) {
            Vec::new()
        } else {
            match base {
                Some(base) => base.clone(),
                None => continue,
            }
        };
        let mut scope = root.clone();
        scope.push(scoped);
        scopes.push(scope);
        patterns.push(if operand.starts_with(':') {
            None
        } else {
            path_pattern_for(&root, operand, cross_segments, true)
        });
    }
    (scopes, patterns)
}

fn is_letters_flag(arg: &str) -> bool {
    arg.len() > 1 && arg.starts_with('-') && arg[1..].chars().all(|c| c.is_ascii_alphabetic())
}

fn is_recursive_flag(kind: &str, arg: &str) -> bool {
    if is_powershell_search(kind) {
        return (kind == "get-childitem" || kind == "gci")
            && arg.to_lowercase().starts_with("-rec");
    }
    if arg == "--recursive" || arg == "--dereference-recursive" {
        return GREP_FAMILY.contains(&kind) || kind == "ls";
    }
    if !is_letters_flag(arg) {
        return false;
    }
    if GREP_FAMILY.contains(&kind) {
        return arg.contains(['r', 'R']);
    }
    kind == "ls" && arg.contains('R')
}

struct FlagEffect {
    consumes: usize,
    pattern_flag: bool,
    path_flag: bool,
}

fn flag_effect(kind: &str, args: &[String], i: usize) -> FlagEffect {
    let arg = args[i].as_str();
    if is_powershell_search(kind) {
        let lower = arg.to_lowercase();
        let consumes = match powershell_filter_arg(kind, args, i) {
            Some(filter) => filter.end - i,
            None => usize::from(POWERSHELL_VALUE_FLAGS.contains(&lower.as_str())),
        };
        return FlagEffect {
            consumes,
            pattern_flag: lower == "-pattern",
            path_flag: POWERSHELL_PATH_FLAGS.contains(&lower.as_str()),
        };
    }
    let takes_value = |flag: &str| {
        is_value_flag(kind, flag) || (kind == "rg" && (flag == "-r" || flag == "--replace"))
    };
    let is_pattern_flag =
        |flag: &str| PATTERN_FLAG_SEARCHES.contains(&kind) && PATTERN_VALUE_FLAGS.contains(&flag);
    let name = arg.split('=').next().unwrap_or("");
    if arg.starts_with("--") || kind == "find" || takes_value(arg) {
        return FlagEffect {
            consumes: usize::from(!arg.contains('=') && takes_value(name)),
            pattern_flag: is_pattern_flag(name),
            path_flag: false,
        };
    }
    let chars: Vec<char> = arg.chars().collect();
    for k in 1..chars.len() {
        let flag = format!("-{}", chars[k]);
        if takes_value(&flag) {
            return FlagEffect {
                consumes: usize::from(k == chars.len() - 1),
                pattern_flag: is_pattern_flag(&flag),
                path_flag: false,
            };
        }
    }
    FlagEffect {
        consumes: 0,
        pattern_flag: false,
        path_flag: false,
    }
}

fn parse_search_args(kind: &str, args: &[String]) -> Parsed {
    let mut positionals: Vec<String> = Vec::new();
    let mut path_values: Vec<String> = Vec::new();
    let mut recursive = RECURSIVE_BY_DEFAULT.contains(&kind);
    let mut pattern_given = false;
    let mut expression_started = false;
    let mut input_redirect = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if is_redirect_arg(arg) {
            input_redirect = arg
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .starts_with('<');
            break;
        }
        if arg.contains('<') {
            input_redirect = true;
            break;
        }
        if arg.len() > 1 && arg.starts_with('-') {
            expression_started = true;
            if is_recursive_flag(kind, arg) {
                recursive = true;
            }
            let effect = flag_effect(kind, args, i);
            if effect.pattern_flag {
                pattern_given = true;
            }
            if effect.path_flag && i + 1 < args.len() {
                path_values.push(args[i + 1].clone());
            }
            i += effect.consumes + 1;
            continue;
        }
        if kind == "find" && (expression_started || arg == "(" || arg == "!") {
            expression_started = true;
            i += 1;
            continue;
        }
        positionals.push(arg.to_string());
        i += 1;
    }
    let dir_operands: Vec<String> = if PATTERN_FIRST_SEARCHES.contains(&kind) && !pattern_given {
        positionals.into_iter().skip(1).collect()
    } else {
        positionals
    };
    let mut operands = dir_operands.clone();
    operands.extend(path_values);
    let stdin = input_redirect && operands.is_empty();
    Parsed {
        operands,
        dir_operands,
        recursive,
        stdin,
    }
}

fn shell_dir_candidate(arg: &str) -> Option<String> {
    static TRAILING: OnceLock<regex::Regex> = OnceLock::new();
    if arg.is_empty() || arg.starts_with(['$', '~']) {
        return None;
    }
    let dir = regex(&TRAILING, r"(?:[\\/]\*\*|[\\/]\*|[\\/])+$").replace(arg, "");
    (!dir.is_empty() && dir != "." && !has_glob_chars(&dir)).then(|| dir.into_owned())
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Evidence {
    pub item: SearchItem,
    pub texts: Vec<String>,
    pub dirs: Vec<Vec<String>>,
    pub dirs_must_exist: bool,
    pub scope_exact: bool,
    pub operands: Vec<Vec<String>>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq)]
struct Miss {
    texts: Vec<String>,
    detail: String,
    reason: &'static str,
}

fn evidence_in_scope(evidence: &Evidence, d: &DirContext) -> bool {
    let ctx = &d.ctx;
    let covers = |parts: &[String]| {
        let scope = (ctx.resolve_dir)(parts);
        scope == ctx.target_key || is_inside_dir(&ctx.target_key, &scope)
    };
    if let Some(scopes) = &evidence.item.scopes {
        if !scopes.iter().any(|parts| covers(parts)) {
            return false;
        }
    }
    if let Some(parts) = &evidence.item.scope {
        let scope = (ctx.resolve_dir)(parts);
        if scope == ctx.target_key || !is_inside_dir(&ctx.target_key, &scope) {
            return false;
        }
        if evidence.scope_exact && d.target_dir != scope {
            return false;
        }
    }
    if !evidence.operands.is_empty()
        && evidence
            .operands
            .iter()
            .all(|parts| (ctx.resolve_dir)(parts) == ctx.target_key)
    {
        return false;
    }
    true
}

fn stem_credits(evidence: &Evidence, ctx: &SearchCtx, stem: &str) -> bool {
    if !includes_admit_target(&evidence.item, ctx) || confined_to_target_name(&evidence.item, ctx) {
        return false;
    }
    evidence
        .texts
        .iter()
        .any(|text| stem_matches(stem, &text.to_lowercase()))
}

fn evidence_names_dir(evidence: &Evidence, d: &DirContext) -> bool {
    evidence.dirs.iter().any(|parts| {
        (d.ctx.resolve_dir)(parts) == d.target_dir
            && (!evidence.dirs_must_exist || is_directory_now(&(d.resolve_native)(parts)))
    })
}

fn glob_evidence(input: &Json) -> Vec<Evidence> {
    let Some(pattern) = str_field(input, "pattern") else {
        return Vec::new();
    };
    let explicit = str_field(input, "path").unwrap_or("");
    let base = if explicit.is_empty() { "." } else { explicit }.to_string();
    let prefix = glob_literal_prefix(pattern);
    let scope = vec![
        base.clone(),
        if prefix.is_empty() {
            ".".to_string()
        } else {
            prefix.clone()
        },
    ];
    if !has_glob_chars(pattern) {
        return vec![Evidence {
            texts: vec![pattern.to_string()],
            item: SearchItem {
                scope: Some(scope),
                ..SearchItem::default()
            },
            scope_exact: true,
            operands: vec![vec![base, pattern.to_string()]],
            detail: pattern.to_string(),
            ..Evidence::default()
        }];
    }
    let dirs = if !prefix.is_empty() || !explicit.is_empty() {
        vec![scope.clone()]
    } else {
        Vec::new()
    };
    vec![Evidence {
        texts: vec![pattern.to_string()],
        dirs,
        item: SearchItem {
            scope: Some(scope),
            path_pattern: path_pattern_for(&[base], pattern, false, false),
            ..SearchItem::default()
        },
        detail: pattern.to_string(),
        ..Evidence::default()
    }]
}

fn grep_evidence(input: &Json) -> Vec<Evidence> {
    let Some(pattern) = str_field(input, "pattern") else {
        return Vec::new();
    };
    let explicit = str_field(input, "path");
    let filters = grep_tool_filters(
        input.get("glob").and_then(Json::as_str),
        input.get("type").and_then(Json::as_str),
    );
    let mut texts = vec![pattern.to_string()];
    texts.extend(filters.positives.iter().filter(|p| !p.is_empty()).cloned());
    vec![Evidence {
        texts,
        dirs: explicit
            .map(|e| vec![vec![e.to_string()]])
            .unwrap_or_default(),
        detail: grep_detail(pattern, input),
        item: SearchItem {
            filters,
            scope: Some(vec![explicit.unwrap_or(".").to_string()]),
            path_includes: true,
            ..SearchItem::default()
        },
        ..Evidence::default()
    }]
}

fn ls_evidence(input: &Json) -> Vec<Evidence> {
    str_field(input, "path")
        .map(|dir| Evidence {
            dirs: vec![vec![dir.to_string()]],
            item: SearchItem {
                scope: Some(vec![dir.to_string()]),
                ..SearchItem::default()
            },
            detail: dir.to_string(),
            ..Evidence::default()
        })
        .into_iter()
        .collect()
}

fn search_has_message(search: &Search) -> bool {
    search.message_id.as_deref().is_some_and(|m| !m.is_empty())
}

fn crediting_item<'a>(
    items: &'a [Evidence],
    d: &DirContext,
    stem: Option<&str>,
    allow_dir_match: bool,
) -> Option<&'a Evidence> {
    items.iter().find(|item| {
        if !evidence_in_scope(item, d) || !filters_admit_target(&item.item, &d.ctx, stem) {
            return false;
        }
        let by_stem = stem.is_some_and(|stem| stem_credits(item, &d.ctx, stem));
        by_stem || (allow_dir_match && evidence_names_dir(item, d))
    })
}

fn mentions_target(texts: &[String], stem: Option<&str>, raw_stem: Option<&str>) -> bool {
    stem.or(raw_stem).is_some_and(|matcher| {
        texts
            .iter()
            .any(|text| stem_matches(matcher, &text.to_lowercase()))
    })
}

fn item_miss(
    item: &Evidence,
    d: &DirContext,
    stem: Option<&str>,
    raw_stem: Option<&str>,
    allow_dir_match: bool,
    same_batch: bool,
) -> Option<&'static str> {
    if stem.is_none() {
        return mentions_target(&item.texts, None, raw_stem).then_some("generic-stem");
    }
    let by_dir = allow_dir_match && evidence_names_dir(item, d);
    if !mentions_target(&item.texts, stem, None) && !by_dir {
        return None;
    }
    let in_scope = evidence_in_scope(item, d);
    let admitted = filters_admit_target(&item.item, &d.ctx, stem);
    let included = includes_admit_target(&item.item, &d.ctx);
    let lookup = included && confined_to_target_name(&item.item, &d.ctx);
    if in_scope && admitted && (by_dir || (included && !lookup)) {
        return same_batch.then_some("same-batch");
    }
    if in_scope && admitted && lookup {
        return Some("lookup");
    }
    Some(if in_scope { "excluded" } else { "out-of-scope" })
}

fn miss_reason(miss: &Miss, stem: Option<&str>, raw_stem: Option<&str>) -> Option<&'static str> {
    if !mentions_target(&miss.texts, stem, raw_stem) {
        return None;
    }
    Some(if stem.is_none() {
        "generic-stem"
    } else {
        miss.reason
    })
}

fn miss_rank(reason: &str) -> usize {
    MISS_RANK
        .iter()
        .position(|r| *r == reason)
        .unwrap_or(MISS_RANK.len())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Credit {
    pub name: String,
    pub detail: String,
    pub calls_ago: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClosestMiss {
    pub name: String,
    pub detail: String,
    pub reason: &'static str,
}

pub struct SearchEvidence {
    pub quote_aware_segments: fn(&str) -> Vec<Vec<String>>,
    pub command_basename: fn(Option<&str>) -> String,
    pub separators: &'static [char],
}

impl Default for SearchEvidence {
    fn default() -> Self {
        create_search_evidence(
            quote_aware_segments,
            command_basename,
            &SHELL_SEGMENT_SEPARATORS,
        )
    }
}

pub fn create_search_evidence(
    quote_aware_segments: fn(&str) -> Vec<Vec<String>>,
    command_basename: fn(Option<&str>) -> String,
    separators: &'static [char],
) -> SearchEvidence {
    SearchEvidence {
        quote_aware_segments,
        command_basename,
        separators,
    }
}

fn powershell_path_input(raw: &str) -> Option<String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut quote: Option<char> = None;
    let mut command = String::new();
    for (i, &ch) in chars.iter().enumerate() {
        if ch == '\'' && quote == Some('\'') && chars.get(i + 1) == Some(&'\'') {
            return None;
        }
        if ch == '\'' && quote != Some('"') {
            quote = if quote == Some('\'') {
                None
            } else {
                Some('\'')
            };
        } else if ch == '"' && quote != Some('\'') {
            quote = if quote == Some('"') { None } else { Some('"') };
        }
        if ch == '\\' && quote != Some('\'') {
            command.push_str("\\\\");
        } else {
            command.push(ch);
        }
    }
    Some(command)
}

impl SearchEvidence {
    fn segment_pipe_flags(&self, input: &str) -> Vec<bool> {
        let mut flags = Vec::new();
        let mut quote: Option<char> = None;
        let mut escaped = false;
        let mut has_content = false;
        let mut piped = false;
        for ch in input.chars() {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
                has_content = true;
            } else if let Some(q) = quote {
                if ch == q {
                    quote = None;
                }
            } else if ch == '"' || ch == '\'' {
                quote = Some(ch);
                has_content = true;
            } else if self.separators.contains(&ch) {
                if has_content {
                    flags.push(piped);
                    piped = false;
                    has_content = false;
                }
                piped = piped || ch == '|';
            } else if !is_js_space(ch) {
                has_content = true;
            }
        }
        if has_content {
            flags.push(piped);
        }
        flags
    }

    fn lead_of(&self, tokens: &[String]) -> String {
        (self.command_basename)(tokens.first().map(String::as_str))
    }

    fn search_evidence(
        &self,
        search: &Search,
        dirs_trusted: bool,
        misses: &mut Vec<Miss>,
    ) -> Vec<Evidence> {
        match search.name.as_str() {
            "Glob" => glob_evidence(&search.input),
            "Grep" => grep_evidence(&search.input),
            "LS" => ls_evidence(&search.input),
            _ => match search.input.get("command").and_then(Json::as_str) {
                Some(command) => {
                    self.shell_search_evidence(command, &search.name, dirs_trusted, misses)
                }
                None => Vec::new(),
            },
        }
    }

    fn shell_search_evidence(
        &self,
        raw: &str,
        tool_name: &str,
        dirs_trusted: bool,
        misses: &mut Vec<Miss>,
    ) -> Vec<Evidence> {
        if raw.is_empty() || utf16_len(raw) > MAX_SEARCH_COMMAND_CHARS || is_ambiguous_shell(raw) {
            return Vec::new();
        }
        let command = if tool_name == "PowerShell" {
            match powershell_path_input(raw) {
                Some(command) => command,
                None => return Vec::new(),
            }
        } else {
            raw.to_string()
        };
        let pipe_flags = self.segment_pipe_flags(&command);
        let mut evidence = Vec::new();
        let mut trusted = dirs_trusted;
        let mut base: Option<Vec<String>> = dirs_trusted.then(Vec::new);
        for (index, tokens) in (self.quote_aware_segments)(&command).iter().enumerate() {
            let lead = self.lead_of(tokens);
            if DIRECTORY_CHANGE_COMMANDS.contains(&lead.as_str()) {
                trusted = false;
                base = base_after_directory_change(base, &lead, tokens);
                continue;
            }
            let joined = tokens.join(" ");
            let mut miss = |reason: &'static str| {
                misses.push(Miss {
                    texts: vec![joined.clone()],
                    detail: joined.clone(),
                    reason,
                })
            };
            let is_git = lead == "git";
            if !SHELL_SEARCH_COMMANDS.contains(&lead.as_str())
                || (is_git
                    && !tokens
                        .get(1)
                        .is_some_and(|t| GIT_SEARCH_SUBCOMMANDS.contains(&t.as_str())))
            {
                miss("not-a-search");
                continue;
            }
            let kind = if is_git {
                format!("git {}", tokens[1])
            } else {
                lead.clone()
            };
            let args = &tokens[if is_git { 2 } else { 1 }..];
            let parsed = parse_search_args(&kind, args);
            if parsed.stdin
                || (parsed.operands.is_empty()
                    && (!parsed.recursive || pipe_flags.get(index) != Some(&false)))
            {
                miss("stdin-only");
                continue;
            }
            let (scopes, patterns) = shell_search_scopes(&kind, &parsed, base.as_ref());
            if scopes.is_empty() {
                continue;
            }
            let filters = shell_search_filters(&kind, args);
            let mut stem_words: Vec<&str> = tokens[..tokens.len() - args.len()]
                .iter()
                .map(String::as_str)
                .collect();
            stem_words.extend(
                args.iter()
                    .enumerate()
                    .filter(|(i, _)| !filters.dropped.contains(i))
                    .map(|(_, a)| a.as_str()),
            );
            let dirs = if trusted {
                parsed
                    .dir_operands
                    .iter()
                    .filter_map(|op| shell_dir_candidate(op))
                    .map(|dir| vec![dir])
                    .collect()
            } else {
                Vec::new()
            };
            evidence.push(Evidence {
                texts: vec![stem_words.join(" ")],
                dirs,
                dirs_must_exist: true,
                operands: parsed.operands.iter().map(|op| vec![op.clone()]).collect(),
                detail: joined.clone(),
                item: SearchItem {
                    filters,
                    scopes: Some(scopes),
                    scope_patterns: patterns,
                    path_includes: kind == "rg",
                    ..SearchItem::default()
                },
                ..Evidence::default()
            });
        }
        evidence
    }

    fn turn_changes_directory(&self, shell_commands: &[String]) -> bool {
        shell_commands.iter().any(|command| {
            utf16_len(command) > MAX_SEARCH_COMMAND_CHARS
                || (self.quote_aware_segments)(command).iter().any(|tokens| {
                    DIRECTORY_CHANGE_COMMANDS.contains(&self.lead_of(tokens).as_str())
                })
        })
    }

    pub fn find_crediting_search(
        &self,
        scan: Option<&TurnScan>,
        target_path: &str,
        allow_dir_match: bool,
        data: &Json,
        env: &Env,
    ) -> Option<Credit> {
        let scan = scan.filter(|s| !s.searches.is_empty())?;
        if target_path.is_empty() {
            return None;
        }
        let d = dir_context(target_path, data, env)?;
        let eligible = eligible_stem(target_path, data, env);
        if eligible.is_none() && !allow_dir_match {
            return None;
        }
        let stem = eligible.as_deref();
        let excluded = excluded_batch_id(Some(scan), data);
        let mut trusted: Option<bool> = None;
        for search in &scan.searches {
            if !search_has_message(search) || search.message_id == excluded {
                continue;
            }
            if !allow_dir_match && !stem.is_some_and(|word| input_may_mention(&search.input, word))
            {
                continue;
            }
            let dirs_trusted =
                *trusted.get_or_insert_with(|| !self.turn_changes_directory(&scan.shell_commands));
            let items = self.search_evidence(search, dirs_trusted, &mut Vec::new());
            if let Some(item) = crediting_item(&items, &d, stem, allow_dir_match) {
                return Some(Credit {
                    name: search.name.clone(),
                    detail: item.detail.clone(),
                    calls_ago: search.calls_ago,
                });
            }
        }
        None
    }

    pub fn find_closest_miss(
        &self,
        scan: Option<&TurnScan>,
        target_path: &str,
        allow_dir_match: bool,
        data: &Json,
        env: &Env,
    ) -> Option<ClosestMiss> {
        let scan = scan?;
        if target_path.is_empty() {
            return None;
        }
        let d = dir_context(target_path, data, env)?;
        let eligible = eligible_stem(target_path, data, env);
        let stem = eligible.as_deref();
        let bare = bare_stem(target_path, data, env);
        let raw_stem = (eligible.is_none() && utf16_len(&bare) >= MIN_GENERIC_MISS_STEM)
            .then_some(bare.as_str());
        let excluded = excluded_batch_id(Some(scan), data);
        let mut trusted: Option<bool> = None;
        let mut best: Option<ClosestMiss> = None;
        let mut consider = |name: &str, detail: &str, reason: Option<&'static str>| {
            if let Some(reason) = reason {
                if best
                    .as_ref()
                    .is_none_or(|b| miss_rank(reason) < miss_rank(b.reason))
                {
                    best = Some(ClosestMiss {
                        name: name.to_string(),
                        detail: detail.to_string(),
                        reason,
                    });
                }
            }
        };
        for search in &scan.searches {
            if !search_has_message(search) {
                continue;
            }
            if !allow_dir_match && (bare.is_empty() || !input_may_mention(&search.input, &bare)) {
                continue;
            }
            let dirs_trusted =
                *trusted.get_or_insert_with(|| !self.turn_changes_directory(&scan.shell_commands));
            let mut misses = Vec::new();
            let items = self.search_evidence(search, dirs_trusted, &mut misses);
            let same_batch = search.message_id == excluded;
            for item in &items {
                consider(
                    &search.name,
                    &item.detail,
                    item_miss(item, &d, stem, raw_stem, allow_dir_match, same_batch),
                );
            }
            for miss in &misses {
                consider(
                    &search.name,
                    &miss.detail,
                    miss_reason(miss, stem, raw_stem),
                );
            }
        }
        for read in &scan.reads {
            if read.path.is_empty() {
                continue;
            }
            let reads_target = (d.ctx.resolve_dir)(std::slice::from_ref(&read.path))
                == d.ctx.target_key
                || mentions_target(std::slice::from_ref(&read.path), stem, None);
            if reads_target {
                consider("Read", &read.path, Some("not-a-search"));
            }
        }
        best
    }
}
