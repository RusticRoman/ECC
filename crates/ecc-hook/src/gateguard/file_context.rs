use super::code_lexer::{
    at, before, chars, find_char, find_seq, has_lone_carriage_return, hash_starts_comment,
    is_blank, is_ident_char, is_letter, is_space, is_trivial_edit, ps_hash_starts_comment,
    rust_char_end, slice, split_lines, starts_at, trim_end, LexSpec, PS_SMART_QUOTES,
};
use crate::common::js::{js_trim, utf16_len};

pub const MAX_FILE_CHARS: usize = 1024 * 1024;
const MAX_WINDOW_CHARS: usize = 128 * 1024;
const MAX_CONTEXT_WORK: usize = 8 * 1024 * 1024;
const JS_REGEX_KEYWORDS: &[&str] = &[
    "return",
    "typeof",
    "instanceof",
    "in",
    "of",
    "new",
    "delete",
    "void",
    "throw",
    "case",
    "do",
    "else",
    "yield",
    "await",
];
const JS_CONTROL_HEADERS: &[&str] = &["if", "while", "for", "with"];
const CPP_RAW_PREFIXES: &[&str] = &["R", "u8R", "uR", "UR", "LR"];
const MAX_NESTING: usize = 8;

enum Scan {
    End(usize),
    Fail,
    Skip,
}

impl From<Option<usize>> for Scan {
    fn from(end: Option<usize>) -> Self {
        end.map_or(Scan::Fail, Scan::End)
    }
}

fn is_newline(ch: Option<char>) -> bool {
    matches!(ch, Some('\n' | '\r'))
}

fn crlf_at(text: &[char], i: usize) -> bool {
    at(text, i) == Some('\r') && at(text, i + 1) == Some('\n')
}

pub fn line_end_at(text: &[char], i: usize) -> usize {
    let mut j = i;
    while j < text.len() && !is_newline(at(text, j)) {
        j += 1;
    }
    j
}

pub fn line_start_of(text: &[char], i: usize) -> usize {
    let mut start = i;
    while start > 0 && !is_newline(at(text, start - 1)) {
        start -= 1;
    }
    start
}

fn quoted_end(text: &[char], i: usize, quote: char, multiline: bool) -> Option<usize> {
    let mut j = i + 1;
    while j < text.len() {
        let ch = text[j];
        if ch == '\\' {
            j += 1;
            if crlf_at(text, j) {
                j += 1;
            }
        } else if ch == quote {
            return Some(j + 1);
        } else if is_newline(Some(ch)) && !multiline {
            return None;
        }
        j += 1;
    }
    None
}

fn regex_end(text: &[char], i: usize) -> Option<usize> {
    let mut in_class = false;
    let mut j = i + 1;
    while j < text.len() {
        let ch = text[j];
        if is_newline(Some(ch)) {
            return None;
        }
        if ch == '\\' {
            if j + 1 >= text.len() || is_newline(at(text, j + 1)) {
                return None;
            }
            j += 1;
        } else if in_class {
            if ch == ']' {
                in_class = false;
            }
        } else if ch == '[' {
            in_class = true;
        } else if ch == '/' {
            let mut k = j + 1;
            while is_ident_char(at(text, k)) {
                k += 1;
            }
            return Some(k);
        }
        j += 1;
    }
    None
}

fn nested_block_end(text: &[char], i: usize) -> Option<usize> {
    let mut depth = 0i64;
    let mut j = i;
    while j + 1 < text.len() {
        if text[j] == '/' && text[j + 1] == '*' {
            depth += 1;
            j += 1;
        } else if text[j] == '*' && text[j + 1] == '/' {
            depth -= 1;
            j += 1;
            if depth == 0 {
                return Some(j + 1);
            }
        }
        j += 1;
    }
    None
}

fn text_block_end(text: &[char], i: usize, escapes: bool) -> Option<usize> {
    let mut j = i + 3;
    while j < text.len() {
        if escapes && text[j] == '\\' {
            j += 1;
        } else if !escapes && text[j] == '$' && at(text, j + 1) == Some('{') {
            return None;
        } else if starts_at(text, j, "\"\"\"") {
            let mut end = j + 3;
            while at(text, end) == Some('"') {
                end += 1;
            }
            return Some(end);
        }
        j += 1;
    }
    None
}

fn kotlin_string_end(text: &[char], i: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < text.len() {
        let ch = text[j];
        if ch == '\\' {
            j += 1;
        } else if ch == '$' && at(text, j + 1) == Some('{') {
            return None;
        } else if ch == '"' {
            return Some(j + 1);
        } else if is_newline(Some(ch)) {
            return None;
        }
        j += 1;
    }
    None
}

fn csharp_string_end(text: &[char], i: usize) -> Option<usize> {
    let mut j = i;
    let mut verbatim = false;
    let mut interpolated = false;
    while let Some(c @ ('@' | '$')) = at(text, j) {
        if c == '@' {
            verbatim = true;
        } else {
            interpolated = true;
        }
        j += 1;
    }
    if starts_at(text, j, "\"\"\"") {
        return None;
    }
    let mut k = j + 1;
    while k < text.len() {
        let ch = text[k];
        if ch == '"' {
            if verbatim && at(text, k + 1) == Some('"') {
                k += 2;
                continue;
            }
            return Some(k + 1);
        }
        if !verbatim && ch == '\\' {
            k += 1;
        } else if !verbatim && is_newline(Some(ch)) {
            return None;
        } else if interpolated && ch == '{' {
            if at(text, k + 1) == Some('{') {
                k += 2;
                continue;
            }
            let mut m = k + 1;
            while m < text.len() && text[m] != '}' {
                if matches!(text[m], '"' | '\'' | '{' | '/' | '\n' | '\r') {
                    return None;
                }
                m += 1;
            }
            if m >= text.len() {
                return None;
            }
            k = m;
        }
        k += 1;
    }
    None
}

fn cpp_raw_end(text: &[char], quote: usize) -> Option<usize> {
    let open = find_char(text, '(', quote + 1)?;
    if open - quote - 1 > 16 {
        return None;
    }
    let delimiter = &text[quote + 1..open];
    if delimiter
        .iter()
        .any(|&c| is_space(Some(c)) || is_newline(Some(c)) || matches!(c, '(' | ')' | '\\' | '"'))
    {
        return None;
    }
    let mut needle = vec![')'];
    needle.extend_from_slice(delimiter);
    needle.push('"');
    let end = find_seq(text, &needle, open + 1)?;
    Some(end + delimiter.len() + 2)
}

fn rust_raw_end(text: &[char], i: usize) -> Scan {
    let mut j = i + if text[i] == 'r' { 1 } else { 2 };
    let mut hashes = 0;
    while at(text, j) == Some('#') {
        hashes += 1;
        j += 1;
    }
    if at(text, j) != Some('"') {
        return Scan::Skip;
    }
    let mut needle = vec!['"'];
    needle.extend(std::iter::repeat_n('#', hashes));
    find_seq(text, &needle, j + 1)
        .map(|end| end + 1 + hashes)
        .into()
}

fn word_start(text: &[char], i: usize) -> usize {
    let mut start = i;
    while start > 0 && is_ident_char(at(text, start - 1)) {
        start -= 1;
    }
    start
}

fn c_family_backtick_end(text: &[char], i: usize, flavor: &str) -> Option<usize> {
    match flavor {
        "kotlin" => quoted_end(text, i, '`', false),
        "go" => find_char(text, '`', i + 1).map(|end| end + 1),
        _ => None,
    }
}

fn c_family_single_quote_end(text: &[char], i: usize, flavor: &str) -> Scan {
    if flavor == "rust" {
        return rust_char_end(text, i).map_or(Scan::Skip, |end| Scan::End(end + 1));
    }
    if flavor == "c" && is_ident_char(before(text, i)) && is_ident_char(at(text, i + 1)) {
        let first = text[word_start(text, i)];
        if first.is_ascii_digit() {
            return Scan::Skip;
        }
    }
    quoted_end(text, i, '\'', false).into()
}

fn c_family_string_end(text: &[char], i: usize, spec: &LexSpec) -> Scan {
    let ch = text[i];
    let flavor = spec.flavor;
    if ch == '`' {
        return c_family_backtick_end(text, i, flavor).into();
    }
    if ch == '\'' {
        return c_family_single_quote_end(text, i, flavor);
    }
    if flavor == "c" {
        let prefix = slice(text, word_start(text, i), i);
        if CPP_RAW_PREFIXES.contains(&prefix.as_str()) {
            return cpp_raw_end(text, i).into();
        }
        if prefix.ends_with('R') {
            return Scan::Fail;
        }
    }
    if flavor == "java" && starts_at(text, i, "\"\"\"") {
        return text_block_end(text, i, true).into();
    }
    if flavor == "kotlin" {
        return if starts_at(text, i, "\"\"\"") {
            text_block_end(text, i, false)
        } else {
            kotlin_string_end(text, i)
        }
        .into();
    }
    if flavor == "csharp" && starts_at(text, i, "\"\"\"") {
        return Scan::Fail;
    }
    quoted_end(text, i, '"', flavor == "rust").into()
}

#[derive(Clone, Copy, PartialEq)]
enum Sig {
    Op,
    Value,
    Close,
}

struct Frame {
    template: bool,
    depth: i64,
}

struct CScan<'a> {
    text: &'a [char],
    spec: &'a LexSpec,
    js: bool,
    frames: Vec<Frame>,
    parens: Vec<bool>,
    last_word: String,
    last_sig: Sig,
    line_end: Option<char>,
    continued: bool,
    i: usize,
}

impl CScan<'_> {
    fn template(&mut self) {
        let text = self.text;
        let ch = text[self.i];
        if ch == '\\' {
            self.i += 2;
        } else if ch == '`' {
            self.frames.pop();
            self.last_sig = Sig::Value;
            self.i += 1;
        } else if ch == '$' && at(text, self.i + 1) == Some('{') {
            self.frames.push(Frame {
                template: false,
                depth: 0,
            });
            self.last_sig = Sig::Op;
            self.i += 2;
        } else {
            self.i += 1;
        }
    }

    fn comment(&mut self) -> Option<bool> {
        let text = self.text;
        if text[self.i] != '/' {
            return None;
        }
        match at(text, self.i + 1) {
            Some('/') => {
                let end = line_end_at(text, self.i);
                if trim_end(&slice(text, self.i, end)).ends_with('\\') {
                    return Some(false);
                }
                self.i = end;
                Some(true)
            }
            Some('*') => {
                let end = if self.spec.rust_docs {
                    nested_block_end(text, self.i)
                } else {
                    find_seq(text, &['*', '/'], self.i + 2).map(|e| e + 2)
                };
                let Some(end) = end else { return Some(false) };
                self.i = end;
                self.line_end = None;
                Some(true)
            }
            _ => None,
        }
    }

    fn js_slash(&mut self) -> bool {
        let text = self.text;
        if self.last_sig == Sig::Op {
            let Some(end) = regex_end(text, self.i) else {
                return false;
            };
            self.line_end = Some(text[end - 1]);
            self.last_sig = Sig::Value;
            self.i = end;
            return true;
        }
        if self.last_sig == Sig::Close
            && text[(self.i + 1).min(text.len())..line_end_at(text, self.i)]
                .iter()
                .any(|c| matches!(c, '/' | '\'' | '"' | '`'))
        {
            return false;
        }
        self.last_sig = Sig::Op;
        self.i += 1;
        true
    }

    fn js(&mut self) -> Option<bool> {
        if !self.js {
            return None;
        }
        let text = self.text;
        let ch = text[self.i];
        let next = at(text, self.i + 1);
        if ch == '`' {
            self.frames.push(Frame {
                template: true,
                depth: 0,
            });
            self.i += 1;
            return Some(true);
        }
        if ch == '/' {
            return Some(self.js_slash());
        }
        if ch == '<'
            && (next == Some('!')
                || (self.spec.jsx == Some(true)
                    && (is_letter(next) || matches!(next, Some('/' | '>')))))
        {
            return Some(false);
        }
        if ch == '-' && next == Some('-') && at(text, self.i + 2) == Some('>') {
            return Some(false);
        }
        let nested = self.frames.len() > 1;
        let frame = self.frames.last_mut()?;
        if nested && ch == '{' {
            frame.depth += 1;
        }
        if nested && ch == '}' {
            if frame.depth == 0 {
                self.frames.pop();
                self.i += 1;
                return Some(true);
            }
            frame.depth -= 1;
        }
        None
    }

    fn csharp_string(&mut self) -> Option<bool> {
        let text = self.text;
        let ch = text[self.i];
        if self.spec.flavor != "csharp" || (ch != '@' && ch != '$') {
            return None;
        }
        let mut n = 0;
        while n < 4 && matches!(at(text, self.i + n), Some('@' | '$')) {
            n += 1;
        }
        if n > 3 || at(text, self.i + n) != Some('"') {
            return None;
        }
        let Some(end) = csharp_string_end(text, self.i) else {
            return Some(false);
        };
        self.line_end = Some('"');
        self.i = end;
        Some(true)
    }

    fn rust_raw(&mut self) -> Option<bool> {
        let text = self.text;
        let ch = text[self.i];
        let next = at(text, self.i + 1);
        if self.spec.flavor != "rust" || is_ident_char(before(text, self.i)) {
            return None;
        }
        if ch != 'r' && !((ch == 'b' || ch == 'c') && next == Some('r')) {
            return None;
        }
        match rust_raw_end(text, self.i) {
            Scan::Fail => Some(false),
            Scan::Skip => None,
            Scan::End(end) => {
                self.line_end = Some(text[end - 1]);
                self.last_sig = Sig::Value;
                self.i = end;
                Some(true)
            }
        }
    }

    fn string(&mut self) -> Option<bool> {
        let text = self.text;
        let ch = text[self.i];
        if ch != '"' && ch != '\'' && ch != '`' {
            return None;
        }
        match c_family_string_end(text, self.i, self.spec) {
            Scan::Fail => Some(false),
            Scan::Skip => {
                self.i += 1;
                Some(true)
            }
            Scan::End(end) => {
                self.line_end = Some(text[end - 1]);
                self.last_sig = Sig::Value;
                self.i = end;
                Some(true)
            }
        }
    }

    fn word(&mut self) -> Option<bool> {
        let text = self.text;
        if !is_ident_char(at(text, self.i)) {
            return None;
        }
        let mut end = self.i;
        while end < text.len() && is_ident_char(at(text, end)) {
            end += 1;
        }
        self.last_word = slice(text, self.i, end);
        self.last_sig = if self.js && JS_REGEX_KEYWORDS.contains(&self.last_word.as_str()) {
            Sig::Op
        } else {
            Sig::Value
        };
        self.line_end = Some(text[end - 1]);
        self.i = end;
        Some(true)
    }

    fn punctuation(&mut self) {
        let ch = self.text[self.i];
        if ch == '(' {
            self.parens.push(
                self.last_sig == Sig::Value
                    && JS_CONTROL_HEADERS.contains(&self.last_word.as_str()),
            );
            self.last_sig = Sig::Op;
        } else if ch == ')' {
            self.last_sig = if self.parens.pop() == Some(true) {
                Sig::Op
            } else {
                Sig::Value
            };
        } else {
            self.last_sig = match ch {
                '}' => Sig::Close,
                ']' => Sig::Value,
                _ => Sig::Op,
            };
        }
        self.last_word.clear();
        self.i += 1;
    }

    fn token(&mut self) -> Option<bool> {
        self.js()
            .or_else(|| self.csharp_string())
            .or_else(|| self.rust_raw())
            .or_else(|| self.string())
            .or_else(|| self.word())
    }
}

pub fn c_family_starts_fresh(text: &str, spec: &LexSpec) -> bool {
    let text = chars(text);
    let js = spec.flavor == "js";
    let mut s = CScan {
        text: &text,
        spec,
        js,
        frames: vec![Frame {
            template: false,
            depth: 0,
        }],
        parens: Vec::new(),
        last_word: String::new(),
        last_sig: Sig::Op,
        line_end: None,
        continued: false,
        i: if js && starts_at(&text, 0, "#!") {
            line_end_at(&text, 0)
        } else {
            0
        },
    };
    while s.i < text.len() {
        let ch = text[s.i];
        if s.frames.last().is_some_and(|f| f.template) {
            s.template();
            continue;
        }
        if is_newline(Some(ch)) {
            s.continued = s.line_end == Some('\\');
            s.line_end = None;
            s.i += 1;
            continue;
        }
        if is_space(Some(ch)) {
            s.i += 1;
            continue;
        }
        if let Some(ok) = s.comment() {
            if !ok {
                return false;
            }
            continue;
        }
        s.line_end = Some(ch);
        match s.token() {
            Some(false) => return false,
            Some(true) => {}
            None => s.punctuation(),
        }
    }
    s.frames.len() == 1 && !s.continued
}

fn python_field_step(text: &[char], j: usize, quote: char, depth: &mut i64) -> Option<usize> {
    let ch = text[j];
    if ch == '{' {
        *depth += 1;
    } else if ch == '}' {
        *depth -= 1;
    } else if (ch == '"' || ch == '\'') && ch != quote {
        let mut k = j + 1;
        while k < text.len() && text[k] != ch {
            if text[k] == quote || text[k] == '\\' || is_newline(Some(text[k])) {
                return None;
            }
            k += 1;
        }
        if k >= text.len() {
            return None;
        }
        return Some(k);
    } else if ch == quote || ch == '#' || ch == '\\' || is_newline(Some(ch)) {
        return None;
    }
    Some(j)
}

fn python_string_end(text: &[char], i: usize, prefix: &str) -> Option<usize> {
    let quote = text[i];
    let triple = at(text, i + 1) == Some(quote) && at(text, i + 2) == Some(quote);
    let quote_length = if triple { 3 } else { 1 };
    let f_string = prefix.to_lowercase().contains('f');
    let mut depth = 0i64;
    let mut j = i + quote_length;
    while j < text.len() {
        let ch = text[j];
        if f_string && depth > 0 {
            j = python_field_step(text, j, quote, &mut depth)? + 1;
            continue;
        }
        if ch == '\\' {
            j += 1;
            if crlf_at(text, j) {
                j += 1;
            }
        } else if f_string && ch == '{' {
            if at(text, j + 1) == Some('{') {
                j += 1;
            } else {
                depth = 1;
            }
        } else if is_newline(Some(ch)) && !triple {
            return None;
        } else if ch == quote
            && (!triple || (at(text, j + 1) == Some(quote) && at(text, j + 2) == Some(quote)))
        {
            return Some(j + quote_length);
        }
        j += 1;
    }
    None
}

pub fn python_starts_fresh(text: &str, _spec: &LexSpec) -> bool {
    let text = chars(text);
    let mut line_end = None;
    let mut continued = false;
    let mut i = 0;
    while i < text.len() {
        let ch = text[i];
        if is_newline(Some(ch)) {
            continued = line_end == Some('\\');
            line_end = None;
            i += 1;
        } else if is_space(Some(ch)) {
            i += 1;
        } else if ch == '#' {
            i = line_end_at(&text, i);
        } else if ch == '"' || ch == '\'' {
            let prefix = slice(&text, word_start(&text, i), i);
            if prefix.chars().count() > 2
                || prefix
                    .chars()
                    .any(|c| !matches!(c.to_ascii_lowercase(), 'r' | 'b' | 'u' | 'f'))
            {
                return false;
            }
            let Some(end) = python_string_end(&text, i, &prefix) else {
                return false;
            };
            line_end = Some(ch);
            i = end;
        } else {
            line_end = Some(ch);
            i += 1;
        }
    }
    !continued
}

struct Heredoc {
    word: String,
    strip_tabs: bool,
    end: usize,
}

fn heredoc_delimiter(text: &[char], i: usize) -> Option<Heredoc> {
    let mut j = i + 2;
    let strip_tabs = at(text, j) == Some('-');
    if strip_tabs {
        j += 1;
    }
    while is_blank(at(text, j)) {
        j += 1;
    }
    let mut word = String::new();
    while j < text.len()
        && !is_blank(at(text, j))
        && !is_newline(at(text, j))
        && !matches!(text[j], ';' | '|' | '&' | '<' | '>' | '(' | ')')
    {
        if !matches!(text[j], '\'' | '"' | '\\') {
            word.push(text[j]);
        }
        j += 1;
    }
    (!word.is_empty()).then_some(Heredoc {
        word,
        strip_tabs,
        end: j,
    })
}

fn skip_heredocs(text: &[char], i: usize, pending: &[Heredoc]) -> Option<usize> {
    let mut at_ = i;
    for doc in pending {
        loop {
            if at_ >= text.len() {
                return None;
            }
            let end = line_end_at(text, at_);
            let line = slice(text, at_, end);
            let line = if doc.strip_tabs {
                line.trim_start_matches('\t')
            } else {
                &line
            };
            let matched = line == doc.word;
            at_ = end + if crlf_at(text, end) { 2 } else { 1 };
            if matched {
                break;
            }
        }
    }
    Some(at_)
}

fn sh_single_quote_end(text: &[char], i: usize) -> Option<usize> {
    if before(text, i) == Some('$') {
        return quoted_end(text, i, '\'', true);
    }
    find_char(text, '\'', i + 1).map(|e| e + 1)
}

fn sh_substitution_end(text: &[char], i: usize, level: usize) -> Option<usize> {
    if level > MAX_NESTING {
        return None;
    }
    let mut depth = 0i64;
    let mut j = i + 1;
    while j < text.len() {
        let ch = text[j];
        if ch == '\\' {
            j += 1;
        } else if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                return Some(j + 1);
            }
        } else if ch == '\'' || ch == '"' {
            let end = if ch == '\'' {
                sh_single_quote_end(text, j)
            } else {
                sh_double_quote_scan(text, j, level + 1)
            }?;
            j = end - 1;
        } else if ch == '`'
            || (ch == '<' && at(text, j + 1) == Some('<'))
            || (ch == '#' && hash_starts_comment(text, j) != Some(false))
            || (ch == 'c'
                && starts_at(text, j, "case")
                && !is_ident_char(before(text, j))
                && !is_ident_char(at(text, j + 4)))
        {
            return None;
        }
        j += 1;
    }
    None
}

fn sh_double_quote_scan(text: &[char], i: usize, level: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < text.len() {
        let ch = text[j];
        if ch == '"' {
            return Some(j + 1);
        }
        if ch == '\\' {
            j += 1;
        } else if ch == '`' {
            return None;
        } else if ch == '$' && at(text, j + 1) == Some('(') {
            j = sh_substitution_end(text, j, level)? - 1;
        } else if ch == '$' && at(text, j + 1) == Some('{') {
            let close = find_char(text, '}', j + 2)?;
            if text[j + 2..close]
                .iter()
                .any(|c| matches!(c, '"' | '\'' | '\n' | '\r'))
            {
                return None;
            }
            j = close;
        }
        j += 1;
    }
    None
}

struct ShScan<'a> {
    text: &'a [char],
    pending: Vec<Heredoc>,
    line_end: Option<char>,
    continued: bool,
    i: usize,
}

impl ShScan<'_> {
    fn advance_to(&mut self, end: Option<usize>) -> bool {
        match end {
            Some(end) => {
                self.i = end;
                true
            }
            None => false,
        }
    }

    fn newline(&mut self) -> bool {
        let text = self.text;
        self.continued = self.line_end == Some('\\');
        self.line_end = None;
        self.i += if crlf_at(text, self.i) { 2 } else { 1 };
        if !self.pending.is_empty() {
            match skip_heredocs(text, self.i, &self.pending) {
                Some(i) => self.i = i,
                None => return false,
            }
            self.pending.clear();
        }
        true
    }

    fn quoted(&mut self) -> bool {
        let text = self.text;
        let ch = text[self.i];
        if ch == '\'' {
            return self.advance_to(sh_single_quote_end(text, self.i));
        }
        if ch == '"' {
            return self.advance_to(sh_double_quote_scan(text, self.i, 0));
        }
        let Some(end) = find_char(text, '`', self.i + 1) else {
            return false;
        };
        if text[self.i + 1..end]
            .iter()
            .any(|c| matches!(c, '\'' | '"' | '\\' | '#' | '\n' | '\r'))
        {
            return false;
        }
        self.i = end + 1;
        true
    }

    fn hash(&mut self) -> bool {
        let Some(starts) = hash_starts_comment(self.text, self.i) else {
            return false;
        };
        if starts {
            self.i = line_end_at(self.text, self.i);
            self.line_end = None;
        } else {
            self.i += 1;
        }
        true
    }

    fn heredoc(&mut self) -> bool {
        if at(self.text, self.i + 2) == Some('<') {
            self.i += 3;
            return true;
        }
        let Some(doc) = heredoc_delimiter(self.text, self.i) else {
            return false;
        };
        self.i = doc.end;
        self.pending.push(doc);
        true
    }
}

pub fn sh_starts_fresh(text: &str, _spec: &LexSpec) -> bool {
    let text = chars(text);
    if has_lone_carriage_return(&text) {
        return false;
    }
    let mut s = ShScan {
        text: &text,
        pending: Vec::new(),
        line_end: None,
        continued: false,
        i: 0,
    };
    while s.i < text.len() {
        let ch = text[s.i];
        if is_newline(Some(ch)) {
            if !s.newline() {
                return false;
            }
            continue;
        }
        if is_blank(Some(ch)) {
            s.i += 1;
            continue;
        }
        s.line_end = Some(ch);
        let ok = match ch {
            '\\' => {
                s.i += if is_newline(at(&text, s.i + 1)) { 1 } else { 2 };
                true
            }
            '\'' | '"' | '`' => s.quoted(),
            '#' => s.hash(),
            '<' if at(&text, s.i + 1) == Some('<') => s.heredoc(),
            _ => {
                s.i += 1;
                true
            }
        };
        if !ok {
            return false;
        }
    }
    !s.continued && s.pending.is_empty()
}

fn ps_single_quote_end(text: &[char], i: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < text.len() {
        if text[j] == '\'' {
            if at(text, j + 1) != Some('\'') {
                return Some(j + 1);
            }
            j += 1;
        }
        j += 1;
    }
    None
}

fn ps_subexpression_end(text: &[char], i: usize, level: usize) -> Option<usize> {
    if level > MAX_NESTING {
        return None;
    }
    let mut depth = 0i64;
    let mut j = i + 1;
    while j < text.len() {
        let ch = text[j];
        if ch == '`' {
            j += 1;
        } else if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                return Some(j + 1);
            }
        } else if ch == '\'' || ch == '"' {
            let end = if ch == '\'' {
                ps_single_quote_end(text, j)
            } else {
                ps_double_quote_scan(text, j, level + 1)
            }?;
            j = end - 1;
        } else if ch == '#' || (ch == '@' && matches!(at(text, j + 1), Some('"' | '\''))) {
            return None;
        }
        j += 1;
    }
    None
}

fn ps_double_quote_scan(text: &[char], i: usize, level: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < text.len() {
        let ch = text[j];
        if ch == '`' {
            j += 1;
        } else if ch == '$' && at(text, j + 1) == Some('(') {
            j = ps_subexpression_end(text, j, level)? - 1;
        } else if ch == '"' {
            if at(text, j + 1) != Some('"') {
                return Some(j + 1);
            }
            j += 1;
        }
        j += 1;
    }
    None
}

fn ps_here_string_end(text: &[char], i: usize, quote: char) -> Option<usize> {
    let open = line_end_at(text, i);
    if !js_trim(&slice(text, i + 2, open)).is_empty() {
        return None;
    }
    let closer: String = [quote, '@'].iter().collect();
    let mut at_ = open;
    while at_ < text.len() {
        at_ += if crlf_at(text, at_) { 2 } else { 1 };
        if starts_at(text, at_, &closer) {
            return Some(at_ + 2);
        }
        at_ = line_end_at(text, at_);
    }
    None
}

pub fn ps_starts_fresh(text: &str, _spec: &LexSpec) -> bool {
    if text.contains(PS_SMART_QUOTES) {
        return false;
    }
    let text = chars(text);
    let t = &text[..];
    let mut line_end = None;
    let mut continued = false;
    let mut i = 0;
    while i < t.len() {
        let ch = t[i];
        let next = at(t, i + 1);
        if is_newline(Some(ch)) {
            continued = line_end == Some('`');
            line_end = None;
            i += 1;
            continue;
        }
        if is_blank(Some(ch)) {
            i += 1;
            continue;
        }
        line_end = Some(ch);
        let end = if ch == '`' {
            Some(i + if is_newline(next) { 1 } else { 2 })
        } else if ch == '@' && matches!(next, Some('"' | '\'')) {
            ps_here_string_end(t, i, next.unwrap_or('"'))
        } else if ch == '\'' {
            ps_single_quote_end(t, i)
        } else if ch == '"' {
            ps_double_quote_scan(t, i, 0)
        } else if ch == '<' && next == Some('#') {
            if !ps_hash_starts_comment(t, i) {
                return false;
            }
            let end = find_seq(t, &['#', '>'], i + 2).map(|e| e + 2);
            if end.is_some() {
                line_end = None;
            }
            end
        } else if ch == '#' {
            if ps_hash_starts_comment(t, i) {
                line_end = None;
                Some(line_end_at(t, i))
            } else if is_ident_char(before(t, i)) || matches!(before(t, i), Some('-' | '.' | ':')) {
                Some(i + 1)
            } else {
                None
            }
        } else {
            Some(i + 1)
        };
        match end {
            Some(end) => i = end,
            None => return false,
        }
    }
    !continued
}

pub fn batch_starts_fresh(text: &str, _spec: &LexSpec) -> bool {
    let lines = split_lines(text);
    let last = if lines.len() > 1 {
        lines[lines.len() - 2]
    } else {
        ""
    };
    !last.ends_with('^')
}

fn window_start(text: &[char], at_: usize) -> usize {
    let start = line_start_of(text, at_);
    if start == 0 {
        return 0;
    }
    let mut end = start - 1;
    if text[end] == '\n' && before(text, end) == Some('\r') {
        end -= 1;
    }
    line_start_of(text, end)
}

fn window_end(text: &[char], at_: usize) -> usize {
    let end = line_end_at(text, at_);
    if end >= text.len() {
        return text.len();
    }
    end + if crlf_at(text, end) { 2 } else { 1 }
}

fn occurrences(text: &[char], needle: &[char], replace_all: bool) -> Option<(usize, usize)> {
    let first = find_seq(text, needle, 0)?;
    let mut last = first;
    let mut from = first + needle.len();
    while let Some(found) = find_seq(text, needle, from) {
        if !replace_all {
            return None;
        }
        last = found;
        from = found + needle.len();
    }
    Some((first, last))
}

fn has_replacement_pattern(text: &str) -> bool {
    let t = chars(text);
    t.windows(2)
        .any(|w| w[0] == '$' && matches!(w[1], '$' | '&' | '\'' | '`' | '<' | '0'..='9'))
}

fn text_len(text: &[char]) -> usize {
    text.iter().map(|c| c.len_utf16()).sum()
}

pub fn trivial_in_file(
    pairs: &[(String, String, bool)],
    file_text: Option<&str>,
    spec: &LexSpec,
) -> bool {
    let Some(file_text) = file_text else {
        return false;
    };
    let Some(starts_fresh) = spec.starts_fresh else {
        return false;
    };
    if utf16_len(file_text) > MAX_FILE_CHARS {
        return false;
    }
    if spec.flavor == "go" && file_text.contains("\"C\"") {
        return false;
    }
    let mut text = chars(file_text);
    let mut work = 0usize;
    for (old_string, new_string, replace_all) in pairs {
        if old_string.is_empty() || has_replacement_pattern(new_string) {
            return false;
        }
        let old = chars(old_string);
        let Some((first, last)) = occurrences(&text, &old, *replace_all) else {
            return false;
        };
        let start = window_start(&text, first);
        let end = window_end(&text, last + old.len());
        work += start + 2 * (end - start);
        if end - start > MAX_WINDOW_CHARS || work > MAX_CONTEXT_WORK {
            return false;
        }
        let before_text = slice(&text, start, end);
        let after_text = if *replace_all {
            before_text.replace(old_string.as_str(), new_string)
        } else {
            format!(
                "{}{}{}",
                slice(&text, start, first),
                new_string,
                slice(&text, first + old.len(), end)
            )
        };
        if !is_trivial_edit(&before_text, &after_text, spec)
            || !starts_fresh(&slice(&text, 0, start), spec)
        {
            return false;
        }
        let mut next: Vec<char> = Vec::with_capacity(text.len());
        next.extend_from_slice(&text[..start]);
        next.extend(after_text.chars());
        next.extend_from_slice(&text[end..]);
        text = next;
        if text_len(&text) > MAX_FILE_CHARS {
            return false;
        }
    }
    true
}
