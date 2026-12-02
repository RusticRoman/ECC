use crate::common::js::{is_js_space, js_trim};

pub type Lexer = fn(&str) -> Option<Vec<String>>;
pub type Normalizer = fn(&str) -> Option<String>;
pub type StartsFresh = fn(&str, &LexSpec) -> bool;

#[derive(Clone, Copy, Debug, Default)]
pub struct LexSpec {
    pub line_comment: &'static str,
    pub block_comment: bool,
    pub quotes: &'static str,
    pub indent_sensitive: bool,
    pub flavor: &'static str,
    pub forbidden_code: &'static str,
    pub jsx: Option<bool>,
    pub rust_chars: bool,
    pub raw_prefixes: &'static str,
    pub rust_docs: bool,
    pub triple_quotes: bool,
    pub f_strings: bool,
    pub no_dollar_in_strings: bool,
    pub lexer: Option<Lexer>,
    pub normalize: Option<Normalizer>,
    pub starts_fresh: Option<StartsFresh>,
}

pub const PS_SMART_QUOTES: [char; 7] = [
    '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}', '\u{201c}', '\u{201d}', '\u{201e}',
];

pub fn at(t: &[char], i: usize) -> Option<char> {
    t.get(i).copied()
}

pub fn before(t: &[char], i: usize) -> Option<char> {
    i.checked_sub(1).and_then(|p| at(t, p))
}

pub fn starts_at(t: &[char], i: usize, needle: &str) -> bool {
    (i..).zip(needle.chars()).all(|(j, c)| at(t, j) == Some(c))
}

pub fn find_char(t: &[char], c: char, from: usize) -> Option<usize> {
    t.get(from..)?
        .iter()
        .position(|&x| x == c)
        .map(|p| p + from)
}

pub fn find_seq(t: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return (from <= t.len()).then_some(from);
    }
    if t.len() < needle.len() {
        return None;
    }
    (from..=t.len() - needle.len()).find(|&j| t[j..j + needle.len()] == *needle)
}

pub fn slice(t: &[char], start: usize, end: usize) -> String {
    let end = end.min(t.len());
    if start >= end {
        return String::new();
    }
    t[start..end].iter().collect()
}

pub fn chars(text: &str) -> Vec<char> {
    text.chars().collect()
}

pub fn trim_end(text: &str) -> &str {
    text.trim_end_matches(is_js_space)
}

pub fn is_space(ch: Option<char>) -> bool {
    matches!(ch, Some(' ' | '\t' | '\u{c}' | '\u{b}'))
}

pub fn is_ident_char(ch: Option<char>) -> bool {
    matches!(ch, Some('a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '$'))
}

pub fn is_letter(ch: Option<char>) -> bool {
    matches!(ch, Some('a'..='z' | 'A'..='Z'))
}

pub fn is_blank(ch: Option<char>) -> bool {
    matches!(ch, Some(' ' | '\t'))
}

pub fn is_newline(ch: Option<char>) -> bool {
    matches!(ch, Some('\n' | '\r'))
}

pub fn rust_char_end(text: &[char], i: usize) -> Option<usize> {
    if at(text, i + 1) == Some('\\') {
        if at(text, i + 2) == Some('\'') {
            return (at(text, i + 3) == Some('\'')).then_some(i + 3);
        }
        let end = find_char(text, '\'', i + 3)?;
        return (end <= i + 12).then_some(end);
    }
    match at(text, i + 1) {
        None | Some('\n' | '\r' | '\'') => return None,
        _ => {}
    }
    let end = i + 2;
    (at(text, end) == Some('\'')).then_some(end)
}

fn string_prefix_is_unsafe(code: &[char], spec: &LexSpec) -> bool {
    let last = code.last().copied();
    if let Some(l) = last {
        if spec.raw_prefixes.contains(l) {
            return true;
        }
    }
    if !spec.f_strings || !is_letter(last) {
        return false;
    }
    let n = code.len();
    let prefix: String = if n >= 2 && is_letter(Some(code[n - 2])) {
        code[n - 2..].iter().collect()
    } else {
        last.map(String::from).unwrap_or_default()
    };
    prefix.to_lowercase().contains('f')
}

const DIRECTIVE_LEADS: &[&str] = &[
    "@",
    "#",
    "<",
    "+",
    "!",
    "type:",
    "global ",
    "globals ",
    "exported ",
    "requires",
];
const DIRECTIVE_RAW_LEADS: &[&str] = &["!", "/", "go:", "export ", "extern ", "line "];
const DIRECTIVE_WORDS: &[&str] = &[
    "lint",
    "jshint",
    "ts-",
    "noqa",
    "nosec",
    "semgrep",
    "sonar",
    "noinspection",
    "pragma",
    "coding:",
    "coding=",
    "fmt:",
    "isort:",
    "mypy:",
    "pyright:",
    "pyre-",
    "yapf:",
    "ruff:",
    "flake8",
    "bandit",
    "no cover",
    "nocover",
    "istanbul",
    "c8 ",
    "v8 ",
    "prettier-",
    "biome-",
    "deno-",
    "dprint-",
    "rome-",
    "webpack",
    "vite-",
    "__pure__",
    "__no_side_effects__",
    "__inline__",
    "@preserve",
    "@license",
    "sourcemappingurl",
    "sourceurl",
    "+build",
    "cgo",
    "clang-",
    "cppcheck",
    "coverity",
    "iwyu",
    "fallthrough",
    "fall through",
    "fall-through",
    "fallthru",
    "fall thru",
    "shellcheck",
    "psscriptanalyzer",
    "suppress",
    "jscs",
    "checkstyle",
    "spotbugs",
    "findbugs",
    "nopmd",
    "codeql",
    "lgtm",
    "gitleaks",
    "trufflehog",
    "detect-secrets",
    "allowlist",
    "vim:",
    "vi:",
    " ex:",
    "-*-",
    "code generated",
    "do not edit",
    "rubocop",
    "swiftlint",
    "resharper",
    "@ts-",
    "@type",
    "@typedef",
    "@template",
    "@satisfies",
    "@import",
    "@callback",
    "@overload",
    "@enum",
    "@this",
    "@implements",
    "@extends",
    "@augments",
    "@jsx",
    "@flow",
    "@noflow",
    "@generated",
    "compdef",
    "autoload",
    "output:",
];

fn is_directive_comment(body: &str, spec: &LexSpec) -> bool {
    if spec.rust_docs && (body.starts_with('/') || body.starts_with('!') || body.starts_with('*')) {
        return true;
    }
    if DIRECTIVE_RAW_LEADS
        .iter()
        .any(|lead| body.starts_with(lead))
    {
        return true;
    }
    let lower = body.to_lowercase();
    let lead = lower.trim_start_matches(|c| is_space(Some(c)) || c == '*' || c == '/');
    if DIRECTIVE_LEADS.iter().any(|word| lead.starts_with(word)) {
        return true;
    }
    if DIRECTIVE_WORDS.iter().any(|word| lower.contains(word)) {
        return true;
    }
    lower.contains('@') && lower.contains('{')
}

fn directive_marker(body: &str, spec: &LexSpec) -> String {
    if !is_directive_comment(body, spec) {
        return String::new();
    }
    let hex: String = body.bytes().map(|b| format!("{b:02x}")).collect();
    format!(" \u{1}{hex}\u{1} ")
}

fn ends_with_continuation(code: &[char]) -> bool {
    let mut end = code.len();
    while end > 0 && is_space(Some(code[end - 1])) {
        end -= 1;
    }
    end > 0 && code[end - 1] == '\\'
}

fn next_special(text: &[char], i: usize, special: impl Fn(char) -> bool) -> usize {
    (i..text.len())
        .find(|&j| special(text[j]))
        .unwrap_or(text.len())
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Code,
    Line,
    Block,
    Str,
}

struct Lx<'a> {
    text: &'a [char],
    spec: &'a LexSpec,
    specials: Vec<char>,
    lines: Vec<String>,
    code: Vec<char>,
    state: State,
    quote: char,
    string_body: Vec<char>,
    comment_start: usize,
    tail: Vec<char>,
}

impl Lx<'_> {
    fn append(&mut self, piece: &[char]) {
        self.code.extend_from_slice(piece);
        self.tail.extend_from_slice(piece);
        let n = self.tail.len();
        if n > 2 {
            self.tail.drain(..n - 2);
        }
    }

    fn end_comment(&mut self, end: usize) {
        let marker = directive_marker(&slice(self.text, self.comment_start, end), self.spec);
        if !marker.is_empty() {
            self.append(&chars(&marker));
        }
    }

    fn push_line(&mut self) {
        self.lines.push(self.code.iter().collect());
        self.code.clear();
        self.tail.clear();
    }

    fn end_line(&mut self) -> bool {
        if ends_with_continuation(&self.code) {
            return false;
        }
        self.push_line();
        true
    }

    fn comment_continues(&self, end: usize) -> bool {
        trim_end(&slice(self.text, self.comment_start, end)).ends_with('\\')
    }

    fn newline(&mut self, i: usize) -> Option<usize> {
        if self.state == State::Str {
            return None;
        }
        if self.state == State::Line {
            if self.comment_continues(i) {
                return None;
            }
            self.end_comment(i);
            self.state = State::Code;
        }
        if self.state == State::Block {
            self.push_line();
        } else if !self.end_line() {
            return None;
        }
        Some(
            if self.text[i] == '\r' && at(self.text, i + 1) == Some('\n') {
                i + 1
            } else {
                i
            },
        )
    }

    fn line_comment(&mut self, i: usize) -> Option<usize> {
        Some(next_special(self.text, i, |c| c == '\n' || c == '\r') - 1)
    }

    fn block_comment(&mut self, i: usize) -> Option<usize> {
        let text = self.text;
        let ch = text[i];
        if ch != '*' && ch != '/' {
            return Some(next_special(text, i + 1, |c| matches!(c, '\n' | '\r' | '*' | '/')) - 1);
        }
        if ch == '*' && at(text, i + 1) == Some('/') {
            self.end_comment(i);
            self.state = State::Code;
            self.append(&[' ']);
            return Some(i + 1);
        }
        if ch == '/' && at(text, i + 1) == Some('*') {
            return None;
        }
        Some(i)
    }

    fn string(&mut self, i: usize) -> Option<usize> {
        let text = self.text;
        let quote = self.quote;
        let ch = text[i];
        if ch != '\\' && ch != quote {
            let end = next_special(text, i + 1, |c| {
                matches!(c, '\n' | '\r' | '\\') || c == quote
            });
            self.append(&text[i..end]);
            self.string_body.extend_from_slice(&text[i..end]);
            return Some(end - 1);
        }
        self.append(&[ch]);
        if ch == '\\' {
            let next = at(text, i + 1);
            match next {
                None | Some('\n' | '\r') => return None,
                Some(n) => self.append(&[n]),
            }
            return Some(i + 1);
        }
        if self.spec.no_dollar_in_strings && self.string_body.contains(&'$') {
            return None;
        }
        self.state = State::Code;
        Some(i)
    }

    fn comment_start(&mut self, i: usize) -> Option<usize> {
        let text = self.text;
        let ch = text[i];
        let spec = self.spec;
        if spec.line_comment == "//" && ch == '/' && at(text, i + 1) == Some('/') {
            self.state = State::Line;
            self.comment_start = i + 2;
            return Some(i + 1);
        }
        if spec.line_comment == "#" && ch == '#' {
            self.state = State::Line;
            self.comment_start = i + 1;
            return Some(i);
        }
        if spec.block_comment && ch == '/' && at(text, i + 1) == Some('*') {
            self.state = State::Block;
            self.comment_start = i + 2;
            return Some(i + 1);
        }
        None
    }

    fn string_start(&mut self, i: usize) -> Option<usize> {
        let text = self.text;
        let ch = text[i];
        if self.spec.triple_quotes && at(text, i + 1) == Some(ch) && at(text, i + 2) == Some(ch) {
            return None;
        }
        if string_prefix_is_unsafe(&self.tail, self.spec) {
            return None;
        }
        self.state = State::Str;
        self.quote = ch;
        self.string_body.clear();
        self.append(&[ch]);
        Some(i)
    }

    fn code_step(&mut self, i: usize) -> Option<usize> {
        let text = self.text;
        let spec = self.spec;
        let ch = text[i];
        if !self.specials.contains(&ch) {
            let specials = std::mem::take(&mut self.specials);
            let end = next_special(text, i + 1, |c| specials.contains(&c));
            self.specials = specials;
            self.append(&text[i..end]);
            return Some(end - 1);
        }
        if let Some(next) = self.comment_start(i) {
            return Some(next);
        }
        if spec.forbidden_code.contains(ch) {
            return None;
        }
        if starts_jsx(spec, text, i) {
            return None;
        }
        if ch == '\'' && spec.rust_chars {
            return Some(match rust_char_end(text, i) {
                Some(end) => {
                    self.append(&text[i..=end]);
                    end
                }
                None => {
                    self.append(&[ch]);
                    i
                }
            });
        }
        if spec.quotes.contains(ch) {
            return self.string_start(i);
        }
        self.append(&[ch]);
        Some(i)
    }

    fn finish(mut self) -> Option<Vec<String>> {
        if self.state == State::Str || self.state == State::Block {
            return None;
        }
        if self.state == State::Line {
            if self.comment_continues(self.text.len()) {
                return None;
            }
            self.end_comment(self.text.len());
        }
        self.end_line().then_some(self.lines)
    }
}

fn starts_jsx(spec: &LexSpec, text: &[char], i: usize) -> bool {
    let ch = text[i];
    let next = at(text, i + 1);
    if spec.jsx == Some(true) && ch == '<' {
        return is_letter(next) || matches!(next, Some('/' | '>' | '!'));
    }
    spec.jsx.is_some() && ch == '-' && next == Some('-') && at(text, i + 2) == Some('>')
}

fn code_specials(spec: &LexSpec) -> Vec<char> {
    let mut out = vec!['\n', '\r', '/'];
    if spec.line_comment == "#" {
        out.push('#');
    }
    out.extend(spec.quotes.chars());
    out.extend(spec.forbidden_code.chars());
    if spec.jsx.is_some() {
        out.extend(['<', '-']);
    }
    if spec.rust_chars {
        out.push('\'');
    }
    out
}

fn lex_code_lines(text: &str, spec: &LexSpec) -> Option<Vec<String>> {
    let text = chars(text);
    let mut lx = Lx {
        text: &text,
        spec,
        specials: code_specials(spec),
        lines: Vec::new(),
        code: Vec::new(),
        state: State::Code,
        quote: '\0',
        string_body: Vec::new(),
        comment_start: 0,
        tail: Vec::new(),
    };
    if spec.jsx.is_some() && starts_at(&text, 0, "#!") {
        lx.state = State::Line;
    }
    let mut i = 0;
    while i < text.len() {
        let ch = text[i];
        let next = if ch == '\n' || ch == '\r' {
            lx.newline(i)
        } else {
            match lx.state {
                State::Code => lx.code_step(i),
                State::Line => lx.line_comment(i),
                State::Block => lx.block_comment(i),
                State::Str => lx.string(i),
            }
        }?;
        i = next + 1;
    }
    lx.finish()
}

fn normalize_code_line(line: &str, spec: &LexSpec) -> String {
    let line = chars(line);
    let mut out: Vec<char> = Vec::new();
    let mut pending_space = false;
    let mut quote: Option<char> = None;
    let mut indent = String::new();
    let mut leading = true;
    let mut i = 0;
    while i < line.len() {
        let ch = line[i];
        if let Some(q) = quote {
            out.push(ch);
            if ch == '\\' && i + 1 < line.len() {
                i += 1;
                out.push(line[i]);
            } else if ch == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if is_space(Some(ch)) {
            if leading {
                indent.push(ch);
            } else {
                pending_space = true;
            }
            i += 1;
            continue;
        }
        leading = false;
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        if ch == '\'' && spec.rust_chars {
            match rust_char_end(&line, i) {
                Some(end) => {
                    out.extend_from_slice(&line[i..=end]);
                    i = end;
                }
                None => out.push(ch),
            }
            i += 1;
            continue;
        }
        if spec.quotes.contains(ch) {
            quote = Some(ch);
        }
        out.push(ch);
        i += 1;
    }
    if out.is_empty() {
        return String::new();
    }
    let out: String = out.into_iter().collect();
    if spec.indent_sensitive {
        format!("{indent}\u{0}{out}")
    } else {
        out
    }
}

fn has_space_after_continuation(line: &str) -> bool {
    let line = chars(line);
    let mut end = line.len();
    while end > 0 && is_space(Some(line[end - 1])) {
        end -= 1;
    }
    end < line.len() && end > 0 && line[end - 1] == '\\'
}

fn code_signature(text: &str, spec: &LexSpec) -> Option<Vec<String>> {
    let lines = match spec.lexer {
        Some(lexer) => lexer(text),
        None => lex_code_lines(text, spec),
    }?;
    let mut signature = Vec::new();
    for line in lines {
        if has_space_after_continuation(&line) {
            return None;
        }
        let normalized = match spec.normalize {
            Some(normalize) => normalize(&line)?,
            None => normalize_code_line(&line, spec),
        };
        if !normalized.is_empty() {
            signature.push(normalized);
        }
    }
    Some(signature)
}

fn has_unicode_line_terminator(text: &str) -> bool {
    text.contains(['\u{85}', '\u{2028}', '\u{2029}'])
}

pub fn is_trivial_edit(old_string: &str, new_string: &str, spec: &LexSpec) -> bool {
    if has_unicode_line_terminator(old_string) || has_unicode_line_terminator(new_string) {
        return false;
    }
    if spec.line_comment == "//" && (old_string.contains("??/") || new_string.contains("??/")) {
        return false;
    }
    let Some(before) = code_signature(old_string, spec) else {
        return false;
    };
    code_signature(new_string, spec) == Some(before)
}

pub const BLANK_SPEC: LexSpec = LexSpec {
    line_comment: "",
    block_comment: false,
    quotes: "",
    indent_sensitive: false,
    flavor: "",
    forbidden_code: "",
    jsx: None,
    rust_chars: false,
    raw_prefixes: "",
    rust_docs: false,
    triple_quotes: false,
    f_strings: false,
    no_dollar_in_strings: false,
    lexer: None,
    normalize: None,
    starts_fresh: None,
};

fn is_line_start(text: &[char], i: usize) -> bool {
    i == 0 || is_newline(before(text, i))
}

pub fn hash_starts_comment(text: &[char], i: usize) -> Option<bool> {
    if is_line_start(text, i) {
        return Some(true);
    }
    match before(text, i) {
        Some(' ' | '\t' | ';') => Some(true),
        Some('(' | ')' | '|' | '&' | '<' | '>') => None,
        _ => Some(false),
    }
}

fn sh_double_quote_end(text: &[char], i: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < text.len() {
        let ch = text[j];
        if ch == '"' {
            return Some(j);
        }
        if matches!(ch, '\n' | '\r' | '`') {
            return None;
        }
        if ch == '\\' {
            if j + 1 >= text.len() || is_newline(at(text, j + 1)) {
                return None;
            }
            j += 1;
        } else if ch == '$' && at(text, j + 1) == Some('(') {
            return None;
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

pub fn has_lone_carriage_return(text: &[char]) -> bool {
    text.iter()
        .enumerate()
        .any(|(i, &c)| c == '\r' && at(text, i + 1) != Some('\n'))
}

struct ShellLx<'a> {
    text: &'a [char],
    code: String,
    lines: Vec<String>,
    block: bool,
    block_start: usize,
}

impl ShellLx<'_> {
    fn push_line(&mut self, i: usize) -> usize {
        self.lines.push(std::mem::take(&mut self.code));
        if self.text[i] == '\r' && at(self.text, i + 1) == Some('\n') {
            i + 1
        } else {
            i
        }
    }

    fn escaped_pair(&mut self, i: usize) -> Option<usize> {
        let next = at(self.text, i + 1)?;
        if next == '\n' || next == '\r' {
            return None;
        }
        self.code.push(self.text[i]);
        self.code.push(next);
        Some(i + 1)
    }

    fn quoted_span(&mut self, i: usize, end: Option<usize>) -> Option<usize> {
        let end = end?;
        self.code.push_str(&slice(self.text, i, end + 1));
        Some(end)
    }

    fn line_comment(&mut self, i: usize) -> Option<usize> {
        let mut end = i;
        while end + 1 < self.text.len() && !is_newline(at(self.text, end + 1)) {
            end += 1;
        }
        self.code.push_str(&directive_marker(
            &slice(self.text, i + 1, end + 1),
            &BLANK_SPEC,
        ));
        Some(end)
    }

    fn sh_single_quoted(&mut self, i: usize) -> Option<usize> {
        if before(self.text, i) == Some('$') {
            return None;
        }
        let end = find_char(self.text, '\'', i + 1)?;
        let body = slice(self.text, i, end + 1);
        if body.contains(['\n', '\r']) {
            return None;
        }
        self.code.push_str(&body);
        Some(end)
    }

    fn sh_hash(&mut self, i: usize) -> Option<usize> {
        if !hash_starts_comment(self.text, i)? {
            self.code.push('#');
            return Some(i);
        }
        self.line_comment(i)
    }

    fn sh_step(&mut self, i: usize) -> Option<usize> {
        match self.text[i] {
            '\\' => self.escaped_pair(i),
            '\'' => self.sh_single_quoted(i),
            '"' => {
                let end = sh_double_quote_end(self.text, i);
                self.quoted_span(i, end)
            }
            '#' => self.sh_hash(i),
            ch => {
                self.code.push(ch);
                Some(i)
            }
        }
    }

    fn ps_block_comment(&mut self, i: usize) -> Option<usize> {
        let text = self.text;
        if text[i] == '<' && at(text, i + 1) == Some('#') {
            return None;
        }
        if text[i] == '#' && at(text, i + 1) == Some('>') {
            self.block = false;
            let marker = directive_marker(&slice(text, self.block_start, i), &BLANK_SPEC);
            self.code
                .push_str(if marker.is_empty() { " " } else { &marker });
            return Some(i + 1);
        }
        Some(i)
    }

    fn ps_token(&mut self, i: usize) -> Option<usize> {
        let text = self.text;
        let ch = text[i];
        if ch == '`' {
            return self.escaped_pair(i);
        }
        if ch == '\'' || ch == '"' {
            let end = ps_quote_end(text, i);
            return self.quoted_span(i, end);
        }
        if ch == '<' && at(text, i + 1) == Some('#') {
            if !ps_hash_starts_comment(text, i) {
                return None;
            }
            self.block = true;
            self.block_start = i + 2;
            return Some(i + 1);
        }
        if ch == '#' {
            if !ps_hash_starts_comment(text, i) {
                return None;
            }
            return self.line_comment(i);
        }
        self.code.push(ch);
        Some(i)
    }
}

fn shell_lines<'a>(
    text: &'a [char],
    step: fn(&mut ShellLx<'a>, usize) -> Option<usize>,
) -> Option<ShellLx<'a>> {
    let mut lx = ShellLx {
        text,
        code: String::new(),
        lines: Vec::new(),
        block: false,
        block_start: 0,
    };
    let mut i = 0;
    while i < text.len() {
        let ch = text[i];
        i = if ch == '\n' || ch == '\r' {
            lx.push_line(i)
        } else {
            step(&mut lx, i)?
        };
        i += 1;
    }
    Some(lx)
}

pub fn sh_code_lines(text: &str) -> Option<Vec<String>> {
    let t = chars(text);
    if text.contains("<<") || text.contains('`') || has_lone_carriage_return(&t) {
        return None;
    }
    let mut lx = shell_lines(&t, ShellLx::sh_step)?;
    lx.lines.push(lx.code);
    Some(lx.lines)
}

pub fn ps_hash_starts_comment(text: &[char], i: usize) -> bool {
    is_line_start(text, i) || matches!(before(text, i), Some(' ' | '\t' | ';'))
}

fn ps_quote_end(text: &[char], i: usize) -> Option<usize> {
    let quote = text[i];
    let mut j = i + 1;
    while j < text.len() {
        let ch = text[j];
        if ch == '\n' || ch == '\r' {
            return None;
        }
        if quote == '"' && ch == '`' {
            if j + 1 >= text.len() || is_newline(at(text, j + 1)) {
                return None;
            }
            j += 1;
        } else if quote == '"' && ch == '$' && at(text, j + 1) == Some('(') {
            return None;
        } else if ch == quote {
            if at(text, j + 1) != Some(quote) {
                return Some(j);
            }
            j += 1;
        }
        j += 1;
    }
    None
}

pub fn ps_code_lines(text: &str) -> Option<Vec<String>> {
    if text.contains("@\"") || text.contains("@'") || text.contains(PS_SMART_QUOTES) {
        return None;
    }
    let t = chars(text);
    let mut lx = shell_lines(&t, |lx, i| {
        if lx.block {
            lx.ps_block_comment(i)
        } else {
            lx.ps_token(i)
        }
    })?;
    if lx.block {
        return None;
    }
    lx.lines.push(lx.code);
    Some(lx.lines)
}

pub fn split_lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                out.push(&text[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = i;
            }
            b'\n' => {
                out.push(&text[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    out.push(&text[start..]);
    out
}

pub fn batch_code_lines(text: &str) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    for raw in split_lines(text) {
        if raw.ends_with('^') {
            return None;
        }
        let line = chars(raw);
        let mut start = 0;
        while is_blank(at(&line, start)) {
            start += 1;
        }
        if at(&line, start) == Some('@') {
            start += 1;
        }
        while is_blank(at(&line, start)) {
            start += 1;
        }
        let word = slice(&line, start, start + 3).to_lowercase();
        let after = at(&line, start + 3);
        if word == "rem" && (after.is_none() || is_blank(after)) {
            if raw.contains(['%', '^', '&', '|', '<', '>', '(', ')']) {
                return None;
            }
            lines.push(directive_marker(
                &slice(&line, start + 4, line.len()),
                &BLANK_SPEC,
            ));
        } else {
            lines.push(if js_trim(raw).is_empty() {
                String::new()
            } else {
                raw.to_string()
            });
        }
    }
    Some(lines)
}

pub fn normalize_shell_line(line: &str, escape: char) -> Option<String> {
    let line = chars(line);
    let mut out = String::new();
    let mut pending_space = false;
    let mut i = 0;
    while i < line.len() {
        let ch = line[i];
        if is_blank(Some(ch)) {
            pending_space = true;
            i += 1;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        if ch == escape && i + 1 < line.len() {
            out.push(ch);
            i += 1;
            out.push(line[i]);
        } else if ch == '\'' || ch == '"' {
            let end = if escape == '`' {
                ps_quote_end(&line, i)
            } else if ch == '\'' {
                find_char(&line, '\'', i + 1)
            } else {
                sh_double_quote_end(&line, i)
            }?;
            out.push_str(&slice(&line, i, end + 1));
            i = end;
        } else {
            out.push(ch);
        }
        i += 1;
    }
    Some(out)
}
