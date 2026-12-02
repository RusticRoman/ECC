use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;

use crate::common::js::{is_js_space, js_trim, JS_SPACE_CLASS};
use crate::gateguard::code_lexer::{at, chars};
use crate::gateguard::shell_segments;

pub const REMOVE_RECURSE: &str = "powershell.remove-item.recurse";
pub const REMOVE_FORCE: &str = "powershell.remove-item.force";
pub const REMOVE_WILDCARD: &str = "powershell.remove-item.wildcard";
pub const REMOVE_SPLAT: &str = "powershell.remove-item.splat";
pub const PIPELINE_RECURSE: &str = "powershell.remove-item.pipeline-recurse";
pub const CLEAR_CONTENT: &str = "powershell.clear-content";
pub const CLEAR_DISK: &str = "powershell.clear-disk";
pub const FORMAT_VOLUME: &str = "powershell.format-volume";
pub const DOTNET_DIRECTORY_DELETE: &str = "powershell.dotnet.directory-delete";
pub const DOTNET_FILE_DELETE: &str = "powershell.dotnet.file-delete";
pub const CMD_RECURSIVE_DELETE: &str = "powershell.cmd.recursive-delete";
pub const DYNAMIC_EXECUTION: &str = "powershell.dynamic-execution";
pub const SCAN_DEPTH_EXCEEDED: &str = "powershell.scan-depth-exceeded";

pub const RULE_IDS: [&str; 13] = [
    REMOVE_RECURSE,
    REMOVE_FORCE,
    REMOVE_WILDCARD,
    REMOVE_SPLAT,
    PIPELINE_RECURSE,
    CLEAR_CONTENT,
    CLEAR_DISK,
    FORMAT_VOLUME,
    DOTNET_DIRECTORY_DELETE,
    DOTNET_FILE_DELETE,
    CMD_RECURSIVE_DELETE,
    DYNAMIC_EXECUTION,
    SCAN_DEPTH_EXCEEDED,
];

const DELETE_COMMANDS: &[&str] = &[
    "remove-item",
    "remove-itemproperty",
    "rp",
    "ri",
    "rm",
    "rmdir",
    "rd",
    "del",
    "erase",
];
const POWERSHELL_COMMANDS: &[&str] = &["powershell", "pwsh"];
const CMD_DELETE_COMMANDS: &[&str] = &["rd", "rmdir", "del", "erase"];
const START_PROCESS_VALUE_PARAMETERS: &[&str] = &[
    "argumentlist",
    "credential",
    "environment",
    "filepath",
    "redirectstandarderror",
    "redirectstandardinput",
    "redirectstandardoutput",
    "verb",
    "windowstyle",
    "workingdirectory",
];
const START_PROCESS_SWITCH_PARAMETERS: &[&str] = &[
    "loaduserprofile",
    "nonewwindow",
    "passthru",
    "usenewenvironment",
    "wait",
];
const ALIAS_VALUE_PARAMETERS: &[&str] = &[
    "name",
    "value",
    "description",
    "option",
    "scope",
    "erroraction",
    "warningaction",
    "informationaction",
    "progressaction",
    "errorvariable",
    "warningvariable",
    "informationvariable",
    "outvariable",
    "outbuffer",
    "pipelinevariable",
];
const ALIAS_SWITCH_PARAMETERS: &[&str] =
    &["force", "passthru", "whatif", "confirm", "verbose", "debug"];
const ALIAS_PARAMETER_ABBREVIATIONS: &[(&str, &str)] = &[
    ("ea", "erroraction"),
    ("wa", "warningaction"),
    ("infa", "informationaction"),
    ("proga", "progressaction"),
    ("ev", "errorvariable"),
    ("wv", "warningvariable"),
    ("iv", "informationvariable"),
    ("ov", "outvariable"),
    ("ob", "outbuffer"),
    ("pv", "pipelinevariable"),
    ("wi", "whatif"),
    ("cf", "confirm"),
    ("vb", "verbose"),
    ("db", "debug"),
];
const SCRIPT_BLOCK_CONSUMERS: &[&str] = &[
    "foreach",
    "foreach-object",
    "icm",
    "invoke-command",
    "measure-command",
    "register-engineevent",
    "register-objectevent",
    "register-wmievent",
    "start-job",
    "sajb",
    "trace-command",
    "where",
    "where-object",
    "%",
    "?",
];
const SCRIPT_BLOCK_PARAMETERS: &[&str] = &[
    "action",
    "begin",
    "end",
    "expression",
    "filter",
    "initializationscript",
    "parallel",
    "process",
    "scriptblock",
];
const DIRECT_COMMAND_FINDINGS: &[(&str, &str)] = &[
    ("clear-content", CLEAR_CONTENT),
    ("clc", CLEAR_CONTENT),
    ("clear-disk", CLEAR_DISK),
    ("format-volume", FORMAT_VOLUME),
];
const START_PROCESS_COMMANDS: &[&str] = &["start-process", "saps", "start"];
const MAX_SCAN_DEPTH: usize = 4;
const MAX_CONTEXT_LENGTH: usize = 4096;
const DYNAMIC_EXECUTION_MARKER: &str = "__ecc_dynamic_execution__";
const MIXED: char = 'm';
const VARIABLE: &str =
    r"(?:\$\{[^}]+\}|\$(?:[A-Za-z_][\w-]*:)?[A-Za-z_][\w-]*(?:\[[^\]]+\]|\.[A-Za-z_][\w-]*)*)";
const CONSUMER_COMMAND: &str = r"(?i)^(?:(?:[\w.-]+\\)?(?:foreach-object|where-object|foreach|where|invoke-command|start-job|measure-command)|%|\?)(?:\s|$)";
const CREATE_SCRIPT_BLOCK: &str =
    r"\[\s*(?:system\.management\.automation\.)?scriptblock\s*\]\s*::\s*create";

fn js_classes(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push_str(JS_SPACE_CLASS),
            Some('w') => out.push_str("[0-9A-Za-z_]"),
            Some('d') => out.push_str("[0-9]"),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

macro_rules! rx {
    ($pattern:expr) => {{
        static CELL: OnceLock<Regex> = OnceLock::new();
        CELL.get_or_init(|| Regex::new(&js_classes(&String::from($pattern))).expect("pattern"))
    }};
}

fn is(s: &[char], i: usize, c: char) -> bool {
    s.get(i) == Some(&c)
}

fn text(s: &[char]) -> String {
    s.iter().collect()
}

fn normalize_smart_quotes(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' => '\'',
            '\u{201c}' | '\u{201d}' | '\u{201e}' => '"',
            '\u{2013}' | '\u{2014}' | '\u{2015}' => '-',
            other => other,
        })
        .collect()
}

fn command_basename(value: &str) -> String {
    shell_segments::command_basename(Some(value))
}

fn bare_parameter_name(token: &str) -> String {
    token
        .trim_start_matches('-')
        .split(':')
        .next()
        .unwrap_or("")
        .to_lowercase()
}

fn is_parameter_prefix(token: &str, parameter: &str) -> bool {
    if !token.starts_with('-') {
        return false;
    }
    let name = bare_parameter_name(token);
    !name.is_empty() && parameter.starts_with(&name)
}

fn is_enabled_switch(token: &str, parameter: &str) -> bool {
    if !is_parameter_prefix(token, parameter) {
        return false;
    }
    match token.find(':') {
        None => true,
        Some(separator) => !rx!(r"(?i)^\$?(?:false|null|0)$").is_match(&token[separator + 1..]),
    }
}

fn is_encoded_command_flag(token: &str) -> bool {
    is_parameter_prefix(token, "encodedcommand")
}

fn is_command_flag(token: &str) -> bool {
    is_parameter_prefix(token, "command")
        || is_parameter_prefix(token, "commandwithargs")
        || bare_parameter_name(token) == "cwa"
}

fn parameter_value(token: &str) -> &str {
    token
        .find(':')
        .map_or("", |separator| &token[separator + 1..])
}

#[derive(Default)]
struct Lex {
    quote: Option<char>,
    line_comment: bool,
    block_comment: bool,
    braced_variable: bool,
    comment: bool,
}

fn consume_inert(state: &mut Lex, s: &[char], i: usize) -> Option<usize> {
    let c = s[i];
    let next = at(s, i + 1);
    state.comment = false;
    if state.line_comment {
        if c == '\n' || c == '\r' {
            state.line_comment = false;
        } else {
            state.comment = true;
        }
        return Some(i);
    }
    if state.block_comment {
        if c == '#' && next == Some('>') {
            state.block_comment = false;
            state.comment = true;
            return Some(i + 1);
        }
        state.comment = c != '\n' && c != '\r';
        return Some(i);
    }
    if state.braced_variable {
        if c == '`' {
            return Some(i + 1);
        }
        if c == '}' {
            state.braced_variable = false;
        }
        return Some(i);
    }
    if state.quote == Some('\'') {
        if c == '\'' && next == Some('\'') {
            return Some(i + 1);
        }
        if c == '\'' {
            state.quote = None;
        }
        return Some(i);
    }
    if c == '`' {
        return Some(i + 1);
    }
    if state.quote == Some('"') {
        if c == '"' {
            state.quote = None;
        }
        return Some(i);
    }
    None
}

fn open_inert(state: &mut Lex, s: &[char], i: usize) -> Option<usize> {
    let c = s[i];
    let next = at(s, i + 1);
    state.comment = false;
    if c == '\'' || c == '"' {
        state.quote = Some(c);
        return Some(i);
    }
    if c == '$' && next == Some('{') {
        state.braced_variable = true;
        return Some(i + 1);
    }
    if c == '<' && next == Some('#') {
        state.block_comment = true;
        state.comment = true;
        return Some(i + 1);
    }
    if c == '#' {
        state.line_comment = true;
        state.comment = true;
        return Some(i);
    }
    None
}

fn here_string_opener_line_end(s: &[char], i: usize) -> usize {
    let mut end = i + 2;
    while matches!(at(s, end), Some(' ' | '\t')) {
        end += 1;
    }
    if is(s, end, '\r') && is(s, end + 1, '\n') {
        end += 1;
    }
    end
}

fn here_string_closing_end(s: &[char], opener_line_end: usize, quote: char) -> Option<usize> {
    let mut line_start = opener_line_end + 1;
    while line_start < s.len() {
        let mut content_start = line_start;
        while matches!(at(s, content_start), Some(' ' | '\t')) {
            content_start += 1;
        }
        if is(s, content_start, quote) && is(s, content_start + 1, '@') {
            return Some(content_start + 2);
        }
        while line_start < s.len() && s[line_start] != '\n' {
            line_start += 1;
        }
        if line_start < s.len() {
            line_start += 1;
        }
    }
    None
}

fn collect_here_string_subexpressions(
    s: &[char],
    start: usize,
    end: usize,
    payloads: &mut Vec<String>,
) {
    let mut offset = start;
    while offset < end {
        if s[offset] == '`' {
            offset += 2;
            continue;
        }
        if s[offset] != '$' || !is(s, offset + 1, '(') {
            offset += 1;
            continue;
        }
        match read_balanced_group(s, offset + 1, '(', ')') {
            Some(group) if group.end() <= end => {
                payloads.push(group.body(s));
                offset = group.end();
            }
            _ => break,
        }
    }
}

fn normalize_here_strings(input: &[char], payloads: &mut Vec<String>) -> Vec<char> {
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    let mut state = Lex::default();
    let mut i = 0;
    while i + 1 < input.len() {
        if let Some(end) = consume_inert(&mut state, input, i) {
            i = end + 1;
            continue;
        }
        let quote = input[i + 1];
        if input[i] != '@' || (quote != '\'' && quote != '"') {
            if let Some(end) = open_inert(&mut state, input, i) {
                i = end;
            }
            i += 1;
            continue;
        }
        let opener_line_end = here_string_opener_line_end(input, i);
        if !is(input, opener_line_end, '\n') {
            if opener_line_end >= input.len() {
                break;
            }
            i += 1;
            continue;
        }
        let closing_end = here_string_closing_end(input, opener_line_end, quote);
        let content_end = closing_end.map_or(input.len(), |end| end - 2);
        let content = text(&input[opener_line_end + 1..content_end]);
        replacements.push((
            i,
            closing_end.unwrap_or(input.len()),
            format!("'{}'", content.replace('\'', "''")),
        ));
        if quote == '"' {
            collect_here_string_subexpressions(input, opener_line_end + 1, content_end, payloads);
        }
        match closing_end {
            None => break,
            Some(end) => i = end,
        }
    }
    if replacements.is_empty() {
        return input.to_vec();
    }
    let mut out = Vec::with_capacity(input.len());
    let mut cursor = 0;
    for (start, end, value) in replacements {
        out.extend_from_slice(&input[cursor..start]);
        out.extend(value.chars());
        cursor = end;
    }
    out.extend_from_slice(&input[cursor..]);
    out
}

fn strip_powershell_comments(input: &[char]) -> Vec<char> {
    let mut out = input.to_vec();
    let mut state = Lex::default();
    let mut i = 0;
    while i < input.len() {
        let end = match consume_inert(&mut state, input, i) {
            Some(end) => Some(end),
            None => open_inert(&mut state, input, i),
        };
        let Some(end) = end else {
            i += 1;
            continue;
        };
        if state.comment {
            for slot in out.iter_mut().take(end + 1).skip(i) {
                if *slot != '\n' && *slot != '\r' {
                    *slot = ' ';
                }
            }
        }
        i = end + 1;
    }
    out
}

#[derive(Clone, Copy)]
struct Group {
    open: usize,
    close: usize,
}

impl Group {
    fn end(&self) -> usize {
        self.close + 1
    }

    fn body(&self, s: &[char]) -> String {
        text(&s[self.open + 1..self.close])
    }
}

fn read_balanced_group(s: &[char], opening: usize, open: char, close: char) -> Option<Group> {
    let mut depth = 1;
    let mut state = Lex::default();
    let mut i = opening + 1;
    while i < s.len() {
        let end = match consume_inert(&mut state, s, i) {
            Some(end) => Some(end),
            None => open_inert(&mut state, s, i),
        };
        if let Some(end) = end {
            i = end + 1;
            continue;
        }
        let c = s[i];
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(Group {
                    open: opening,
                    close: i,
                });
            }
        }
        i += 1;
    }
    None
}

fn current_clause(prefix: &str) -> &str {
    let start = prefix.rfind([';', '\n', '\r']).map_or(0, |i| i + 1);
    js_trim(&prefix[start..])
}

fn pipeline_command(clause: &str) -> (bool, &str) {
    match clause.rfind('|') {
        Some(i) => (true, js_trim(&clause[i + 1..])),
        None => (false, clause),
    }
}

fn invokes_container_result(prefix: &str, grouping_expression: bool) -> bool {
    let clause = current_clause(prefix);
    let (piped, command) = pipeline_command(clause);
    let foreach_loop_header =
        grouping_expression && !piped && rx!(r"(?i)^foreach$").is_match(command);
    rx!(r"(?:^|\s)(?:&|\.)\s*$").is_match(clause)
        || rx!(r"(?i)\.\s*(?:foreach|where)\s*$").is_match(clause)
        || rx!(r"(?i)-(?:action|begin|command|end|expression|filter|initializationscript|parallel|process|scriptblock)(?:\s*:\s*)?$")
            .is_match(clause)
        || (!foreach_loop_header && rx!(CONSUMER_COMMAND).is_match(command))
}

fn invokes_dynamic_result(prefix: &str, grouping_expression: bool) -> bool {
    invokes_container_result(prefix, grouping_expression)
        || rx!(r"(?i)(?:^|\s)(?:iex|invoke-expression)\s*$").is_match(current_clause(prefix))
}

fn deferred_script_block_name(prefix: &str) -> Option<String> {
    let clause = current_clause(prefix);
    let function = rx!(
        r"(?i)^(?:function|filter|workflow)\s+(?:(?:global|local|script|private):)?([A-Za-z_][\w-]*)(?-u:\b)"
    );
    if let Some(captures) = function.captures(clause) {
        return Some(captures[1].to_lowercase());
    }
    if let Some(captures) = rx!(r"(?i)^class\s+([A-Za-z_][\w-]*)(?-u:\b)").captures(clause) {
        return Some(format!("__class__:{}", captures[1].to_lowercase()));
    }
    rx!(format!(r"^({VARIABLE})\s*=\s*$"))
        .captures(clause)
        .map(|captures| captures[1].to_lowercase())
}

fn is_executable_script_block(prefix: &str, execute_bare: bool) -> bool {
    if execute_bare {
        return true;
    }
    let clause = current_clause(prefix);
    let (_, command) = pipeline_command(clause);
    if invokes_container_result(prefix, false) {
        return true;
    }
    if rx!(r"(?i)^(?:if|elseif|else|for|foreach|while|do|switch|default|try|catch|finally|trap|begin|process|end|dynamicparam|clean)(?-u:\b)")
        .is_match(clause)
    {
        return true;
    }
    rx!(CONSUMER_COMMAND).is_match(command)
}

fn skip_spacing(s: &[char], mut i: usize) -> usize {
    while i < s.len() {
        if is_js_space(s[i]) {
            i += 1;
        } else if s[i] == '`' && matches!(at(s, i + 1), Some('\r' | '\n')) {
            i += if is(s, i + 1, '\r') && is(s, i + 2, '\n') {
                3
            } else {
                2
            };
        } else {
            break;
        }
    }
    i
}

fn is_invoked_after_container(s: &[char], end: usize) -> bool {
    let mut i = end;
    while i < s.len() {
        i = skip_spacing(s, i);
        if !is(s, i, '.') {
            return false;
        }
        i = skip_spacing(s, i + 1);
        let mut method = String::new();
        let quote = match at(s, i) {
            Some(q @ ('\'' | '"')) => {
                i += 1;
                Some(q)
            }
            _ => None,
        };
        while i < s.len() {
            let c = s[i];
            let stop = match quote {
                Some(q) => c == q,
                None => !c.is_ascii_alphabetic(),
            };
            if c == '`' && i + 1 < s.len() {
                method.push(s[i + 1]);
                i += 2;
            } else if stop {
                if quote.is_some() {
                    i += 1;
                }
                break;
            } else {
                method.push(c);
                i += 1;
            }
        }
        i = skip_spacing(s, i);
        if !is(s, i, '(') {
            return false;
        }
        let method = method.to_lowercase();
        if matches!(
            method.as_str(),
            "invoke" | "invokereturnasis" | "invokewithcontext"
        ) {
            return true;
        }
        if method != "getnewclosure" {
            return false;
        }
        i = skip_spacing(s, i + 1);
        if !is(s, i, ')') {
            return false;
        }
        i += 1;
    }
    false
}

fn decode_escapes(s: &[char], mut i: usize, value: &mut String) -> usize {
    let escaped = s[i + 1];
    i += 1;
    if escaped == '\r' && is(s, i + 1, '\n') {
        i += 1;
    }
    if escaped != '\r' && escaped != '\n' {
        value.push(escaped);
    }
    i
}

fn decode_double_quoted_string(content: &str) -> String {
    let s = chars(content);
    let mut value = String::new();
    let mut i = 0;
    while i < s.len() {
        if s[i] != '`' || i + 1 >= s.len() {
            value.push(s[i]);
        } else {
            i = decode_escapes(&s, i, &mut value);
        }
        i += 1;
    }
    value
}

fn static_string_result(body: &str) -> Option<String> {
    let value = chars(js_trim(body));
    if value.len() < 2 {
        return None;
    }
    let quote = value[0];
    if (quote != '\'' && quote != '"') || value[value.len() - 1] != quote {
        return None;
    }
    let content = text(&value[1..value.len() - 1]);
    Some(if quote == '\'' {
        content.replace("''", "'")
    } else {
        decode_double_quoted_string(&content)
    })
}

fn variable_ident_end(s: &[char], i: usize) -> Option<usize> {
    let c = at(s, i)?;
    if !(c.is_ascii_alphabetic() || c == '_') {
        return None;
    }
    let mut j = i + 1;
    while matches!(at(s, j), Some(c) if c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        j += 1;
    }
    Some(j)
}

struct Closers {
    brace: Vec<usize>,
    bracket: Vec<usize>,
}

impl Closers {
    fn new(s: &[char]) -> Closers {
        let mut brace = vec![usize::MAX; s.len() + 1];
        let mut bracket = vec![usize::MAX; s.len() + 1];
        for k in (0..s.len()).rev() {
            brace[k] = if s[k] == '}' { k } else { brace[k + 1] };
            bracket[k] = if s[k] == ']' { k } else { bracket[k + 1] };
        }
        Closers { brace, bracket }
    }
}

fn next_closer(s: &[char], closers: Option<&Closers>, c: char, from: usize) -> Option<usize> {
    let Some(closers) = closers else {
        return (from..s.len()).find(|&k| s[k] == c);
    };
    let table = if c == '}' {
        &closers.brace
    } else {
        &closers.bracket
    };
    table.get(from).copied().filter(|&k| k != usize::MAX)
}

fn variable_end(s: &[char], i: usize) -> Option<usize> {
    variable_end_in(s, i, None)
}

fn variable_end_in(s: &[char], i: usize, closers: Option<&Closers>) -> Option<usize> {
    if !is(s, i, '$') {
        return None;
    }
    if is(s, i + 1, '{') {
        if let Some(close) = next_closer(s, closers, '}', i + 2) {
            if close > i + 2 {
                return Some(close + 1);
            }
        }
    }
    let mut j = variable_ident_end(s, i + 1)?;
    if is(s, j, ':') {
        if let Some(end) = variable_ident_end(s, j + 1) {
            j = end;
        }
    }
    loop {
        if is(s, j, '[') && matches!(at(s, j + 1), Some(c) if c != ']') {
            match next_closer(s, closers, ']', j + 2) {
                Some(k) => {
                    j = k + 1;
                    continue;
                }
                None => break,
            }
        }
        if is(s, j, '.') {
            if let Some(end) = variable_ident_end(s, j + 1) {
                j = end;
                continue;
            }
        }
        break;
    }
    Some(j)
}

fn variable_reference(value: &str) -> Option<String> {
    let trimmed = js_trim(value);
    let s = chars(trimmed);
    (!s.is_empty() && variable_end(&s, 0) == Some(s.len())).then(|| trimmed.to_lowercase())
}

fn expand_static_double_quoted_string(
    content: &str,
    scalars: &HashMap<String, String>,
) -> Option<String> {
    let s = chars(content);
    let mut value = String::new();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == '`' && i + 1 < s.len() {
            i = decode_escapes(&s, i, &mut value) + 1;
            continue;
        }
        if c != '$' {
            value.push(c);
            i += 1;
            continue;
        }
        if is(&s, i + 1, '(') {
            let group = read_balanced_group(&s, i + 1, '(', ')')?;
            let reference = variable_reference(&group.body(&s))?;
            value.push_str(scalars.get(&reference)?);
            i = group.end();
            continue;
        }
        let Some(end) = variable_end(&s, i) else {
            value.push(c);
            i += 1;
            continue;
        };
        let reference = text(&s[i..end]).to_lowercase();
        value.push_str(scalars.get(&reference)?);
        i = end;
    }
    Some(value)
}

fn leading_static_string_result(s: &[char]) -> Option<String> {
    let mut i = skip_js_spaces(s, 0);
    let quote = at(s, i)?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    i += 1;
    let mut value = String::new();
    while i < s.len() {
        let c = s[i];
        if quote == '\'' && c == '\'' && is(s, i + 1, '\'') {
            value.push('\'');
            i += 2;
            continue;
        }
        if quote == '"' && c == '`' && i + 1 < s.len() {
            let escaped = s[i + 1];
            i += 2;
            if escaped == '\r' && is(s, i, '\n') {
                i += 1;
            }
            if escaped != '\r' && escaped != '\n' {
                value.push(escaped);
            }
            continue;
        }
        if c == quote {
            return Some(value);
        }
        value.push(c);
        i += 1;
    }
    None
}

fn enclosing_group_body(value: &str, opening: usize) -> Option<String> {
    let s = chars(value);
    if !is(&s, opening, '(') {
        return None;
    }
    let group = read_balanced_group(&s, opening, '(', ')')?;
    (group.end() == s.len()).then(|| group.body(&s))
}

fn static_scalar_result(body: &str, depth: usize) -> Option<String> {
    if depth > MAX_SCAN_DEPTH {
        return None;
    }
    let value = js_trim(body);
    if let Some(literal) = static_string_result(value) {
        return Some(literal);
    }
    let opening = usize::from(value.starts_with("$("));
    static_scalar_result(&enclosing_group_body(value, opening)?, depth + 1)
}

fn static_command_result(body: &str) -> Option<String> {
    let value = static_scalar_result(body, 0);
    let command = value.as_deref().map(js_trim).unwrap_or("");
    (!command.is_empty() && is_command_name(command)).then(|| command.to_string())
}

fn split_static_array_items(input: &str) -> Option<Vec<String>> {
    let s = chars(input);
    let mut items = Vec::new();
    let mut item = String::new();
    let mut quote: Option<char> = None;
    let mut depth: i64 = 0;
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == '`' && quote == Some('"') && i + 1 < s.len() {
            item.push(c);
            item.push(s[i + 1]);
            i += 2;
            continue;
        }
        if quote == Some('\'') && c == '\'' && is(&s, i + 1, '\'') {
            item.push_str("''");
            i += 2;
            continue;
        }
        if c == '\'' || c == '"' {
            quote = if quote == Some(c) {
                None
            } else {
                quote.or(Some(c))
            };
            item.push(c);
            i += 1;
            continue;
        }
        if quote.is_none() {
            if c == '(' {
                depth += 1;
            } else if c == ')' {
                depth -= 1;
            } else if depth == 0 && c == ',' {
                items.push(std::mem::take(&mut item));
                i += 1;
                continue;
            }
        }
        item.push(c);
        i += 1;
    }
    if quote.is_some() || depth != 0 {
        return None;
    }
    items.push(item);
    Some(items)
}

fn static_string_array_result(body: &str) -> Option<String> {
    let items = split_static_array_items(body)?;
    let values: Option<Vec<String>> = items
        .iter()
        .map(|item| static_scalar_result(item, 0))
        .collect();
    values
        .filter(|values| !values.is_empty())
        .map(|values| values.join(" "))
}

fn is_identifier(value: &str) -> bool {
    rx!(r"^[A-Za-z_][\w-]*$").is_match(value)
}

fn is_command_name(value: &str) -> bool {
    rx!(r"^[A-Za-z_][\w./\\-]*$").is_match(value)
}

fn static_type_name_result(body: &str, depth: usize) -> Option<String> {
    if depth > MAX_SCAN_DEPTH {
        return None;
    }
    let value = js_trim(body);
    if let Some(captures) = rx!(r"^\[([A-Za-z_][\w-]*)\]$").captures(value) {
        return Some(captures[1].to_string());
    }
    if let Some(scalar) = static_scalar_result(value, 0) {
        if is_identifier(&scalar) {
            return Some(scalar);
        }
    }
    if !value.starts_with('(') {
        return None;
    }
    static_type_name_result(&enclosing_group_body(value, 0)?, depth + 1)
}

fn static_output_result(body: &str, depth: usize) -> Option<String> {
    if depth > MAX_SCAN_DEPTH {
        return None;
    }
    if let Some(scalar) = static_scalar_result(body, 0) {
        return Some(js_trim(&scalar).to_string());
    }
    let value = js_trim(body);
    let opening = usize::from(value.starts_with("$("));
    if let Some(inner) = enclosing_group_body(value, opening) {
        return static_output_result(&inner, depth + 1);
    }
    let statements = parse_statements(value);
    if statements.len() != 1 || statements[0].len() != 1 {
        return None;
    }
    let tokens = &statements[0][0].tokens;
    let command = command_basename(&tokens[0]);
    if (command != "write-output" && command != "echo") || tokens.len() < 2 {
        return None;
    }
    Some(tokens[1..].join(" "))
}

fn starts_with_ignore_case(s: &[char], i: usize, word: &str) -> Option<usize> {
    let mut j = i;
    for expected in word.chars() {
        if !matches!(at(s, j), Some(c) if c.to_ascii_lowercase() == expected) {
            return None;
        }
        j += 1;
    }
    Some(j)
}

fn skip_js_spaces(s: &[char], mut i: usize) -> usize {
    while matches!(at(s, i), Some(c) if is_js_space(c)) {
        i += 1;
    }
    i
}

fn is_piped_to_powershell_stdin(s: &[char], end: usize) -> bool {
    let mut i = skip_js_spaces(s, end);
    if !is(s, i, '|') {
        return false;
    }
    i = skip_js_spaces(s, i + 1);
    let Some(mut j) = starts_with_ignore_case(s, i, "pwsh")
        .or_else(|| starts_with_ignore_case(s, i, "powershell"))
    else {
        return false;
    };
    if let Some(after) = starts_with_ignore_case(s, j, ".exe") {
        j = after;
    }
    let spaced = skip_js_spaces(s, j);
    if spaced == j || !is(s, spaced, '-') {
        return false;
    }
    let flag = spaced + 1;
    let Some(after_flag) = starts_with_ignore_case(s, flag, "command")
        .or_else(|| starts_with_ignore_case(s, flag, "c"))
    else {
        return false;
    };
    let spaced = skip_js_spaces(s, after_flag);
    if spaced == after_flag || !is(s, spaced, '-') {
        return false;
    }
    let run_start = spaced + 1;
    let run_end = skip_js_spaces(s, run_start);
    run_end == s.len()
        || is(s, run_end, ';')
        || s[run_start..run_end]
            .iter()
            .any(|&c| c == '\r' || c == '\n')
}

fn mask_quoted_strings(s: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(s.len());
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if quote == Some('\'') {
            out.push(' ');
            if c == '\'' && is(s, i + 1, '\'') {
                out.push(' ');
                i += 1;
            } else if c == '\'' {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == '`' {
            if i + 1 < s.len() {
                if quote.is_some() {
                    out.extend([' ', ' ']);
                } else {
                    out.push(s[i + 1]);
                }
                i += 1;
            } else {
                out.push(if quote.is_some() { ' ' } else { '`' });
            }
            i += 1;
            continue;
        }
        if quote == Some('"') {
            out.push(' ');
            if c == '"' {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == '\'' || c == '"' {
            quote = Some(c);
            out.push(' ');
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn base64_value(c: char) -> Option<u32> {
    match c {
        'A'..='Z' => Some(c as u32 - 'A' as u32),
        'a'..='z' => Some(c as u32 - 'a' as u32 + 26),
        '0'..='9' => Some(c as u32 - '0' as u32 + 52),
        '+' => Some(62),
        '/' => Some(63),
        _ => None,
    }
}

fn decode_utf16le_base64(value: &str) -> Option<String> {
    let encoded = js_trim(value);
    let data = encoded.trim_end_matches('=');
    if encoded.is_empty()
        || !encoded.len().is_multiple_of(4)
        || data.is_empty()
        || encoded.len() - data.len() > 2
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(data.len() * 3 / 4);
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for c in data.chars() {
        buffer = (buffer << 6) | base64_value(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    if buffer != 0 || bytes.is_empty() || bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let decoded: String = char::decode_utf16(units)
        .map(|unit| unit.unwrap_or('\u{E000}'))
        .collect();
    if decoded.is_empty() || decoded.contains('\u{FFFD}') || decoded.contains('\0') {
        return None;
    }
    Some(decoded)
}

fn assignment_operator_len(s: &[char], i: usize) -> Option<usize> {
    match (at(s, i), at(s, i + 1)) {
        (Some('+' | '-' | '*' | '/' | '%'), Some('=')) => Some(2),
        (Some('='), _) => Some(1),
        _ => None,
    }
}

struct ScalarAssignment {
    variable_start: usize,
    variable_end: usize,
    value: Option<String>,
    end: usize,
}

fn scalar_assignment_tail(s: &[char], start: usize) -> Option<usize> {
    let run_end = skip_js_spaces(s, start);
    if run_end == s.len() || is(s, run_end, ';') {
        return Some(run_end);
    }
    (start..run_end).rev().find(|&k| s[k] == '\n')
}

fn scalar_assignment_at(s: &[char], start: usize, closers: &Closers) -> Option<ScalarAssignment> {
    let variable_start = skip_js_spaces(s, start);
    let variable_end = variable_end_in(s, variable_start, Some(closers))?;
    let mut k = skip_js_spaces(s, variable_end);
    if !is(s, k, '=') {
        return None;
    }
    k = skip_js_spaces(s, k + 1);
    let quote = at(s, k)?;
    let build = |end: usize, value: Option<String>| ScalarAssignment {
        variable_start,
        variable_end,
        value,
        end,
    };
    if quote == '\'' {
        let mut closes = Vec::new();
        let mut c = k + 1;
        while c < s.len() {
            if s[c] == '\'' {
                closes.push(c);
                if is(s, c + 1, '\'') {
                    c += 2;
                    continue;
                }
                break;
            }
            c += 1;
        }
        for &close in closes.iter().rev() {
            if let Some(end) = scalar_assignment_tail(s, close + 1) {
                let content = text(&s[k + 1..close]).replace("''", "'");
                return Some(build(end, Some(content)));
            }
        }
        return None;
    }
    if quote != '"' {
        return None;
    }
    let mut c = k + 1;
    loop {
        match at(s, c)? {
            '`' if c + 1 < s.len() => c += 2,
            '`' => return None,
            '"' => break,
            _ => c += 1,
        }
    }
    let end = scalar_assignment_tail(s, c + 1)?;
    let content = &s[k + 1..c];
    let unescaped_dollar = content
        .iter()
        .enumerate()
        .any(|(index, &ch)| ch == '$' && (index == 0 || content[index - 1] != '`'));
    let value = (!unescaped_dollar).then(|| decode_double_quoted_string(&text(content)));
    Some(build(end, value))
}

fn collect_static_scalar_assignments(s: &[char], scalars: &mut HashMap<String, String>) {
    let closers = Closers::new(s);
    let mut first_references: HashMap<String, usize> = HashMap::new();
    let mut i = 0;
    while i < s.len() {
        match variable_end_in(s, i, Some(&closers)) {
            Some(end) => {
                first_references
                    .entry(text(&s[i..end]).to_lowercase())
                    .or_insert(i);
                i = end;
            }
            None => i += 1,
        }
    }
    let mut assignment_counts: HashMap<String, usize> = HashMap::new();
    let mut i = 0;
    while i < s.len() {
        if let Some(end) = variable_end_in(s, i, Some(&closers)) {
            let k = skip_js_spaces(s, end);
            if let Some(len) = assignment_operator_len(s, k) {
                *assignment_counts
                    .entry(text(&s[i..end]).to_lowercase())
                    .or_insert(0) += 1;
                i = k + len;
                continue;
            }
        }
        i += 1;
    }
    let mut p = 0;
    while p < s.len() {
        let mut found = if p == 0 {
            scalar_assignment_at(s, 0, &closers)
        } else {
            None
        };
        if found.is_none() && matches!(s[p], ';' | '\r' | '\n') {
            found = scalar_assignment_at(s, p + 1, &closers);
        }
        let Some(assignment) = found else {
            p += 1;
            continue;
        };
        let name = text(&s[assignment.variable_start..assignment.variable_end]).to_lowercase();
        if let Some(value) = assignment.value {
            if first_references.get(&name) == Some(&assignment.variable_start) {
                scalars.insert(name, value);
            }
        }
        p = assignment.end;
    }
    for (name, count) in assignment_counts {
        if count != 1 {
            scalars.remove(&name);
        }
    }
}

#[derive(Clone, Default)]
struct Meta {
    quoted: Vec<bool>,
    kinds: Vec<Option<char>>,
    sources: Vec<String>,
    inline: Vec<Option<char>>,
}

#[derive(Clone, Default)]
struct Seg {
    tokens: Vec<String>,
    meta: Option<Meta>,
    call_op: bool,
}

impl Seg {
    fn plain(tokens: Vec<String>) -> Seg {
        Seg {
            tokens,
            meta: None,
            call_op: false,
        }
    }

    fn len(&self) -> usize {
        self.tokens.len()
    }

    fn get(&self, i: usize) -> Option<&str> {
        self.tokens.get(i).map(String::as_str)
    }

    fn quoted(&self, i: usize) -> bool {
        self.meta
            .as_ref()
            .and_then(|m| m.quoted.get(i).copied())
            .unwrap_or(false)
    }

    fn quoted_all(&self) -> Vec<bool> {
        self.meta
            .as_ref()
            .map(|m| m.quoted.clone())
            .unwrap_or_default()
    }

    fn kind(&self, i: usize) -> Option<char> {
        self.meta
            .as_ref()
            .and_then(|m| m.kinds.get(i).copied().flatten())
    }

    fn inline_kind(&self, i: usize) -> Option<char> {
        self.meta
            .as_ref()
            .and_then(|m| m.inline.get(i).copied().flatten())
    }

    fn source(&self, i: usize) -> Option<&str> {
        self.meta
            .as_ref()
            .and_then(|m| m.sources.get(i).map(String::as_str))
    }

    fn rest(&self, from: usize) -> &[String] {
        self.tokens.get(from..).unwrap_or(&[])
    }
}

fn join_with(first: &str, rest: &[String]) -> String {
    std::iter::once(first)
        .chain(rest.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quoted_at(quoted: &[bool], i: usize) -> bool {
    quoted.get(i).copied().unwrap_or(false)
}

#[derive(Default)]
struct Word {
    text: String,
    source: String,
    has_quoted: bool,
    has_unquoted: bool,
    quote_kind: Option<char>,
    inline_kind: Option<char>,
    inline_closed: bool,
}

#[derive(Default)]
struct Parser {
    statements: Vec<Vec<Seg>>,
    statement: Vec<Seg>,
    tokens: Vec<String>,
    meta: Meta,
    word: Word,
    quote: Option<char>,
    paren_depth: usize,
    call_pending: bool,
}

impl Parser {
    fn mark_inline_mixed(&mut self) {
        if self.word.inline_closed {
            self.word.inline_kind = Some(MIXED);
        }
    }

    fn append_unquoted(&mut self, c: char) {
        self.word.text.push(c);
        self.word.source.push(c);
        self.word.has_unquoted = true;
    }

    fn append_quoted(&mut self, c: char) {
        self.word.text.push(c);
        self.word.source.push(c);
        self.word.has_quoted = true;
    }

    fn flush_word(&mut self) {
        let word = std::mem::take(&mut self.word);
        if word.text.is_empty() {
            return;
        }
        let quoted_only = word.has_quoted && !word.has_unquoted;
        self.tokens.push(word.text);
        self.meta.quoted.push(quoted_only);
        self.meta
            .kinds
            .push(if quoted_only { word.quote_kind } else { None });
        self.meta.sources.push(word.source);
        self.meta
            .inline
            .push(if word.inline_closed && word.inline_kind != Some(MIXED) {
                word.inline_kind
            } else {
                None
            });
    }

    fn flush_segment(&mut self) {
        self.flush_word();
        let tokens = std::mem::take(&mut self.tokens);
        let meta = std::mem::take(&mut self.meta);
        if !tokens.is_empty() {
            self.statement.push(Seg {
                tokens,
                meta: Some(meta),
                call_op: self.call_pending,
            });
            self.call_pending = false;
        }
    }

    fn flush_statement(&mut self) {
        self.flush_segment();
        let statement = std::mem::take(&mut self.statement);
        if !statement.is_empty() {
            self.statements.push(statement);
        }
    }

    fn consume_single_quoted(&mut self, s: &[char], i: usize) -> usize {
        let c = s[i];
        if c == '\'' && is(s, i + 1, '\'') {
            self.word.text.push('\'');
            self.word.source.push_str("''");
            return i + 1;
        }
        if c == '\'' {
            self.quote = None;
            if self.word.inline_kind == Some('\'') {
                self.word.inline_closed = true;
            }
            return i;
        }
        self.append_quoted(c);
        i
    }

    fn consume_double_quoted(&mut self, s: &[char], i: usize) -> usize {
        let c = s[i];
        if c == '"' {
            self.quote = None;
            if self.word.inline_kind == Some('"') {
                self.word.inline_closed = true;
            }
            return i;
        }
        self.append_quoted(c);
        i
    }

    fn consume_backtick(&mut self, s: &[char], i: usize) -> usize {
        if i + 1 >= s.len() {
            self.word.text.push('`');
            self.word.source.push('`');
            return i;
        }
        let escaped = s[i + 1];
        self.word.source.push('`');
        self.word.source.push(escaped);
        if escaped == '\n' || escaped == '\r' {
            if escaped == '\r' && is(s, i + 2, '\n') {
                self.word.source.push('\n');
                return i + 2;
            }
            return i + 1;
        }
        self.mark_inline_mixed();
        self.word.text.push(escaped);
        if self.quote.is_some() {
            self.word.has_quoted = true;
        } else {
            self.word.has_unquoted = true;
        }
        i + 1
    }

    fn open_quote(&mut self, c: char) {
        if self.word.inline_closed {
            self.word.inline_kind = Some(MIXED);
        } else if self.word.inline_kind.is_none() && rx!(r"^-+[^:\s]+:$").is_match(&self.word.text)
        {
            self.word.inline_kind = Some(c);
        }
        self.quote = Some(c);
        self.word.has_quoted = true;
        self.word.quote_kind = match self.word.quote_kind {
            None => Some(c),
            Some(kind) if kind == c => Some(c),
            Some(_) => Some(MIXED),
        };
    }

    fn consume_structural(&mut self, c: char) -> bool {
        if c == '(' {
            self.mark_inline_mixed();
            self.paren_depth += 1;
            self.append_unquoted(c);
            return true;
        }
        if c == ')' && self.paren_depth > 0 {
            self.mark_inline_mixed();
            self.paren_depth -= 1;
            self.append_unquoted(c);
            return true;
        }
        if self.paren_depth == 0 && (c == ';' || c == '\n' || c == '\r') {
            self.flush_statement();
            return true;
        }
        if self.paren_depth == 0 && c == '|' {
            self.flush_segment();
            return true;
        }
        if self.paren_depth == 0 && c == '&' {
            if !self.word.text.is_empty() || !self.tokens.is_empty() {
                self.flush_statement();
            }
            self.call_pending = true;
            return true;
        }
        if is_js_space(c) {
            self.flush_word();
            return true;
        }
        false
    }
}

fn parse_statements(input: &str) -> Vec<Vec<Seg>> {
    let s = chars(input);
    let mut parser = Parser::default();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if parser.quote == Some('\'') {
            i = parser.consume_single_quoted(&s, i) + 1;
            continue;
        }
        if c == '`' {
            i = parser.consume_backtick(&s, i) + 1;
            continue;
        }
        if parser.quote == Some('"') {
            i = parser.consume_double_quoted(&s, i) + 1;
            continue;
        }
        if c == '\'' || c == '"' {
            parser.open_quote(c);
            i += 1;
            continue;
        }
        if parser.consume_structural(c) {
            i += 1;
            continue;
        }
        parser.mark_inline_mixed();
        parser.append_unquoted(c);
        i += 1;
    }
    parser.flush_statement();
    parser.statements
}

fn is_clause_keyword(clause: &str) -> bool {
    rx!(r"(?i)^(?:if|elseif|else|for|foreach|while|do|switch|default|try|catch|finally|trap|function|filter|workflow|begin|process|end|dynamicparam|clean)(?-u:\b)")
        .is_match(clause)
}

#[derive(Clone, Copy)]
struct Container {
    subexpression: bool,
    grouping: bool,
    script_block: bool,
    hashtable: bool,
    opening: usize,
    open: char,
    close: char,
}

struct Extracted {
    bodies: Vec<(String, bool)>,
    deferred: Vec<(String, String)>,
    outer: String,
}

struct ContainerScan<'a> {
    input: &'a [char],
    execute_bare: bool,
    scalars: &'a HashMap<String, String>,
    bodies: Vec<(String, bool)>,
    deferred: Vec<(String, String)>,
    masked: Vec<char>,
    overrides: HashMap<usize, String>,
    quote: Option<char>,
    braced_variable: bool,
    context: String,
    context_len: usize,
    context_truncated: bool,
}

impl<'a> ContainerScan<'a> {
    fn reset_context(&mut self) {
        self.context.clear();
        self.context_len = 0;
        self.context_truncated = false;
    }

    fn push_context(&mut self, c: char) {
        self.context.push(c);
        self.context_len += 1;
    }

    fn append_context_space(&mut self) {
        if !self.context.is_empty() && !self.context.ends_with(' ') {
            self.push_context(' ');
        }
    }

    fn append_context(&mut self, c: char) {
        if c == ';' || c == '}' {
            self.reset_context();
        } else if c == '\n' || c == '\r' {
            if is_clause_keyword(current_clause(&self.context)) {
                self.append_context_space();
            } else {
                self.reset_context();
            }
        } else if is_js_space(c) {
            self.append_context_space();
        } else {
            self.push_context(c);
        }
        if self.context_len > MAX_CONTEXT_LENGTH {
            let keep = MAX_CONTEXT_LENGTH / 2;
            let start = self
                .context
                .char_indices()
                .nth(self.context_len - keep)
                .map_or(self.context.len(), |(index, _)| index);
            self.context = self.context[start..].to_string();
            self.context_len = keep;
            self.context_truncated = true;
        }
    }

    fn append_context_str(&mut self, value: &str) {
        for c in value.chars() {
            self.append_context(c);
        }
    }

    fn consume_braced_variable_char(&mut self, i: usize) -> usize {
        let c = self.input[i];
        if c == '`' && i + 1 < self.input.len() {
            self.append_context(self.input[i + 1]);
            return i + 1;
        }
        if c == '}' {
            self.push_context(c);
            self.braced_variable = false;
        } else {
            self.append_context(c);
        }
        i
    }

    fn consume_escape(&mut self, i: usize) -> usize {
        if self.quote.is_none() && i + 1 < self.input.len() {
            let escaped = self.input[i + 1];
            self.append_context(if escaped == '\n' || escaped == '\r' {
                ' '
            } else {
                escaped
            });
            if escaped == '\r' && is(self.input, i + 2, '\n') {
                return i + 2;
            }
        }
        i + 1
    }

    fn consume_inert_char(&mut self, i: usize) -> Option<usize> {
        let c = self.input[i];
        if self.braced_variable {
            return Some(self.consume_braced_variable_char(i));
        }
        if self.quote == Some('\'') {
            if c == '\'' && is(self.input, i + 1, '\'') {
                return Some(i + 1);
            }
            if c == '\'' {
                self.quote = None;
            }
            return Some(i);
        }
        if c == '`' {
            return Some(self.consume_escape(i));
        }
        if self.quote.is_none() && c == '\'' {
            self.quote = Some('\'');
            self.append_context(' ');
            return Some(i);
        }
        if self.quote.is_none() && c == '$' && is(self.input, i + 1, '{') {
            self.append_context_str("${");
            self.braced_variable = true;
            return Some(i + 1);
        }
        if c == '"' {
            self.quote = if self.quote == Some('"') {
                None
            } else {
                Some('"')
            };
            if self.quote == Some('"') {
                self.append_context(' ');
            }
            return Some(i);
        }
        None
    }

    fn read_container_opener(&mut self, i: usize) -> Option<Container> {
        let c = self.input[i];
        let subexpression = c == '$' && is(self.input, i + 1, '(');
        if self.quote == Some('"') && !subexpression {
            return None;
        }
        let unquoted = self.quote.is_none();
        let array = unquoted && c == '@' && is(self.input, i + 1, '(');
        let grouping = unquoted && c == '(';
        let script_block = unquoted && c == '{';
        if !subexpression && !array && !grouping && !script_block {
            if unquoted {
                self.append_context(c);
            }
            return None;
        }
        if grouping
            && rx!(r"(?i)(?:^|\s)cmd(?:\.exe)?\s+/[ck](?:\s|$)")
                .is_match(current_clause(&self.context))
        {
            self.append_context(c);
            return None;
        }
        Some(Container {
            subexpression,
            grouping,
            script_block,
            hashtable: script_block && i > 0 && self.input[i - 1] == '@',
            opening: if subexpression || array { i + 1 } else { i },
            open: if script_block { '{' } else { '(' },
            close: if script_block { '}' } else { ')' },
        })
    }

    fn queue_created_script_block(&mut self, body: &str, clause: &str, invoked_after: bool) {
        let creates = rx!(format!(r"(?i){CREATE_SCRIPT_BLOCK}\s*$")).is_match(clause);
        if !creates || !(invoked_after || self.execute_bare) {
            return;
        }
        let script = static_string_result(body)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                variable_reference(body).and_then(|reference| self.scalars.get(&reference).cloned())
            });
        if let Some(script) = script.filter(|value| !value.is_empty()) {
            self.bodies.push((script, true));
        }
    }

    fn queue_container_body(
        &mut self,
        container: &Container,
        body: &str,
        prefix: &str,
        invokes: bool,
        invoked_after: bool,
    ) {
        let clause = current_clause(prefix);
        let should_scan = self.context_truncated
            || !container.script_block
            || container.hashtable
            || invoked_after
            || is_executable_script_block(prefix, self.execute_bare);
        if should_scan {
            let nested = container.script_block && rx!(r"(?i)^switch(?-u:\b)").is_match(clause);
            self.bodies.push((
                body.to_string(),
                self.execute_bare
                    || invoked_after
                    || nested
                    || (!container.script_block && invokes),
            ));
        } else if let Some(name) = deferred_script_block_name(prefix) {
            self.deferred.push((body.to_string(), name));
        }
        self.queue_created_script_block(body, clause, invoked_after);
    }

    fn static_container_command(
        &self,
        container: &Container,
        body: &str,
        end: usize,
        prefix: &str,
        invokes: bool,
    ) -> Option<String> {
        let clause = current_clause(prefix);
        if container.subexpression || invokes {
            let output = static_output_result(body, 0);
            if output.is_some() || !container.subexpression {
                return output;
            }
            return variable_reference(body)
                .and_then(|reference| self.scalars.get(&reference).cloned());
        }
        if rx!(r"(?i)^(?:start-process|saps|start)(?-u:\b)").is_match(clause) {
            return static_string_array_result(body);
        }
        if rx!(r"(?i)^new-object(?-u:\b)").is_match(clause) {
            return static_type_name_result(body, 0);
        }
        if is_piped_to_powershell_stdin(self.input, end) {
            return static_scalar_result(body, 0);
        }
        static_command_result(body)
    }

    fn resolve_container_command(
        &self,
        container: &Container,
        body: &str,
        end: usize,
        prefix: &str,
        invokes: bool,
    ) -> Option<String> {
        if container.script_block {
            return None;
        }
        let resolved = self
            .static_container_command(container, body, end, prefix, invokes)
            .filter(|value| !value.is_empty());
        if resolved.is_some() {
            return resolved;
        }
        let masked_body = text(&mask_quoted_strings(&chars(body)));
        let block_expression =
            rx!(format!(r"(?i)\{{|{CREATE_SCRIPT_BLOCK}")).is_match(&masked_body);
        let dynamic = invokes_dynamic_result(prefix, container.grouping);
        (dynamic && !block_expression).then(|| DYNAMIC_EXECUTION_MARKER.to_string())
    }

    fn record_container(&mut self, container: &Container, group: Group, i: usize) {
        let within_double_quote = self.quote == Some('"');
        let prefix = std::mem::take(&mut self.context);
        let invokes = invokes_container_result(&prefix, container.grouping);
        let invoked_after = is_invoked_after_container(self.input, group.end());
        let body = group.body(self.input);
        self.queue_container_body(container, &body, &prefix, invokes, invoked_after);
        for slot in &mut self.masked[i..group.end()] {
            *slot = ' ';
        }
        let resolved =
            self.resolve_container_command(container, &body, group.end(), &prefix, invokes);
        self.context = prefix;
        if let Some(command) = resolved {
            if !within_double_quote {
                self.append_context_str(&command);
            }
            self.overrides.insert(i, command);
        } else if container.script_block {
            if !invokes {
                self.reset_context();
            }
        } else if !within_double_quote {
            self.append_context(' ');
        }
    }
}

fn extract_executable_containers(
    input: &[char],
    execute_bare: bool,
    scalars: &HashMap<String, String>,
) -> Extracted {
    let mut scan = ContainerScan {
        input,
        execute_bare,
        scalars,
        bodies: Vec::new(),
        deferred: Vec::new(),
        masked: input.to_vec(),
        overrides: HashMap::new(),
        quote: None,
        braced_variable: false,
        context: String::new(),
        context_len: 0,
        context_truncated: false,
    };
    let mut i = 0;
    while i < input.len() {
        if let Some(end) = scan.consume_inert_char(i) {
            i = end + 1;
            continue;
        }
        let Some(container) = scan.read_container_opener(i) else {
            i += 1;
            continue;
        };
        let Some(group) =
            read_balanced_group(input, container.opening, container.open, container.close)
        else {
            for slot in &mut scan.masked[i..] {
                *slot = ' ';
            }
            break;
        };
        scan.record_container(&container, group, i);
        i = group.end();
    }
    let mut outer = String::with_capacity(scan.masked.len());
    for (index, c) in scan.masked.iter().enumerate() {
        match scan.overrides.get(&index) {
            Some(command) => outer.push_str(command),
            None => outer.push(*c),
        }
    }
    Extracted {
        bodies: scan.bodies,
        deferred: scan.deferred,
        outer,
    }
}

fn split_cmd_segments(payload: &str) -> Vec<String> {
    let s = chars(payload);
    let mut segments = Vec::new();
    let mut segment = String::new();
    let mut quote = false;
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == '^' && i + 1 < s.len() {
            segment.push(s[i + 1]);
            i += 2;
            continue;
        }
        if c == '"' {
            quote = !quote;
            i += 1;
            continue;
        }
        if !quote && (c == '&' || c == '|') {
            if !js_trim(&segment).is_empty() {
                segments.push(js_trim(&segment).to_string());
            }
            segment.clear();
            i += 1;
            continue;
        }
        segment.push(c);
        i += 1;
    }
    if !js_trim(&segment).is_empty() {
        segments.push(js_trim(&segment).to_string());
    }
    segments
}

fn strip_cmd_redirections(words: &mut Vec<String>) {
    while !words.is_empty() && rx!(r"^\d*(?:>>?|<<?)").is_match(&words[0]) {
        let redirection = words.remove(0);
        if rx!(r"^\d*(?:>>?|<<?)$").is_match(&redirection) && !words.is_empty() {
            words.remove(0);
        }
    }
}

fn word_matches(words: &[String], i: usize, re: &Regex) -> bool {
    words.get(i).is_some_and(|word| re.is_match(word))
}

fn cmd_if_command_index(true_branch: &[String]) -> usize {
    let mut index = 1;
    if word_matches(true_branch, index, rx!(r"(?i)^/i$")) {
        index += 1;
    }
    if word_matches(true_branch, index, rx!(r"(?i)^not$")) {
        index += 1;
    }
    if word_matches(
        true_branch,
        index,
        rx!(r"(?i)^(?:exist|defined|errorlevel|cmdextversion)$"),
    ) {
        return index + 2;
    }
    if word_matches(
        true_branch,
        index + 1,
        rx!(r"(?i)^(?:equ|neq|lss|leq|gtr|geq)$"),
    ) {
        return index + 3;
    }
    index + 1
}

fn is_known_cmd_command(word: &str) -> bool {
    let name = command_basename(word);
    CMD_DELETE_COMMANDS.contains(&name.as_str())
        || POWERSHELL_COMMANDS.contains(&name.as_str())
        || matches!(name.as_str(), "call" | "cmd" | "for" | "if" | "start")
}

fn cmd_start_target(input_words: &[String]) -> Vec<String> {
    let mut words: Vec<String> = input_words[1..].to_vec();
    while !words.is_empty() && words[0].starts_with('/') {
        let option = words.remove(0).to_lowercase();
        if rx!(r"^/(?:d|node|affinity)$").is_match(&option) && !words.is_empty() {
            words.remove(0);
        }
    }
    if words.len() > 1 && !is_known_cmd_command(&words[0]) {
        if let Some(index) = words.iter().position(|word| is_known_cmd_command(word)) {
            if index > 0 {
                words.drain(..index);
            }
        }
    }
    words
}

fn strip_leading_cmd_markers(word: &str) -> String {
    word.trim_start_matches('@')
        .trim_start_matches('(')
        .to_string()
}

#[derive(Default)]
struct Definition {
    body: String,
    name: String,
    depth: usize,
}

#[derive(Default)]
struct ScanState {
    definitions: Vec<Definition>,
    deferred: HashMap<String, Vec<usize>>,
    invoked: HashSet<String>,
    invoked_order: Vec<String>,
    pending: Vec<String>,
    resolving: bool,
    scanned: HashSet<usize>,
    scalars: HashMap<String, String>,
    aliases: HashMap<String, String>,
}

struct Exec {
    first_quoted: bool,
    quoted: Vec<bool>,
    tokens: Seg,
}

fn is_assignment_target(value: &str) -> bool {
    rx!(format!(r"^(?:\[[^\]]+\])?{VARIABLE}(?:,{VARIABLE})*$")).is_match(value)
}

fn executable_segment(seg: &Seg) -> Exec {
    let first = seg.get(0).unwrap_or("");
    let quoted = seg.quoted_all();
    let inline =
        rx!(r"^([^\n\r\u{2028}\u{2029}]+?)(\+=|-=|\*=|/=|%=|=)([^\n\r\u{2028}\u{2029}]+)$");
    if let Some(captures) = inline.captures(first) {
        if is_assignment_target(&captures[1]) {
            let mut tokens = vec![captures[3].to_string()];
            tokens.extend_from_slice(seg.rest(1));
            let mut flags = vec![false];
            flags.extend(quoted.iter().skip(1));
            return Exec {
                first_quoted: false,
                quoted: flags,
                tokens: Seg::plain(tokens),
            };
        }
    }
    if seg.len() >= 2
        && is_assignment_target(first)
        && rx!(r"^(?:=|\+=|-=|\*=|/=|%=)$").is_match(&seg.tokens[1])
    {
        return Exec {
            first_quoted: seg.quoted(2),
            quoted: quoted.iter().skip(2).copied().collect(),
            tokens: Seg::plain(seg.rest(2).to_vec()),
        };
    }
    if first.eq_ignore_ascii_case("return") && seg.len() > 1 {
        return Exec {
            first_quoted: seg.quoted(1),
            quoted: quoted.iter().skip(1).copied().collect(),
            tokens: Seg::plain(seg.rest(1).to_vec()),
        };
    }
    Exec {
        first_quoted: seg.quoted(0),
        quoted,
        tokens: seg.clone(),
    }
}

fn start_process_parameter_name(token: &str) -> Option<&'static str> {
    if !token.starts_with('-') {
        return None;
    }
    let name = bare_parameter_name(token);
    if name == "args" {
        return Some("argumentlist");
    }
    let mut candidates = START_PROCESS_VALUE_PARAMETERS
        .iter()
        .chain(START_PROCESS_SWITCH_PARAMETERS)
        .filter(|parameter| parameter.starts_with(&name));
    match (candidates.next(), candidates.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

fn takes_value(parameter: &str, token: &str) -> bool {
    START_PROCESS_VALUE_PARAMETERS.contains(&parameter) && parameter_value(token).is_empty()
}

fn normalize_argument_list(parts: &[String]) -> String {
    let joined = parts.join(" ");
    let mut payload = js_trim(&joined).to_string();
    if rx!(r"^@?\(").is_match(&payload) && payload.ends_with(')') {
        payload = rx!(r"^@?\(\s*").replace(&payload, "").into_owned();
        payload = rx!(r"\s*\)$").replace(&payload, "").into_owned();
    }
    let spaced = rx!(r"\s*,\s*").replace_all(&payload, " ");
    js_trim(&spaced).to_string()
}

fn start_process_target(tokens: &Seg, quoted: &[bool]) -> (Option<String>, Option<Vec<String>>) {
    let mut file_path = None;
    for i in 1..tokens.len() {
        if quoted_at(quoted, i)
            || start_process_parameter_name(&tokens.tokens[i]) != Some("filepath")
        {
            continue;
        }
        let inline = parameter_value(&tokens.tokens[i]);
        file_path = if inline.is_empty() {
            tokens.get(i + 1).map(str::to_string)
        } else {
            Some(inline.to_string())
        };
        break;
    }
    let mut executable = file_path;
    let mut argument_parts = None;
    let mut i = 1;
    while i < tokens.len() {
        let token = &tokens.tokens[i];
        let quoted_token = quoted_at(quoted, i);
        let parameter = if quoted_token {
            None
        } else {
            start_process_parameter_name(token)
        };
        if parameter == Some("argumentlist") {
            let inline = parameter_value(token);
            let end = (i + 1..tokens.len())
                .find(|&k| {
                    !quoted_at(quoted, k)
                        && start_process_parameter_name(&tokens.tokens[k]).is_some()
                })
                .unwrap_or(tokens.len());
            let mut parts = Vec::new();
            if !inline.is_empty() {
                parts.push(inline.to_string());
            }
            parts.extend_from_slice(&tokens.tokens[i + 1..end]);
            argument_parts = Some(parts);
            break;
        }
        if let Some(parameter) = parameter {
            if takes_value(parameter, token) {
                i += 1;
            }
            i += 1;
            continue;
        }
        if (quoted_token || !token.starts_with('-')) && executable.is_none() {
            executable = Some(token.clone());
        }
        i += 1;
    }
    if argument_parts.is_none() {
        if let Some(executable) = executable.as_deref() {
            argument_parts = start_process_positional_arguments(tokens, quoted, executable);
        }
    }
    (executable, argument_parts)
}

fn start_process_positional_arguments(
    tokens: &Seg,
    quoted: &[bool],
    executable: &str,
) -> Option<Vec<String>> {
    let mut executable_seen = false;
    let mut i = 1;
    while i < tokens.len() {
        let token = &tokens.tokens[i];
        let parameter = if quoted_at(quoted, i) {
            None
        } else {
            start_process_parameter_name(token)
        };
        if let Some(parameter) = parameter {
            if parameter == "filepath" {
                executable_seen = true;
            }
            if takes_value(parameter, token) {
                i += 1;
            }
            i += 1;
            continue;
        }
        if !executable_seen && token == executable {
            executable_seen = true;
            i += 1;
            continue;
        }
        if executable_seen {
            return Some(tokens.tokens[i..].to_vec());
        }
        i += 1;
    }
    None
}

fn new_object_class_name(tokens: &Seg, quoted: &[bool]) -> Option<String> {
    for i in 1..tokens.len() {
        let token = &tokens.tokens[i];
        if !quoted_at(quoted, i) && is_parameter_prefix(token, "typename") {
            let inline = parameter_value(token);
            return if inline.is_empty() {
                tokens.get(i + 1).map(str::to_string)
            } else {
                Some(inline.to_string())
            };
        }
        if !token.starts_with('-') {
            return Some(token.clone());
        }
    }
    None
}

fn alias_parameter_name(token: &str) -> Option<&'static str> {
    let name = bare_parameter_name(token);
    if let Some((_, full)) = ALIAS_PARAMETER_ABBREVIATIONS
        .iter()
        .find(|(short, _)| *short == name)
    {
        return Some(full);
    }
    let parameters = || ALIAS_VALUE_PARAMETERS.iter().chain(ALIAS_SWITCH_PARAMETERS);
    if let Some(exact) = parameters().find(|parameter| **parameter == name) {
        return Some(exact);
    }
    let mut matches =
        parameters().filter(|parameter| !name.is_empty() && parameter.starts_with(&name));
    match (matches.next(), matches.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct AliasArgument {
    index: usize,
    inline: bool,
}

struct AliasArguments {
    named: HashMap<&'static str, AliasArgument>,
    positional: Vec<AliasArgument>,
    ambiguous: bool,
}

fn alias_arguments(tokens: &Seg, quoted: &[bool]) -> AliasArguments {
    let mut named = HashMap::new();
    let mut positional = Vec::new();
    let mut ambiguous = false;
    let mut i = 1;
    while i < tokens.len() {
        let token = &tokens.tokens[i];
        if quoted_at(quoted, i) || !token.starts_with('-') {
            positional.push(AliasArgument {
                index: i,
                inline: false,
            });
            if !quoted_at(quoted, i) && token.starts_with('@') {
                ambiguous = true;
            }
            i += 1;
            continue;
        }
        let Some(parameter) = alias_parameter_name(token) else {
            ambiguous = true;
            i += 1;
            continue;
        };
        if named.contains_key(parameter) {
            ambiguous = true;
        }
        let inline = token.contains(':');
        let takes_value = ALIAS_VALUE_PARAMETERS.contains(&parameter);
        if takes_value && !inline {
            i += 1;
        }
        if takes_value && tokens.get(i).is_none() {
            ambiguous = true;
        }
        named.insert(parameter, AliasArgument { index: i, inline });
        if parameter == "option" {
            while i + 1 < tokens.len()
                && !quoted_at(quoted, i)
                && (tokens.tokens[i].ends_with(',') || tokens.tokens[i + 1].starts_with(','))
            {
                i += 1;
            }
        }
        i += 1;
    }
    AliasArguments {
        named,
        positional,
        ambiguous,
    }
}

fn static_token_value(
    tokens: &Seg,
    index: usize,
    inline: bool,
    scalars: &HashMap<String, String>,
) -> Option<String> {
    let raw = tokens.get(index).unwrap_or("");
    let value = if inline { parameter_value(raw) } else { raw };
    let kind = if inline {
        tokens.inline_kind(index)
    } else {
        tokens.kind(index)
    };
    if kind == Some('\'') {
        return Some(value.to_string());
    }
    let source = if inline {
        parameter_value(tokens.source(index).unwrap_or(raw))
    } else {
        tokens.source(index).unwrap_or(value)
    };
    expand_static_double_quoted_string(source, scalars)
}

fn static_alias_definitions(
    tokens: &Seg,
    quoted: &[bool],
    scalars: &HashMap<String, String>,
) -> Vec<(String, String)> {
    let args = alias_arguments(tokens, quoted);
    let resolve = |argument: Option<AliasArgument>| {
        argument.and_then(|argument| {
            static_token_value(tokens, argument.index, argument.inline, scalars)
        })
    };
    let mut positional_index = 0;
    let mut next_positional = || {
        let argument = args.positional.get(positional_index).copied();
        positional_index += 1;
        argument
    };
    let name_argument = match args.named.get("name") {
        Some(argument) => Some(*argument),
        None => next_positional(),
    };
    let value_argument = match args.named.get("value") {
        Some(argument) => Some(*argument),
        None => next_positional(),
    };
    let name = resolve(name_argument);
    let value = resolve(value_argument);
    let ambiguous = args.ambiguous || positional_index < args.positional.len();
    let possible_names: &[AliasArgument] = if args.named.contains_key("value") {
        &args.positional
    } else {
        &args.positional[..args.positional.len().saturating_sub(1)]
    };
    let mut names = vec![name];
    if ambiguous && !args.named.contains_key("name") {
        names.extend(
            possible_names
                .iter()
                .map(|argument| resolve(Some(*argument))),
        );
    }
    let target = match value {
        Some(value) if !ambiguous && !value.starts_with('@') => value,
        _ => DYNAMIC_EXECUTION_MARKER.to_string(),
    };
    if !is_command_name(&target) {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    names
        .into_iter()
        .flatten()
        .filter(|candidate| is_identifier(candidate) && seen.insert(candidate.clone()))
        .map(|candidate| (candidate.to_lowercase(), target.clone()))
        .collect()
}

struct Scanner {
    findings: Vec<&'static str>,
    elevated: Option<bool>,
    state: ScanState,
}

impl Scanner {
    fn new(elevated: Option<bool>) -> Scanner {
        Scanner {
            findings: Vec::new(),
            elevated,
            state: ScanState::default(),
        }
    }

    fn add(&mut self, rule: &'static str) {
        if !self.findings.contains(&rule) {
            self.findings.push(rule);
        }
    }

    fn flag(&mut self, value: Option<String>) -> Option<String> {
        if value.is_none() {
            self.add(DYNAMIC_EXECUTION);
        }
        value
    }

    fn expand(&mut self, content: &str) -> Option<String> {
        let value = expand_static_double_quoted_string(content, &self.state.scalars);
        self.flag(value)
    }

    fn scalar(&self, reference: &str) -> Option<String> {
        self.state.scalars.get(reference).cloned()
    }

    fn record_invocation(&mut self, name: &str) {
        if name.is_empty() || self.state.invoked.contains(name) {
            return;
        }
        self.state.invoked.insert(name.to_string());
        self.state.invoked_order.push(name.to_string());
        if self.state.resolving {
            self.state.pending.push(name.to_string());
        }
    }

    fn register_deferred(&mut self, body: String, name: String, depth: usize) {
        let index = self.state.definitions.len();
        self.state
            .deferred
            .entry(name.clone())
            .or_default()
            .push(index);
        if self.state.resolving && self.state.invoked.contains(&name) {
            self.state.pending.push(name.clone());
        }
        self.state
            .definitions
            .push(Definition { body, name, depth });
    }

    fn add_nested(&mut self, payload: &str, depth: usize, execute_bare: bool) {
        if depth >= MAX_SCAN_DEPTH {
            self.add(SCAN_DEPTH_EXCEEDED);
            return;
        }
        self.scan_powershell(payload, depth + 1, execute_bare);
    }

    fn scan_powershell(&mut self, command: &str, depth: usize, execute_bare: bool) {
        let raw = normalize_smart_quotes(command);
        if js_trim(&raw).is_empty() {
            return;
        }
        let mut here_string_expressions = Vec::new();
        let normalized = normalize_here_strings(&chars(&raw), &mut here_string_expressions);
        let without_comments = strip_powershell_comments(&normalized);
        collect_static_scalar_assignments(&without_comments, &mut self.state.scalars);
        let unquoted = text(&mask_quoted_strings(&without_comments));
        self.scan_invoke_script_calls(&without_comments, &unquoted, depth);
        self.scan_static_dotnet_calls(&unquoted);
        for payload in here_string_expressions {
            self.add_nested(&payload, depth, true);
        }
        let extracted =
            extract_executable_containers(&without_comments, execute_bare, &self.state.scalars);
        for (body, name) in extracted.deferred {
            self.register_deferred(body, name, depth);
        }
        self.record_invoked_block_variables(&unquoted);
        for (body, execute_bare) in extracted.bodies {
            self.add_nested(&body, depth, execute_bare);
        }
        for statement in parse_statements(&extracted.outer) {
            self.scan_statement(&statement, depth);
        }
    }

    fn scan_invoke_script_calls(&mut self, source: &[char], unquoted: &str, depth: usize) {
        let pattern = rx!(
            r"(?i)(?:\$\{executioncontext\}|\$executioncontext)\.invokecommand\.invokescript\s*\("
        );
        let (mut byte, mut index) = (0, 0);
        for found in pattern.find_iter(unquoted) {
            index += unquoted[byte..found.end()].chars().count();
            byte = found.end();
            match leading_static_string_result(source.get(index..).unwrap_or(&[])) {
                None => self.add(DYNAMIC_EXECUTION),
                Some(payload) => self.add_nested(&payload, depth, true),
            }
        }
    }

    fn scan_static_dotnet_calls(&mut self, unquoted: &str) {
        if rx!(r"(?i)\[\s*(?:system\.)?io\.directory\s*\]\s*::\s*delete\s*\(").is_match(unquoted) {
            self.add(DOTNET_DIRECTORY_DELETE);
        }
        if rx!(r"(?i)\[\s*(?:system\.)?io\.file\s*\]\s*::\s*delete\s*\(").is_match(unquoted) {
            self.add(DOTNET_FILE_DELETE);
        }
        let activator = rx!(
            r"(?i)\[\s*(?:system\.)?activator\s*\]\s*::\s*createinstance\s*\(\s*\[([A-Za-z_][\w-]*)\]"
        );
        for captures in activator.captures_iter(unquoted) {
            self.record_invocation(&format!("__class__:{}", captures[1].to_lowercase()));
        }
    }

    fn record_invoked_block_variables(&mut self, unquoted: &str) {
        if !rx!(r"(?i)getnewclosure").is_match(unquoted) {
            return;
        }
        static CELL: OnceLock<fancy_regex::Regex> = OnceLock::new();
        let pattern = CELL.get_or_init(|| {
            let space = JS_SPACE_CLASS;
            let word = "[0-9A-Za-z_-]";
            fancy_regex::Regex::new(&format!(
                r"(?i)(\$\{{[^}}]+\}}|\$(?:[A-Za-z_]{word}*:)?[A-Za-z_]{word}*(?:\[[^\]]+\]|\.(?!getnewclosure(?![0-9A-Za-z_]))[A-Za-z_]{word}*)*)(?:\.getnewclosure{space}*\({space}*\))+\.{space}*(?:invoke|invokereturnasis|invokewithcontext){space}*\("
            ))
            .expect("pattern")
        });
        let mut names = Vec::new();
        for captures in pattern.captures_iter(unquoted) {
            let Ok(captures) = captures else {
                self.add(DYNAMIC_EXECUTION);
                break;
            };
            if let Some(name) = captures.get(1) {
                names.push(name.as_str().to_lowercase());
            }
        }
        for name in names {
            self.record_invocation(&name);
        }
    }

    fn static_pipeline_input(&mut self, upstream: Option<&Seg>) -> Option<String> {
        let tokens = upstream?;
        if tokens.len() == 0 {
            return None;
        }
        if tokens.len() == 1 {
            let value = static_token_value(tokens, 0, false, &self.state.scalars);
            return self.flag(value);
        }
        let command = command_basename(&tokens.tokens[0]);
        if (command == "write-output" || command == "echo") && tokens.len() == 2 {
            let value = static_token_value(tokens, 1, false, &self.state.scalars);
            return self.flag(value);
        }
        None
    }

    fn scan_encoded_command_flag(&mut self, tokens: &Seg, index: usize, depth: usize) {
        let token = &tokens.tokens[index];
        let inline = parameter_value(token);
        let mut encoded = if inline.is_empty() {
            tokens.get(index + 1).map(str::to_string)
        } else {
            Some(inline.to_string())
        };
        let payload_index = index + 1;
        let expand = if inline.is_empty() {
            encoded.is_some() && tokens.kind(payload_index) != Some('\'')
        } else {
            tokens.inline_kind(index) != Some('\'')
        };
        if expand {
            let fallback = encoded.clone().unwrap_or_default();
            let source = if inline.is_empty() {
                tokens
                    .source(payload_index)
                    .unwrap_or(&fallback)
                    .to_string()
            } else {
                parameter_value(tokens.source(index).unwrap_or(token)).to_string()
            };
            let content = if source.is_empty() { fallback } else { source };
            match self.expand(&content) {
                None => return,
                Some(expanded) => encoded = Some(expanded),
            }
        }
        if let Some(decoded) = encoded.as_deref().and_then(decode_utf16le_base64) {
            self.add_nested(&decoded, depth, false);
        }
    }

    fn resolve_inline_command_payload(&mut self, tokens: &Seg, index: usize) -> Option<String> {
        let token = &tokens.tokens[index];
        let inline = parameter_value(token);
        let rest = tokens.rest(index + 1);
        if tokens.inline_kind(index) == Some('\'') {
            return Some(join_with(inline, rest));
        }
        let inline_source = parameter_value(tokens.source(index).unwrap_or(token));
        let content = if inline_source.is_empty() {
            inline
        } else {
            inline_source
        };
        let expanded = self.expand(content)?;
        Some(join_with(&expanded, rest))
    }

    fn resolve_positional_command_payload(
        &mut self,
        tokens: &Seg,
        payload_index: usize,
        payload: String,
    ) -> Option<String> {
        let kind = tokens.kind(payload_index);
        if let Some(token) = tokens.get(payload_index) {
            if kind != Some('\'') {
                let source = tokens.source(payload_index).unwrap_or(token).to_string();
                let expanded = self.expand(&source)?;
                return Some(join_with(&expanded, tokens.rest(payload_index + 1)));
            }
        }
        let reference = if kind == Some('\'') {
            None
        } else {
            variable_reference(&payload)
        };
        let Some(reference) = reference else {
            return Some(payload);
        };
        let value = self.scalar(&reference);
        self.flag(value)
    }

    fn scan_command_flag(
        &mut self,
        tokens: &Seg,
        index: usize,
        depth: usize,
        upstream: Option<&Seg>,
    ) {
        let inline = parameter_value(&tokens.tokens[index]);
        let raw_payload = if inline.is_empty() {
            tokens.rest(index + 1).join(" ")
        } else {
            join_with(inline, tokens.rest(index + 1))
        };
        let pipeline_payload = if raw_payload == "-" {
            self.static_pipeline_input(upstream)
        } else {
            None
        };
        let payload = if inline.is_empty() {
            self.resolve_positional_command_payload(tokens, index + 1, raw_payload)
        } else {
            self.resolve_inline_command_payload(tokens, index)
        };
        let Some(payload) = payload else {
            return;
        };
        let pipeline_payload = pipeline_payload.filter(|value| !value.is_empty());
        if pipeline_payload.is_some() || (!payload.is_empty() && payload != "-") {
            self.add_nested(&pipeline_payload.unwrap_or(payload), depth, true);
        }
    }

    fn scan_nested_powershell(&mut self, tokens: &Seg, depth: usize, upstream: Option<&Seg>) {
        for index in 1..tokens.len() {
            let token = &tokens.tokens[index];
            if is_encoded_command_flag(token) {
                self.scan_encoded_command_flag(tokens, index, depth);
                return;
            }
            if is_command_flag(token) {
                self.scan_command_flag(tokens, index, depth, upstream);
                return;
            }
        }
    }

    fn scan_cmd_if(&mut self, words: &[String], depth: usize, wrapper_depth: usize) {
        let else_index = words
            .iter()
            .enumerate()
            .position(|(index, word)| index > 0 && word.eq_ignore_ascii_case("else"));
        let true_branch = &words[..else_index.unwrap_or(words.len())];
        let start = cmd_if_command_index(true_branch).min(true_branch.len());
        self.scan_cmd_words(&true_branch[start..], depth, wrapper_depth + 1);
        if let Some(else_index) = else_index {
            self.scan_cmd_words(&words[else_index + 1..], depth, wrapper_depth + 1);
        }
    }

    fn scan_cmd_words(&mut self, input_words: &[String], depth: usize, wrapper_depth: usize) {
        if wrapper_depth > 64 {
            self.add(SCAN_DEPTH_EXCEEDED);
            return;
        }
        let mut words: Vec<String> = input_words
            .iter()
            .filter(|word| !word.is_empty())
            .cloned()
            .collect();
        if words.is_empty() {
            return;
        }
        words[0] = strip_leading_cmd_markers(&words[0]);
        let last = words.len() - 1;
        words[last] = words[last].trim_end_matches(')').to_string();
        strip_cmd_redirections(&mut words);
        if words.is_empty() {
            return;
        }
        let first = command_basename(&strip_leading_cmd_markers(&words[0]));
        match first.as_str() {
            "if" => {
                self.scan_cmd_if(&words, depth, wrapper_depth);
                return;
            }
            "for" => {
                if let Some(index) = words
                    .iter()
                    .position(|word| word.eq_ignore_ascii_case("do"))
                {
                    self.scan_cmd_words(&words[index + 1..], depth, wrapper_depth + 1);
                }
                return;
            }
            "call" => {
                self.scan_cmd_words(&words[1..], depth, wrapper_depth + 1);
                return;
            }
            "start" => {
                let target = cmd_start_target(&words);
                self.scan_cmd_words(&target, depth, wrapper_depth + 1);
                return;
            }
            _ => {}
        }
        if POWERSHELL_COMMANDS.contains(&first.as_str()) || first == "cmd" {
            self.add_nested(&join_with(&first, &words[1..]), depth, true);
            return;
        }
        if CMD_DELETE_COMMANDS.contains(&first.as_str())
            && words[1..]
                .iter()
                .any(|word| rx!(r"(?i)^[-/]s$").is_match(word))
        {
            self.add(CMD_RECURSIVE_DELETE);
        }
    }

    fn scan_cmd(&mut self, tokens: &Seg, depth: usize) {
        let Some(flag_index) =
            (1..tokens.len()).find(|&index| rx!(r"(?i)^/[ck]$").is_match(&tokens.tokens[index]))
        else {
            return;
        };
        let payload = tokens.tokens[flag_index + 1..]
            .iter()
            .filter(|token| token.as_str() != "--%")
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        for segment in split_cmd_segments(&payload) {
            let words: Vec<String> = rx!(r"\s+")
                .split(js_trim(&segment))
                .map(str::to_string)
                .collect();
            self.scan_cmd_words(&words, depth, 0);
        }
    }

    fn scan_delete_segment(&mut self, tokens: &Seg, quoted: &[bool]) -> bool {
        if tokens.len() == 0
            || !DELETE_COMMANDS.contains(&command_basename(&tokens.tokens[0]).as_str())
        {
            return false;
        }
        let uses_literal_path = (1..tokens.len()).any(|index| {
            !quoted_at(quoted, index) && is_parameter_prefix(&tokens.tokens[index], "literalpath")
        });
        for index in 1..tokens.len() {
            let token = &tokens.tokens[index];
            let unquoted = !quoted_at(quoted, index);
            if unquoted && token.starts_with('@') {
                self.add(REMOVE_SPLAT);
                continue;
            }
            if unquoted && is_enabled_switch(token, "recurse") {
                self.add(REMOVE_RECURSE);
                continue;
            }
            if unquoted && is_enabled_switch(token, "force") {
                self.add(REMOVE_FORCE);
                continue;
            }
            if !uses_literal_path && !token.starts_with('-') && token.contains(['*', '?']) {
                self.add(REMOVE_WILDCARD);
            }
        }
        true
    }

    fn scan_start_process(&mut self, tokens: &Seg, depth: usize) {
        let command = command_basename(&tokens.tokens[0]);
        if !START_PROCESS_COMMANDS.contains(&command.as_str()) {
            return;
        }
        let quoted = tokens.quoted_all();
        let splatted = (1..tokens.len()).any(|index| {
            !quoted_at(&quoted, index)
                && rx!(r"(?i)^@(?:(?:global|script|local|private):)?[A-Za-z_][\w-]*$")
                    .is_match(&tokens.tokens[index])
        });
        if splatted {
            self.add(DYNAMIC_EXECUTION);
            return;
        }
        let (executable, argument_parts) = start_process_target(tokens, &quoted);
        let executable = executable.unwrap_or_default();
        let nested = command_basename(&executable);
        if !POWERSHELL_COMMANDS.contains(&nested.as_str()) && nested != "cmd" {
            return;
        }
        let mut argument_list = argument_parts
            .map(|parts| normalize_argument_list(&parts))
            .unwrap_or_default();
        if let Some(reference) = variable_reference(&argument_list) {
            match self.scalar(&reference) {
                None => {
                    self.add(DYNAMIC_EXECUTION);
                    return;
                }
                Some(value) => argument_list = value,
            }
        }
        if !argument_list.is_empty() {
            self.add_nested(&format!("{executable} {argument_list}"), depth, true);
        }
    }

    fn mark_powershell_elevation(&mut self, tokens: &Seg) {
        if self.elevated != Some(false) || tokens.len() == 0 {
            return;
        }
        let command = command_basename(&tokens.tokens[0]);
        if [
            "set-acl", "icacls", "takeown", "runas", "sudo", "chmod", "chown",
        ]
        .contains(&command.as_str())
        {
            self.elevated = Some(true);
            return;
        }
        if !START_PROCESS_COMMANDS.contains(&command.as_str()) {
            return;
        }
        for index in 1..tokens.len() {
            let token = &tokens.tokens[index];
            if !is_parameter_prefix(token, "verb") {
                continue;
            }
            let inline = parameter_value(token);
            let value = if inline.is_empty() {
                tokens.get(index + 1).unwrap_or("")
            } else {
                inline
            };
            if value.eq_ignore_ascii_case("runas") {
                self.elevated = Some(true);
            }
            return;
        }
    }

    fn scan_script_block_consumer(&mut self, tokens: &Seg, quoted: &[bool]) {
        let command = command_basename(&tokens.tokens[0]);
        if !SCRIPT_BLOCK_CONSUMERS.contains(&command.as_str()) {
            return;
        }
        for token in tokens.rest(1) {
            if let Some(reference) = variable_reference(token) {
                if self.state.deferred.contains_key(&reference) {
                    self.record_invocation(&reference);
                }
            }
        }
        if tokens.len() == 2 {
            if let Some(reference) = variable_reference(&tokens.tokens[1]) {
                self.record_invocation(&reference);
                if !self.state.deferred.contains_key(&reference) {
                    self.add(DYNAMIC_EXECUTION);
                }
                return;
            }
        }
        for index in 1..tokens.len() {
            if quoted_at(quoted, index) {
                continue;
            }
            let token = &tokens.tokens[index];
            if !SCRIPT_BLOCK_PARAMETERS
                .iter()
                .any(|name| is_parameter_prefix(token, name))
            {
                continue;
            }
            let inline = parameter_value(token);
            let value = if inline.is_empty() {
                tokens.get(index + 1).unwrap_or("")
            } else {
                inline
            };
            let Some(reference) = variable_reference(value) else {
                continue;
            };
            self.record_invocation(&reference);
            if !self.state.deferred.contains_key(&reference) {
                self.add(DYNAMIC_EXECUTION);
            }
        }
    }

    fn scan_alias_invocation(
        &mut self,
        command: &str,
        tokens: &Seg,
        quoted: &[bool],
        depth: usize,
    ) {
        if let Some(target) = self.state.aliases.get(command).cloned() {
            self.add_nested(&join_with(&target, tokens.rest(1)), depth, true);
        }
        if ["set-alias", "new-alias", "sal", "nal"].contains(&command) {
            for (name, value) in static_alias_definitions(tokens, quoted, &self.state.scalars) {
                self.state.aliases.insert(name, value);
            }
        }
    }

    fn record_new_object_class(&mut self, tokens: &Seg, quoted: &[bool]) {
        let mut class_name = new_object_class_name(tokens, quoted);
        if let Some(reference) = class_name.as_deref().and_then(variable_reference) {
            class_name = self.scalar(&reference);
            if class_name.is_none() {
                self.add(DYNAMIC_EXECUTION);
            }
        }
        if let Some(class_name) = class_name.filter(|name| is_identifier(name)) {
            self.record_invocation(&format!("__class__:{}", class_name.to_lowercase()));
        }
    }

    fn record_class_invocations(&mut self, command: &str, tokens: &Seg, quoted: &[bool]) {
        if let Some(captures) = rx!(r"(?i)^\[([a-z_][\w-]*)\]::").captures(command) {
            self.record_invocation(&format!("__class__:{}", captures[1].to_lowercase()));
        }
        if command == "new-object" {
            self.record_new_object_class(tokens, quoted);
        }
        let invoked = rx!(
            r"(?i)^((?:\$\{[^}]+\}|\$(?:[a-z_][\w-]*:)?[a-z_][\w-]*(?:\[[^\]]+\]|\.[a-z_][\w-]*)*))(?:\.getnewclosure\(\))*\.(?:invoke|invokereturnasis|invokewithcontext)(?:\(|$)"
        );
        if let Some(captures) = invoked.captures(command) {
            self.record_invocation(&captures[1].to_lowercase());
        }
        if command == "." {
            if let Some(target) = tokens.get(1) {
                self.record_invocation(&command_basename(target));
            }
        }
    }

    fn scan_call_operator_reference(&mut self, tokens: &Seg, upstream: Option<&Seg>, depth: usize) {
        let Some(reference) = variable_reference(&tokens.tokens[0]) else {
            return;
        };
        if self.state.deferred.contains_key(&reference) {
            return;
        }
        let Some(value) = self.scalar(&reference) else {
            self.add(DYNAMIC_EXECUTION);
            return;
        };
        if POWERSHELL_COMMANDS.contains(&command_basename(&value).as_str()) {
            let mut nested = vec![value];
            nested.extend_from_slice(tokens.rest(1));
            self.scan_nested_powershell(&Seg::plain(nested), depth, upstream);
        } else {
            self.add_nested(&join_with(&value, tokens.rest(1)), depth, true);
        }
    }

    fn scan_invoke_expression(&mut self, tokens: &Seg, depth: usize) {
        let mut payload = tokens.rest(1).join(" ");
        if let Some(reference) = variable_reference(&payload) {
            match self.scalar(&reference) {
                None => {
                    self.add(DYNAMIC_EXECUTION);
                    return;
                }
                Some(value) => payload = value,
            }
        }
        if !payload.is_empty() {
            self.add_nested(&payload, depth, true);
        }
    }

    fn scan_command_family(
        &mut self,
        command: &str,
        tokens: &Seg,
        upstream: Option<&Seg>,
        depth: usize,
    ) {
        if POWERSHELL_COMMANDS.contains(&command) {
            self.scan_nested_powershell(tokens, depth, upstream);
        } else if command == "cmd" {
            self.scan_cmd(tokens, depth);
        } else if command == "invoke-expression" || command == "iex" {
            self.scan_invoke_expression(tokens, depth);
        } else if let Some((_, rule)) = DIRECT_COMMAND_FINDINGS
            .iter()
            .find(|(name, _)| *name == command)
        {
            self.add(rule);
        }
    }

    fn scan_statement_segment(
        &mut self,
        statement: &[Seg],
        index: usize,
        depth: usize,
    ) -> Option<(bool, bool)> {
        let segment = &statement[index];
        let executable = executable_segment(segment);
        let tokens = &executable.tokens;
        if tokens.len() == 0 || (executable.first_quoted && !segment.call_op) {
            return None;
        }
        let upstream = index
            .checked_sub(1)
            .and_then(|previous| statement.get(previous));
        let command = command_basename(&tokens.tokens[0]);
        self.record_invocation(&command);
        self.scan_alias_invocation(&command, tokens, &executable.quoted, depth);
        self.record_class_invocations(&command, tokens, &executable.quoted);
        self.mark_powershell_elevation(tokens);
        self.scan_start_process(tokens, depth);
        self.scan_script_block_consumer(tokens, &executable.quoted);
        if tokens
            .tokens
            .iter()
            .any(|token| command_basename(token) == DYNAMIC_EXECUTION_MARKER)
        {
            self.add(DYNAMIC_EXECUTION);
        }
        if segment.call_op {
            self.scan_call_operator_reference(tokens, upstream, depth);
        }
        self.scan_command_family(&command, tokens, upstream, depth);
        let deletes = self.scan_delete_segment(tokens, &executable.quoted);
        let recurses = tokens.tokens.iter().enumerate().any(|(i, token)| {
            !quoted_at(&executable.quoted, i) && is_enabled_switch(token, "recurse")
        });
        Some((deletes, recurses))
    }

    fn scan_statement(&mut self, statement: &[Seg], depth: usize) {
        let mut delete_segments = HashSet::new();
        let mut recurse_segments = Vec::new();
        for index in 0..statement.len() {
            let Some((deletes, recurses)) = self.scan_statement_segment(statement, index, depth)
            else {
                continue;
            };
            if deletes {
                delete_segments.insert(index);
            }
            if recurses {
                recurse_segments.push(index);
            }
        }
        let upstream_recurse = recurse_segments
            .iter()
            .any(|index| !delete_segments.contains(index));
        if statement.len() > 1 && !delete_segments.is_empty() && upstream_recurse {
            self.add(PIPELINE_RECURSE);
        }
    }

    fn resolve_deferred_functions(&mut self) {
        let invoked = self.state.invoked_order.clone();
        self.state.pending.extend(invoked);
        self.state.resolving = true;
        let mut cursor = 0;
        while cursor < self.state.pending.len() {
            let name = self.state.pending[cursor].clone();
            cursor += 1;
            if !self.state.deferred.contains_key(&name) {
                continue;
            }
            let mut position = 0;
            while let Some(&index) = self
                .state
                .deferred
                .get(&name)
                .and_then(|list| list.get(position))
            {
                position += 1;
                if !self.state.scanned.insert(index) {
                    continue;
                }
                let definition = &self.state.definitions[index];
                let body = definition.body.clone();
                let depth = definition.depth;
                let execute_bare = definition.name.starts_with("__class__:");
                self.add_nested(&body, depth, execute_bare);
            }
        }
        self.state.resolving = false;
    }

    fn run(&mut self, command: &str) {
        self.scan_powershell(command, 0, false);
        self.resolve_deferred_functions();
    }
}

pub fn classify_powershell_destructive_command(command: &str) -> Vec<String> {
    if js_trim(command).is_empty() {
        return Vec::new();
    }
    let mut scanner = Scanner::new(None);
    scanner.run(command);
    scanner.findings.into_iter().map(str::to_string).collect()
}

pub fn is_elevated_powershell_command(command: &str) -> bool {
    if js_trim(command).is_empty() {
        return false;
    }
    let mut scanner = Scanner::new(Some(false));
    scanner.run(command);
    scanner.elevated == Some(true)
}
