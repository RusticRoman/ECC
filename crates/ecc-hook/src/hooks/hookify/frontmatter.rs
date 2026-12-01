use std::sync::OnceLock;

use regex::Regex;

use crate::common::js::{array_index, is_js_space, js_trim};

pub const MAX_MAPPING_ENTRIES: usize = 16;
pub const MAX_RULE_CONDITIONS: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub enum FmValue {
    Bool(bool),
    Str(String),
    List(Vec<Mapping>),
}

pub type Mapping = Vec<(String, FmValue)>;

#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub yaml: String,
    pub message: String,
}

fn strip_inline_comment(value: &str) -> &str {
    let chars: Vec<(usize, char)> = value.char_indices().collect();
    let mut quote: Option<char> = None;
    let mut index = 0;
    while index < chars.len() {
        let (pos, c) = chars[index];
        if quote == Some('"') && c == '\\' {
            index += 2;
            continue;
        }
        if (c == '"' || c == '\'') && (quote.is_none() || quote == Some(c)) {
            quote = if quote.is_some() { None } else { Some(c) };
            index += 1;
            continue;
        }
        if quote.is_none() && c == '#' && (index == 0 || is_js_space(chars[index - 1].1)) {
            return &value[..pos];
        }
        index += 1;
    }
    value
}

fn parse_scalar(raw: &str) -> Result<FmValue, String> {
    let value = js_trim(strip_inline_comment(raw));
    let lower = value.to_lowercase();
    if lower == "true" {
        return Ok(FmValue::Bool(true));
    }
    if lower == "false" {
        return Ok(FmValue::Bool(false));
    }
    if value.starts_with('"') && value.ends_with('"') {
        return crate::common::js::from_json_str::<String>(value)
            .map(FmValue::Str)
            .map_err(|_| "invalid double-quoted scalar".to_string());
    }
    if value.starts_with('\'') && value.ends_with('\'') {
        let inner = if value.len() >= 2 {
            &value[1..value.len() - 1]
        } else {
            ""
        };
        return Ok(FmValue::Str(inner.replace("''", "'")));
    }
    if value.starts_with('"')
        || value.ends_with('"')
        || value.starts_with('\'')
        || value.ends_with('\'')
    {
        return Err("unterminated quoted scalar".to_string());
    }
    if value.starts_with('[') || value.starts_with('{') {
        return Err("flow collections are not supported in Hookify frontmatter".to_string());
    }
    Ok(FmValue::Str(value.to_string()))
}

fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| is_js_space(*c)).count()
}

fn starts_with_space(line: &str) -> bool {
    line.chars().next().is_some_and(is_js_space)
}

fn fold_block_scalar(lines: &[String]) -> String {
    let Some(first) = lines.first() else {
        return String::new();
    };
    let mut value = first.clone();
    let mut blank_lines = 0;
    let mut previous = first.as_str();
    for line in &lines[1..] {
        if line.is_empty() {
            blank_lines += 1;
            continue;
        }
        if blank_lines > 0 {
            value.push_str(&"\n".repeat(blank_lines));
        } else if starts_with_space(previous) || starts_with_space(line) {
            value.push('\n');
        } else {
            value.push(' ');
        }
        value.push_str(line);
        blank_lines = 0;
        previous = line;
    }
    value + &"\n".repeat(blank_lines)
}

fn parse_block_scalar(
    lines: &[&str],
    start: usize,
    parent_indent: usize,
    marker: &str,
) -> (String, usize) {
    let mut collected = Vec::new();
    let mut index = start;
    let mut minimum: Option<usize> = None;
    while index < lines.len() {
        let line = lines[index];
        let blank = js_trim(line).is_empty();
        let indent = indent_of(line);
        if !blank && indent <= parent_indent {
            break;
        }
        if !blank {
            if minimum.is_some_and(|m| indent < m) {
                break;
            }
            minimum = Some(minimum.map_or(indent, |m| m.min(indent)));
        }
        collected.push(line);
        index += 1;
    }
    let content_indent = minimum.unwrap_or(parent_indent + 1);
    let values: Vec<String> = collected
        .iter()
        .map(|line| line.chars().skip(content_indent).collect())
        .collect();
    let mut value = if marker.starts_with('|') {
        values.join("\n")
    } else {
        fold_block_scalar(&values)
    };
    if marker.ends_with('-') {
        value.truncate(value.trim_end_matches('\n').len());
    } else if !marker.ends_with('+') {
        value.truncate(value.trim_end_matches('\n').len());
        value.push('\n');
    }
    (value, index)
}

fn is_block_marker(marker: &str) -> bool {
    let bytes = marker.as_bytes();
    matches!(bytes.first(), Some(b'|') | Some(b'>'))
        && match bytes.len() {
            1 => true,
            2 => matches!(bytes[1], b'+' | b'-'),
            _ => false,
        }
}

fn parse_value(
    lines: &[&str],
    index: usize,
    indent: usize,
    raw: &str,
) -> Result<(FmValue, usize), String> {
    let marker = js_trim(strip_inline_comment(raw));
    if !is_block_marker(marker) {
        return Ok((parse_scalar(raw)?, index));
    }
    let (value, next) = parse_block_scalar(lines, index + 1, indent, marker);
    Ok((FmValue::Str(value), next - 1))
}

fn js_order(mapping: Mapping) -> Mapping {
    let (mut indexed, named): (Mapping, Mapping) = mapping
        .into_iter()
        .partition(|(key, _)| array_index(key).is_some());
    indexed.sort_by_key(|(key, _)| array_index(key));
    indexed.extend(named);
    indexed
}

fn split_lines(source: &str) -> Vec<&str> {
    let pieces: Vec<&str> = source.split('\n').collect();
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

pub fn parse_rule_frontmatter(source: &str) -> Result<Mapping, String> {
    let mut result: Mapping = Vec::new();
    let mut conditions: Option<Vec<Mapping>> = None;
    let mut current: Option<usize> = None;
    let lines = split_lines(source);
    let mut index = 0;
    while index < lines.len() {
        let raw_line = lines[index];
        let trimmed = js_trim(raw_line);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            index += 1;
            continue;
        }
        let indent = indent_of(raw_line);

        if indent == 0 {
            current = None;
            let separator = match raw_line.find(':') {
                Some(pos) if pos > 0 => pos,
                _ => return Err("invalid top-level frontmatter line".to_string()),
            };
            let key = js_trim(&raw_line[..separator]).to_string();
            let raw_value = &raw_line[separator + 1..];
            if result.iter().any(|(k, _)| *k == key) {
                return Err(format!("duplicate frontmatter key: {key}"));
            }
            if result.len() >= MAX_MAPPING_ENTRIES {
                return Err("frontmatter supports at most 16 entries".to_string());
            }
            if key == "conditions" {
                if !js_trim(strip_inline_comment(raw_value)).is_empty() {
                    return Err("conditions must be a YAML list".to_string());
                }
                conditions = Some(Vec::new());
                result.push((key, FmValue::List(Vec::new())));
            } else {
                let (value, next) = parse_value(&lines, index, indent, raw_value)?;
                result.push((key, value));
                index = next;
            }
            index += 1;
            continue;
        }

        let Some(list) = conditions.as_mut() else {
            return Err("nested values are only supported under conditions".to_string());
        };
        if let Some(item) = trimmed.strip_prefix("- ") {
            let separator = match item.find(':') {
                Some(pos) if pos > 0 => pos,
                _ => return Err("invalid condition list item".to_string()),
            };
            let key = js_trim(&item[..separator]).to_string();
            if list.len() >= MAX_RULE_CONDITIONS {
                return Err("conditions must be an array with at most 16 entries".to_string());
            }
            let (value, next) = parse_value(&lines, index, indent, &item[separator + 1..])?;
            list.push(vec![(key, value)]);
            current = Some(list.len() - 1);
            index = next + 1;
            continue;
        }
        let Some(position) = current else {
            return Err("condition property is missing a list item".to_string());
        };
        let separator = match trimmed.find(':') {
            Some(pos) if pos > 0 => pos,
            _ => return Err("invalid condition property".to_string()),
        };
        let key = js_trim(&trimmed[..separator]).to_string();
        let condition = &list[position];
        if condition.iter().any(|(k, _)| *k == key) {
            return Err(format!("duplicate condition key: {key}"));
        }
        if condition.len() >= MAX_MAPPING_ENTRIES {
            return Err("condition mappings support at most 16 entries".to_string());
        }
        let (value, next) = parse_value(&lines, index, indent, &trimmed[separator + 1..])?;
        list[position].push((key, value));
        index = next + 1;
    }

    if let Some(list) = conditions {
        let ordered: Vec<Mapping> = list.into_iter().map(js_order).collect();
        if let Some(slot) = result.iter_mut().find(|(k, _)| k == "conditions") {
            slot.1 = FmValue::List(ordered);
        }
    }
    Ok(js_order(result))
}

fn frontmatter_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?s)\A---[ \t]*\r?\n(.*?)\r?\n---[ \t]*(?:\r?\n|\z)").expect("frontmatter")
    })
}

pub fn extract_frontmatter(source: &str) -> Option<Document> {
    let normalized = source.strip_prefix('\u{feff}').unwrap_or(source);
    let captures = frontmatter_re().captures(normalized)?;
    let whole = captures.get(0)?;
    Some(Document {
        yaml: captures.get(1)?.as_str().to_string(),
        message: normalized[whole.end()..].to_string(),
    })
}
