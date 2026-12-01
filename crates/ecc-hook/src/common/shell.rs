use std::collections::HashSet;

use crate::common::js::{is_js_space, js_trim};
use crate::common::shell_scan::{at, slice};

pub(crate) const DQ_ESCAPABLE: &str = "$`\"\\\n";
const ANSI_C_QUOTE: char = '$';

fn push_trimmed(segments: &mut Vec<String>, current: &str) {
    let trimmed = js_trim(current);
    if !trimmed.is_empty() {
        segments.push(trimmed.to_string());
    }
}

fn ansi_c_quoted_end(s: &[char], i: usize) -> Option<usize> {
    if at(s, i) != Some('$') || at(s, i + 1) != Some('\'') {
        return None;
    }
    let mut j = i + 2;
    while j < s.len() {
        match s[j] {
            '\\' if j + 1 < s.len() => j += 2,
            '\\' => return None,
            '\'' => return Some(j + 1),
            _ => j += 1,
        }
    }
    None
}

fn hex_run(s: &[char], start: usize, max: usize) -> usize {
    s[start.min(s.len())..]
        .iter()
        .take(max)
        .take_while(|c| c.is_ascii_hexdigit())
        .count()
}

fn push(bytes: &mut Vec<u8>, text: &str) {
    bytes.extend_from_slice(text.as_bytes());
}

pub fn decode_ansi_c(text: &[char]) -> Option<String> {
    let n = text.len();
    let mut bytes: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < n {
        if text[i] != '\\' {
            let start = i;
            while i < n && text[i] != '\\' {
                i += 1;
            }
            push(&mut bytes, &slice(text, start, i));
            continue;
        }
        let Some(code) = at(text, i + 1) else {
            bytes.push(b'\\');
            i += 1;
            continue;
        };
        if code == 'x' {
            let len = hex_run(text, i + 2, 2);
            if len > 0 {
                let digits = slice(text, i + 2, i + 2 + len);
                bytes.push(u8::from_str_radix(&digits, 16).unwrap_or(0));
                i += 2 + len;
                continue;
            }
        }
        if ('0'..='7').contains(&code) {
            let len = text[i + 1..]
                .iter()
                .take(3)
                .take_while(|c| ('0'..='7').contains(*c))
                .count();
            let digits = slice(text, i + 1, i + 1 + len);
            bytes.push((u32::from_str_radix(&digits, 8).unwrap_or(0) & 0xff) as u8);
            i += 1 + len;
            continue;
        }
        if code == 'u' || code == 'U' {
            let len = hex_run(text, i + 2, if code == 'u' { 4 } else { 8 });
            if len > 0 {
                let digits = slice(text, i + 2, i + 2 + len);
                let value = u64::from_str_radix(&digits, 16).unwrap_or(u64::MAX);
                if value <= 0x10ffff {
                    let ch = char::from_u32(value as u32).unwrap_or('\u{fffd}');
                    push(&mut bytes, ch.encode_utf8(&mut [0; 4]));
                } else {
                    push(&mut bytes, &slice(text, i, i + 2 + len));
                }
                i += 2 + len;
                continue;
            }
        }
        if code == 'c' {
            if let Some(next) = at(text, i + 2) {
                let ch = char::from_u32(next as u32 & 0x1f).unwrap_or('\0');
                push(&mut bytes, ch.encode_utf8(&mut [0; 4]));
                i += 3;
                continue;
            }
        }
        let decoded = match code {
            'a' => "\x07".to_string(),
            'b' => "\x08".to_string(),
            'e' | 'E' => "\x1b".to_string(),
            'f' => "\x0c".to_string(),
            'n' => "\n".to_string(),
            'r' => "\r".to_string(),
            't' => "\t".to_string(),
            'v' => "\x0b".to_string(),
            '\\' | '\'' | '"' | '?' => code.to_string(),
            _ => format!("\\{code}"),
        };
        push(&mut bytes, &decoded);
        i += 2;
    }
    String::from_utf8(bytes).ok()
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShellWord {
    pub word: Option<String>,
    pub quoted: bool,
    pub end: usize,
}

pub fn read_word(s: &[char], start: usize) -> Option<ShellWord> {
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut quoted = false;
    let mut utf8 = true;
    let mut i = start;
    while i < s.len() {
        let ch = s[i];
        if quote.is_none() && ch == '$' && at(s, i + 1) == Some('$') {
            word.push_str("$$");
            i += 2;
            continue;
        }
        let ansi_c = if quote.is_none() && ch == '$' {
            ansi_c_quoted_end(s, i)
        } else {
            None
        };
        if let Some(q) = quote {
            if q == '"' && ch == '\\' && i + 1 < s.len() && DQ_ESCAPABLE.contains(s[i + 1]) {
                i += 1;
                if s[i] != '\n' {
                    word.push(s[i]);
                }
            } else if ch == q {
                quote = None;
            } else {
                word.push(ch);
            }
        } else if let Some(end) = ansi_c {
            match decode_ansi_c(&s[i + 2..end - 1]) {
                None => utf8 = false,
                Some(decoded) => word.push_str(decoded.split('\0').next().unwrap_or("")),
            }
            quoted = true;
            i = end - 1;
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
            quoted = true;
        } else if ch == '\\' && i + 1 < s.len() {
            i += 1;
            if s[i] != '\n' {
                word.push(s[i]);
                quoted = true;
            }
        } else if " \t\n|&;()<>".contains(ch) {
            break;
        } else if !(ch == '$' && at(s, i + 1) == Some('"')) {
            word.push(ch);
        }
        i += 1;
    }
    if quote.is_some() {
        return None;
    }
    Some(ShellWord {
        word: utf8.then_some(word),
        quoted,
        end: i,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Heredoc {
    pub end: usize,
    pub delimiter: Option<String>,
    pub strip_tabs: bool,
    pub expands: bool,
}

pub fn heredoc_at(s: &[char], index: usize) -> Option<Heredoc> {
    if (index > 0 && s[index - 1] == '<') || at(s, index + 2) == Some('<') {
        return None;
    }
    let mut i = index + 2;
    let strip_tabs = at(s, i) == Some('-');
    if strip_tabs {
        i += 1;
    }
    while matches!(at(s, i), Some(' ' | '\t')) {
        i += 1;
    }
    let word = read_word(s, i)?;
    if word.word.as_deref().is_none_or(str::is_empty) && !word.quoted {
        return None;
    }
    Some(Heredoc {
        end: word.end,
        delimiter: word.word,
        strip_tabs,
        expands: !word.quoted,
    })
}

pub fn end_of_parens(s: &[char], index: usize) -> Option<usize> {
    let mut depth = 0i64;
    let mut quote: Option<char> = None;
    let mut i = index;
    while i < s.len() {
        let ch = s[i];
        if ch == '\\' && quote != Some('\'') {
            i += 1;
        } else if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

fn end_of_arithmetic(s: &[char], index: usize) -> Option<usize> {
    end_of_parens(s, index).filter(|&end| end >= 2 && at(s, end - 2) == Some(')'))
}

fn heredoc_command_substitutions(body: &[char]) -> Vec<String> {
    let mut commands = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let backquoted = body[i] == '`';
        if body[i] == '\\' {
            i += 2;
        } else if backquoted || (body[i] == '$' && at(body, i + 1) == Some('(')) {
            let end = if backquoted {
                body[i + 1..]
                    .iter()
                    .position(|&c| c == '`')
                    .map(|p| i + p + 2)
            } else {
                end_of_parens(body, i + 1)
            };
            let Some(end) = end else { break };
            commands.push(slice(body, if backquoted { i + 1 } else { i + 2 }, end - 1));
            i = end;
        } else {
            i += 1;
        }
    }
    commands
}

pub fn is_escaped(s: &[char], index: usize) -> bool {
    s[..index.min(s.len())]
        .iter()
        .rev()
        .take_while(|&&c| c == '\\')
        .count()
        % 2
        == 1
}

pub fn starts_word(s: &[char], index: usize, current_empty: bool) -> bool {
    if current_empty {
        return true;
    }
    let mut before = index as isize - 1;
    while before >= 1
        && s[before as usize] == '\n'
        && s[before as usize - 1] == '\\'
        && !is_escaped(s, before as usize - 1)
    {
        before -= 2;
    }
    before < 0 || {
        let b = before as usize;
        " \t\n;&|(".contains(s[b]) && !is_escaped(s, b)
    }
}

fn literal_span_end(s: &[char], index: usize, at_word_start: bool) -> Option<usize> {
    if s[index] == '#' && at_word_start {
        return Some(
            s[index..]
                .iter()
                .position(|&c| c == '\n')
                .map_or(s.len(), |p| index + p),
        );
    }
    if s[index] == '(' && at(s, index + 1) == Some('(') {
        end_of_arithmetic(s, index)
    } else {
        None
    }
}

pub fn ends_in_escape(text: &[char]) -> bool {
    text.iter().rev().take_while(|&&c| c == '\\').count() % 2 == 1
}

fn read_heredoc_bodies(s: &[char], start: usize, heredocs: &[Heredoc]) -> (usize, Vec<String>) {
    let n = s.len();
    let mut end = start;
    let mut substitutions = Vec::new();
    for heredoc in heredocs {
        let body_start = end;
        let mut body_end = n;
        while end < n {
            let line_start = end;
            let mut line: Vec<char> = Vec::new();
            loop {
                let newline = s[end..].iter().position(|&c| c == '\n').map(|p| end + p);
                let line_end = newline.unwrap_or(n);
                let part = &s[end..line_end];
                end = line_end + 1;
                if !heredoc.expands || newline.is_none() || !ends_in_escape(part) {
                    line.extend_from_slice(part);
                    break;
                }
                line.extend_from_slice(&part[..part.len() - 1]);
            }
            let skip = if heredoc.strip_tabs {
                line.iter().take_while(|&&c| c == '\t').count()
            } else {
                0
            };
            let text: String = line[skip..].iter().collect();
            if heredoc.delimiter.as_deref() == Some(text.as_str()) {
                body_end = line_start;
                break;
            }
        }
        if heredoc.expands {
            substitutions.extend(heredoc_command_substitutions(
                &s[body_start.min(body_end)..body_end],
            ));
        }
    }
    (end.min(n), substitutions)
}

fn end_line(
    s: &[char],
    index: usize,
    current: &str,
    heredocs: &[Heredoc],
    segments: &mut Vec<String>,
) -> usize {
    push_trimmed(segments, current);
    let (end, substitutions) = read_heredoc_bodies(s, index + 1, heredocs);
    for substitution in substitutions {
        segments.extend(split_shell_segments(&substitution));
    }
    end
}

pub fn split_shell_segments(input: &str) -> Vec<String> {
    let s: Vec<char> = input.chars().collect();
    split_chars(&s)
}

pub fn split_chars(s: &[char]) -> Vec<String> {
    let n = s.len();
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut heredocs: Vec<Heredoc> = Vec::new();
    let mut i = 0;
    while i < n {
        let ch = s[i];
        if let Some(q) = quote {
            if ch == '\\'
                && i + 1 < n
                && (q == ANSI_C_QUOTE || (q == '"' && DQ_ESCAPABLE.contains(s[i + 1])))
            {
                current.push(ch);
                current.push(s[i + 1]);
                i += 2;
                continue;
            }
            if ch == (if q == ANSI_C_QUOTE { '\'' } else { q }) {
                quote = None;
            }
            current.push(ch);
            i += 1;
            continue;
        }
        if ch == '\\' && i + 1 < n {
            current.push(ch);
            current.push(s[i + 1]);
            i += 2;
            continue;
        }
        let next = at(s, i + 1);
        if ch == '$' && next == Some('$') {
            current.push_str("$$");
            i += 2;
            continue;
        }
        if ch == '$' && next == Some('\'') {
            quote = Some(ANSI_C_QUOTE);
            current.push_str("$'");
            i += 2;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            current.push(ch);
            i += 1;
            continue;
        }
        let prev = if i > 0 { Some(s[i - 1]) } else { None };
        let at_word_start = ch == '#' && starts_word(s, i, current.is_empty());
        if let Some(end) = literal_span_end(s, i, at_word_start) {
            current.extend(&s[i..end]);
            i = end;
            continue;
        }
        if ch == '<' && next == Some('<') {
            if let Some(heredoc) = heredoc_at(s, i) {
                current.extend(&s[i..heredoc.end]);
                i = heredoc.end;
                heredocs.push(heredoc);
                continue;
            }
        }
        if ch == '\n' {
            i = end_line(s, i, &current, &heredocs, &mut segments);
            heredocs.clear();
            current.clear();
            continue;
        }
        if (ch == '&' && next == Some('&')) || (ch == '|' && next == Some('|')) {
            push_trimmed(&mut segments, &current);
            current.clear();
            i += 2;
            continue;
        }
        if ch == ';' {
            push_trimmed(&mut segments, &current);
            current.clear();
            i += 1;
            continue;
        }
        if ch == '&' {
            if next == Some('>') || prev == Some('>') {
                current.push(ch);
            } else {
                push_trimmed(&mut segments, &current);
                current.clear();
            }
            i += 1;
            continue;
        }
        current.push(ch);
        i += 1;
    }
    push_trimmed(&mut segments, &current);
    segments
}

fn read_backtick_substitution(s: &[char], start: usize) -> (String, usize) {
    let mut body = String::new();
    let mut end = start + 1;
    while end < s.len() {
        let inner = s[end];
        if inner == '\\' {
            body.push('\\');
            match at(s, end + 1) {
                Some(escaped) => {
                    body.push(escaped);
                    end += 2;
                }
                None => end += 1,
            }
            continue;
        }
        if inner == '`' {
            break;
        }
        body.push(inner);
        end += 1;
    }
    (body, end)
}

fn read_dollar_substitution(s: &[char], start: usize) -> (String, usize) {
    let mut body = String::new();
    let mut depth = 1;
    let mut in_single = false;
    let mut in_double = false;
    let mut end = start + 2;
    while end < s.len() && depth > 0 {
        let inner = s[end];
        if inner == '\\' && !in_single {
            body.push('\\');
            match at(s, end + 1) {
                Some(escaped) => {
                    body.push(escaped);
                    end += 2;
                }
                None => end += 1,
            }
            continue;
        }
        if inner == '\'' && !in_double {
            in_single = !in_single;
        } else if inner == '"' && !in_single {
            in_double = !in_double;
        } else if !in_single && !in_double && inner == '(' {
            depth += 1;
        } else if !in_single && !in_double && inner == ')' {
            depth -= 1;
        }
        if depth > 0 {
            body.push(inner);
            end += 1;
        }
    }
    (body, end)
}

fn command_substitutions(input: &str, literal_outer_quotes: bool) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let s = chars.as_slice();
    let mut out = Vec::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < s.len() {
        let ch = s[i];
        if ch == '\\' && !in_single {
            i += 2;
            continue;
        }
        if !literal_outer_quotes && ch == '\'' && !in_double {
            in_single = !in_single;
            i += 1;
            continue;
        }
        if !literal_outer_quotes && ch == '"' && !in_single {
            in_double = !in_double;
            i += 1;
            continue;
        }
        if in_single {
            i += 1;
            continue;
        }
        let substitution = if ch == '$' && at(s, i + 1) == Some('(') {
            Some(read_dollar_substitution(s, i))
        } else if ch == '`' {
            Some(read_backtick_substitution(s, i))
        } else {
            None
        };
        let Some((body, end)) = substitution else {
            i += 1;
            continue;
        };
        i = end + 1;
        if !js_trim(&body).is_empty() {
            out.push(body);
        }
    }
    out
}

pub fn outer_command_substitutions(input: &str) -> Vec<String> {
    command_substitutions(input, false)
}

pub fn literal_command_substitutions(input: &str) -> Vec<String> {
    command_substitutions(input, true)
}

pub fn expansion_budget(input: &str) -> usize {
    8 * input.len() + 65_536
}

pub fn expand_bodies(raw: &str, extractors: &[fn(&str) -> Vec<String>]) -> Option<Vec<String>> {
    let mut budget = expansion_budget(raw);
    let mut seen: HashSet<String> = HashSet::from([raw.to_string()]);
    let mut bodies = vec![raw.to_string()];
    let mut next = 0;
    while next < bodies.len() {
        budget = budget.checked_sub(bodies[next].len())?;
        for extract in extractors {
            for body in extract(&bodies[next]) {
                if seen.insert(body.clone()) {
                    bodies.push(body);
                }
            }
        }
        next += 1;
    }
    Some(bodies)
}

#[derive(Debug, Clone, Copy, Default)]
struct Quotes {
    in_single: bool,
    in_double: bool,
    ansi_c: bool,
}

impl Quotes {
    fn escapes_active(self) -> bool {
        !self.in_single || self.ansi_c
    }

    fn quoted(self) -> bool {
        self.in_single || self.in_double
    }
}

fn paren_delta(ch: char) -> i64 {
    match ch {
        '(' => 1,
        ')' => -1,
        _ => 0,
    }
}

fn opens_ansi_c(s: &[char], i: usize) -> bool {
    if i == 0 || s[i - 1] != '$' {
        return false;
    }
    let backslashes = s[..i - 1].iter().rev().take_while(|&&c| c == '\\').count();
    backslashes % 2 == 0
}

fn toggle_quote(s: &[char], i: usize, quotes: Quotes) -> Option<Quotes> {
    match s[i] {
        '\'' if !quotes.in_double => {
            let in_single = !quotes.in_single;
            Some(Quotes {
                in_single,
                ansi_c: in_single && opens_ansi_c(s, i),
                ..quotes
            })
        }
        '"' if !quotes.in_single => Some(Quotes {
            in_double: !quotes.in_double,
            ..quotes
        }),
        _ => None,
    }
}

fn find_paren_span_end(s: &[char], start: usize) -> usize {
    let mut quotes = Quotes::default();
    let mut depth = 1;
    let mut i = start;
    while i < s.len() && depth > 0 {
        if s[i] == '\\' && quotes.escapes_active() {
            i += 2;
            continue;
        }
        if let Some(toggled) = toggle_quote(s, i, quotes) {
            quotes = toggled;
        } else if !quotes.quoted() {
            depth += paren_delta(s[i]);
        }
        i += 1;
    }
    i
}

fn find_backtick_end(s: &[char], start: usize) -> usize {
    let mut i = start;
    while i < s.len() && s[i] != '`' {
        if s[i] == '\\' && i + 1 < s.len() {
            i += 2;
            continue;
        }
        i += 1;
    }
    i
}

fn skip_outer_span(s: &[char], i: usize, quotes: Quotes) -> (Option<usize>, Quotes) {
    let ch = s[i];
    if ch == '\\' && quotes.escapes_active() {
        return (Some(i + 1), quotes);
    }
    if let Some(toggled) = toggle_quote(s, i, quotes) {
        return (Some(i), toggled);
    }
    if quotes.quoted() {
        return (Some(i), quotes);
    }
    if ch == '$' && at(s, i + 1) == Some('(') {
        return (Some(find_paren_span_end(s, i + 2) - 1), quotes);
    }
    if ch == '`' {
        return (Some(find_backtick_end(s, i + 1)), quotes);
    }
    (None, quotes)
}

fn read_subshell_body(s: &[char], start: usize) -> (String, usize) {
    let mut quotes = Quotes::default();
    let mut depth = 1;
    let mut body = String::new();
    let mut i = start;
    while i < s.len() && depth > 0 {
        let inner = s[i];
        if inner == '\\' && quotes.escapes_active() {
            body.push_str(&slice(s, i, i + 2));
            i = (i + 2).min(s.len());
            continue;
        }
        if let Some(toggled) = toggle_quote(s, i, quotes) {
            quotes = toggled;
        } else if !quotes.quoted() {
            depth += paren_delta(inner);
            if depth == 0 {
                break;
            }
        }
        body.push(inner);
        i += 1;
    }
    (body, i)
}

fn extract_subshell_chars(s: &[char]) -> Vec<String> {
    let mut groups = Vec::new();
    let mut quotes = Quotes::default();
    let mut i = 0;
    while i < s.len() {
        let (skipped, next_quotes) = skip_outer_span(s, i, quotes);
        quotes = next_quotes;
        if let Some(skipped) = skipped {
            i = skipped + 1;
            continue;
        }
        if s[i] != '(' {
            i += 1;
            continue;
        }
        let (body, end) = read_subshell_body(s, i + 1);
        i = end + 1;
        if !js_trim(&body).is_empty() {
            let inner: Vec<char> = body.chars().collect();
            groups.push(body);
            groups.extend(extract_subshell_chars(&inner));
        }
    }
    groups
}

pub fn extract_subshell_groups(input: &str) -> Vec<String> {
    let s: Vec<char> = input.chars().collect();
    extract_subshell_chars(&s)
}

fn find_nested_span_end(s: &[char], i: usize) -> Option<usize> {
    match s[i] {
        '$' if at(s, i + 1) == Some('(') => Some(find_paren_span_end(s, i + 2)),
        '`' => Some((find_backtick_end(s, i + 1) + 1).min(s.len())),
        '(' => Some(find_paren_span_end(s, i + 1)),
        _ => None,
    }
}

fn is_group_boundary(ch: char) -> bool {
    is_js_space(ch) || ";|&(".contains(ch)
}

fn opens_brace_group(s: &[char], i: usize) -> bool {
    if s[i] != '{' || !at(s, i + 1).is_some_and(is_js_space) {
        return false;
    }
    i == 0 || is_group_boundary(s[i - 1])
}

fn read_brace_body(s: &[char], start: usize) -> (String, usize) {
    let mut quotes = Quotes::default();
    let mut depth = 1;
    let mut body = String::new();
    let mut i = start;
    while i < s.len() && depth > 0 {
        let inner = s[i];
        let prev = s[i - 1];
        if inner == '\\' && quotes.escapes_active() {
            body.push_str(&slice(s, i, i + 2));
            i = (i + 2).min(s.len());
            continue;
        }
        let toggled = toggle_quote(s, i, quotes);
        if let Some(t) = toggled {
            quotes = t;
        }
        if toggled.is_some() || quotes.quoted() {
            body.push(inner);
            i += 1;
            continue;
        }
        if let Some(span_end) = find_nested_span_end(s, i) {
            body.push_str(&slice(s, i, span_end));
            i = span_end;
            continue;
        }
        if inner == '{' && at(s, i + 1).is_some_and(is_js_space) {
            if is_group_boundary(prev) {
                depth += 1;
            }
        } else if inner == '}' && (prev == ';' || is_js_space(prev)) {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        body.push(inner);
        i += 1;
    }
    (body, i)
}

fn extract_brace_chars(s: &[char]) -> Vec<String> {
    let mut groups = Vec::new();
    let mut quotes = Quotes::default();
    let mut i = 0;
    while i < s.len() {
        let (skipped, next_quotes) = skip_outer_span(s, i, quotes);
        quotes = next_quotes;
        if let Some(skipped) = skipped {
            i = skipped + 1;
            continue;
        }
        if s[i] == '(' {
            i = find_paren_span_end(s, i + 1);
            continue;
        }
        if !opens_brace_group(s, i) {
            i += 1;
            continue;
        }
        let (body, end) = read_brace_body(s, i + 1);
        i = end + 1;
        if !js_trim(&body).is_empty() {
            let inner: Vec<char> = body.chars().collect();
            groups.push(body);
            groups.extend(extract_brace_chars(&inner));
        }
    }
    groups
}

pub fn extract_brace_groups(input: &str) -> Vec<String> {
    let s: Vec<char> = input.chars().collect();
    extract_brace_chars(&s)
}
