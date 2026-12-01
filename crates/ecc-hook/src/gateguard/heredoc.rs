use std::sync::OnceLock;

use regex::Regex;

use crate::common::js::{is_js_space, js_trim, JS_SPACE_CLASS};
use crate::common::project::regex;
use crate::common::shell::{ends_in_escape, extract_command_substitutions};
use crate::common::shell_scan::is_identifier;

fn passive_sink() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    regex(
        &CELL,
        &format!(
            r"^(?:(?:command|builtin|env){JS_SPACE_CLASS}+)?(?:(?:\./|/(?:[A-Za-z0-9_.+-]+/)*)?(?:cat|tee))(?:{JS_SPACE_CLASS}|[<>])"
        ),
    )
}

fn is_proven_passive_heredoc_line(line: &str) -> bool {
    let trimmed = js_trim(line);
    !trimmed.contains([';', '&', '|', '(', ')', '`']) && passive_sink().is_match(trimmed)
}

#[derive(Debug, Clone, PartialEq)]
struct Heredoc {
    delimiter: String,
    quoted: bool,
    strip_tabs: bool,
}

fn parse_heredoc_delimiter(line: &[char], operator_index: usize) -> Option<(Heredoc, usize)> {
    let mut end = operator_index + 2;
    let strip_tabs = line.get(end) == Some(&'-');
    if strip_tabs {
        end += 1;
    }
    while end < line.len() && matches!(line[end], ' ' | '\t') {
        end += 1;
    }
    let quote = line.get(end).copied().filter(|c| *c == '"' || *c == '\'');
    let delimiter: Vec<char> = match quote {
        Some(q) => {
            let closing = end + 1 + line.get(end + 1..)?.iter().position(|c| *c == q)?;
            let delimiter = line[end + 1..closing].to_vec();
            end = closing;
            delimiter
        }
        None => {
            let rest = &line[end..];
            let len = rest
                .iter()
                .enumerate()
                .take_while(|(i, c)| {
                    c.is_ascii_alphabetic() || **c == '_' || (*i > 0 && c.is_ascii_digit())
                })
                .count();
            if len == 0 {
                return None;
            }
            let delimiter = rest[..len].to_vec();
            end += len - 1;
            delimiter
        }
    };
    if !is_identifier(&delimiter.iter().collect::<String>()) {
        return None;
    }
    if let Some(next) = line.get(end + 1) {
        if !(is_js_space(*next) || matches!(next, ';' | '&' | '|' | '<' | '>' | '(' | ')')) {
            return None;
        }
    }
    Some((
        Heredoc {
            delimiter: delimiter.into_iter().collect(),
            quoted: quote.is_some(),
            strip_tabs,
        },
        end,
    ))
}

fn find_heredocs(line: &str) -> Option<Vec<Heredoc>> {
    let line: Vec<char> = line.chars().collect();
    let mut heredocs = Vec::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut i = 0;
    while i < line.len() {
        let ch = line[i];
        let at = |k: usize| line.get(i + k).copied();
        if quote == Some('\'') {
            if ch == '\'' {
                quote = None;
            }
        } else if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if quote == Some('"') {
            if ch == '"' {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if (ch == '$' && at(1) == Some('(') && at(2) == Some('('))
            || (ch == '(' && at(1) == Some('('))
            || (ch == '$' && at(1) == Some('['))
        {
            return None;
        } else if ch == '#'
            && (i == 0
                || is_js_space(line[i - 1])
                || matches!(line[i - 1], ';' | '&' | '|' | '(' | ')'))
        {
            break;
        } else if ch == '<' && at(1) == Some('<') {
            if at(2) == Some('<') {
                return None;
            }
            let prefix: String = line[..i].iter().collect();
            if prefix.contains("((") || prefix.contains("[[") {
                return None;
            }
            let (heredoc, end) = parse_heredoc_delimiter(&line, i)?;
            heredocs.push(heredoc);
            i = end;
        }
        i += 1;
    }
    if quote.is_some() || escaped {
        return None;
    }
    Some(heredocs)
}

fn strip_leading_tabs(line: &str, strip_tabs: bool) -> &str {
    if strip_tabs {
        line.trim_start_matches('\t')
    } else {
        line
    }
}

fn normalize_unquoted_heredoc_lines(lines: &[&str], strip_tabs: bool) -> String {
    let mut logical = String::new();
    for (index, line) in lines.iter().enumerate() {
        let normalized = strip_leading_tabs(line, strip_tabs);
        if index == lines.len() - 1 {
            logical.push_str(normalized);
        } else if ends_in_escape(&normalized.chars().collect::<Vec<_>>()) {
            logical.push_str(&normalized[..normalized.len() - 1]);
        } else {
            logical.push_str(normalized);
            logical.push('\n');
        }
    }
    logical
}

fn read_heredoc_line(
    lines: &[&str],
    start: usize,
    quoted: bool,
    strip_tabs: bool,
) -> (String, usize) {
    if quoted {
        return (
            strip_leading_tabs(lines[start], strip_tabs).to_string(),
            start + 1,
        );
    }
    let mut end = start;
    while end < lines.len() - 1 && ends_in_escape(&lines[end].chars().collect::<Vec<_>>()) {
        end += 1;
    }
    (
        normalize_unquoted_heredoc_lines(&lines[start..=end], strip_tabs),
        end + 1,
    )
}

fn extract_heredoc_command_substitutions(body: &[&str], strip_tabs: bool) -> Vec<String> {
    let text = normalize_unquoted_heredoc_lines(body, strip_tabs);
    let mut unique: Vec<String> = Vec::new();
    for substitution in extract_command_substitutions(&text, true) {
        if !unique.contains(&substitution) {
            unique.push(substitution);
        }
    }
    unique
}

fn consume_heredoc_body(
    lines: &[&str],
    start: usize,
    heredoc: &Heredoc,
) -> Option<(usize, Vec<String>)> {
    let mut index = start;
    while index < lines.len() {
        let (text, next) = read_heredoc_line(lines, index, heredoc.quoted, heredoc.strip_tabs);
        if text != heredoc.delimiter {
            index = next;
            continue;
        }
        let substitutions = if heredoc.quoted {
            Vec::new()
        } else {
            extract_heredoc_command_substitutions(&lines[start..index], heredoc.strip_tabs)
        };
        return Some((next, substitutions));
    }
    None
}

fn split_lines(raw: &str) -> Vec<&str> {
    let pieces: Vec<&str> = raw.split('\n').collect();
    let last = pieces.len() - 1;
    pieces
        .into_iter()
        .enumerate()
        .map(|(i, piece)| {
            if i < last {
                piece.strip_suffix('\r').unwrap_or(piece)
            } else {
                piece
            }
        })
        .collect()
}

pub fn strip_heredoc_bodies(input: &str) -> String {
    let lines = split_lines(input);
    let mut header: Option<(usize, Vec<Heredoc>)> = None;
    for (index, line) in lines.iter().enumerate() {
        let Some(heredocs) = find_heredocs(line) else {
            return input.to_string();
        };
        if heredocs.is_empty() {
            continue;
        }
        if !is_proven_passive_heredoc_line(line) {
            return input.to_string();
        }
        header = Some((index, heredocs));
        break;
    }
    let Some((header_index, pending)) = header else {
        return lines.join("\n");
    };
    let mut next_index = header_index + 1;
    let mut substitutions: Vec<String> = Vec::new();
    for heredoc in &pending {
        let Some((next, found)) = consume_heredoc_body(&lines, next_index, heredoc) else {
            return input.to_string();
        };
        next_index = next;
        substitutions.extend(found);
    }
    let trailing = &lines[next_index.min(lines.len())..];
    if trailing.iter().any(|line| !js_trim(line).is_empty()) {
        return input.to_string();
    }
    let mut out: Vec<&str> = lines[..=header_index].to_vec();
    out.extend(substitutions.iter().map(String::as_str));
    out.extend(trailing);
    out.join("\n")
}
