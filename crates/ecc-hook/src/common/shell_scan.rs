use crate::common::js::is_js_space;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exceeded;

type R<T> = Result<T, Exceeded>;

#[derive(Debug, Clone)]
pub struct Budget {
    remaining: i64,
    quota: Option<u64>,
    spent: u64,
}

impl Budget {
    pub fn new(length: usize) -> Budget {
        Budget {
            remaining: 24 * (length as i64 + 1) + 4096,
            quota: None,
            spent: 0,
        }
    }

    pub fn with_quota(length: usize, quota: u64) -> Budget {
        Budget {
            quota: Some(quota),
            ..Budget::new(length)
        }
    }

    pub fn spent(&self) -> u64 {
        self.spent
    }

    pub fn spend(&mut self, amount: usize) -> R<()> {
        self.spent += amount as u64;
        if self.quota.is_some_and(|quota| self.spent > quota) {
            return Err(Exceeded);
        }
        self.remaining -= amount as i64;
        if self.remaining < 0 {
            return Err(Exceeded);
        }
        Ok(())
    }
}

pub(crate) fn at(s: &[char], i: usize) -> Option<char> {
    s.get(i).copied()
}

pub(crate) fn slice(s: &[char], start: usize, end: usize) -> String {
    let end = end.min(s.len());
    s[start.min(end)..end].iter().collect()
}

pub(crate) fn len(s: &str) -> usize {
    s.chars().count()
}

fn starts_with_at(s: &[char], i: usize, prefix: &str) -> bool {
    prefix
        .chars()
        .enumerate()
        .all(|(k, c)| at(s, i + k) == Some(c))
}

fn in_set(c: Option<char>, set: &str) -> bool {
    c.is_some_and(|c| set.contains(c))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quote {
    Single,
    Double,
    Ansi,
}

fn continuation_end(s: &[char], i: usize) -> usize {
    if at(s, i) != Some('\\') {
        return i;
    }
    if at(s, i + 1) == Some('\n') {
        return i + 2;
    }
    if at(s, i + 1) == Some('\r') && at(s, i + 2) == Some('\n') {
        return i + 3;
    }
    i
}

fn skip_comment(s: &[char], start: usize, b: &mut Budget) -> R<usize> {
    let mut i = start;
    while i < s.len() && s[i] != '\n' {
        b.spend(1)?;
        i += 1;
    }
    Ok(i)
}

fn skip_delimiter_blanks(s: &[char], start: usize, b: &mut Budget) -> R<usize> {
    let mut i = start;
    while i < s.len() {
        b.spend(1)?;
        if matches!(s[i], ' ' | '\t' | '\r') {
            i += 1;
            continue;
        }
        let continued = continuation_end(s, i);
        if continued == i {
            break;
        }
        i = continued;
    }
    Ok(i)
}

#[derive(Default)]
struct DelimiterWord {
    value: String,
    quote: Option<Quote>,
    began: bool,
    quoted: bool,
}

fn delimiter_escape(s: &[char], i: usize, word: &mut DelimiterWord) -> usize {
    let continued = continuation_end(s, i);
    if continued != i {
        return continued - 1;
    }
    word.began = true;
    word.quoted = true;
    let Some(next) = at(s, i + 1) else {
        word.value.push('\\');
        return i;
    };
    if word.quote == Some(Quote::Double) && !"\"$`\\".contains(next) {
        word.value.push('\\');
    }
    word.value.push(next);
    i + 1
}

fn read_delimiter_word(s: &[char], start: usize, b: &mut Budget) -> R<(DelimiterWord, usize)> {
    let mut word = DelimiterWord::default();
    let mut i = start;
    while i < s.len() {
        b.spend(1)?;
        let c = s[i];
        if word.quote == Some(Quote::Single) {
            if c == '\'' {
                word.quote = None;
            } else {
                word.value.push(c);
            }
            i += 1;
            continue;
        }
        if c == '\\' {
            i = delimiter_escape(s, i, &mut word) + 1;
            continue;
        }
        if word.quote == Some(Quote::Double) {
            if c == '"' {
                word.quote = None;
            } else {
                word.value.push(c);
            }
            i += 1;
            continue;
        }
        if c == '\'' || c == '"' {
            word.quote = Some(if c == '\'' {
                Quote::Single
            } else {
                Quote::Double
            });
            word.began = true;
            word.quoted = true;
            i += 1;
            continue;
        }
        if is_js_space(c) || ";|&()<>".contains(c) || (!word.began && c == '#') {
            break;
        }
        word.began = true;
        word.value.push(c);
        i += 1;
    }
    Ok((word, i))
}

#[derive(Debug, Clone)]
struct Delimiter {
    operator: &'static str,
    value: String,
    quoted: bool,
    end: usize,
}

fn heredoc_delimiter(s: &[char], start: usize, b: &mut Budget) -> R<Option<Delimiter>> {
    if !starts_with_at(s, start, "<<") || at(s, start + 2) == Some('<') {
        return Ok(None);
    }
    let operator = if at(s, start + 2) == Some('-') {
        "<<-"
    } else {
        "<<"
    };
    let blanks = skip_delimiter_blanks(s, start + operator.len(), b)?;
    let (word, end) = read_delimiter_word(s, blanks, b)?;
    Ok(word.began.then_some(Delimiter {
        operator,
        value: word.value,
        quoted: word.quoted,
        end,
    }))
}

fn heredoc_line(s: &[char], start: usize, join: bool, b: &mut Budget) -> R<(String, bool, usize)> {
    let mut text = String::new();
    let mut i = start;
    let mut fragment = start;
    while i < s.len() && s[i] != '\n' {
        b.spend(1)?;
        if join && s[i] == '\\' {
            let continued = continuation_end(s, i);
            if continued != i {
                b.spend(i - fragment + 1)?;
                text.push_str(&slice(s, fragment, i));
                i = continued;
                fragment = i;
                continue;
            }
            if i + 1 < s.len() {
                i += 2;
                continue;
            }
        }
        i += 1;
    }
    b.spend(3 * (i.saturating_sub(start) + 1))?;
    text.push_str(&slice(s, fragment, i));
    let newline = i < s.len();
    Ok((text, newline, if newline { i + 1 } else { i }))
}

fn heredoc_body(
    s: &[char],
    start: usize,
    operator: &str,
    delimiter: &str,
    quoted: bool,
    b: &mut Budget,
) -> R<(String, usize)> {
    let mut body = String::new();
    let mut length = 0;
    let mut i = start;
    while i < s.len() {
        let (line, newline, end) = heredoc_line(s, i, !quoted, b)?;
        b.spend(2 * (len(&line) + 1))?;
        let text = if operator == "<<-" {
            line.trim_start_matches('\t')
        } else {
            line.as_str()
        };
        i = end;
        if text.strip_suffix('\r').unwrap_or(text) == delimiter {
            break;
        }
        body.push_str(text);
        length += len(text);
        if newline {
            body.push('\n');
            length += 1;
        }
    }
    b.spend(length + 1)?;
    Ok((body, i))
}

fn legacy_region(s: &[char], start: usize, b: &mut Budget) -> R<(String, usize)> {
    let mut decoded = String::new();
    let mut count = 0;
    let mut i = start + 1;
    while i < s.len() {
        b.spend(1)?;
        let c = s[i];
        if c == '`' {
            break;
        }
        if c == '\\' && in_set(at(s, i + 1), "$`\\\n") {
            i += 1;
            if s[i] != '\n' {
                decoded.push(s[i]);
                count += 1;
            }
        } else {
            decoded.push(c);
            count += 1;
        }
        i += 1;
    }
    b.spend(count + 1)?;
    Ok((decoded, if i < s.len() { i + 1 } else { i }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CasePhase {
    Subject,
    In,
    Pattern,
    Body,
}

struct Frame {
    quote: Option<Quote>,
    depth: i64,
    cases: Vec<CasePhase>,
    word: String,
    quoted_word: bool,
    command_start: bool,
    heredocs: Vec<Delimiter>,
}

impl Frame {
    fn new() -> Frame {
        Frame {
            quote: None,
            depth: 1,
            cases: Vec::new(),
            word: String::new(),
            quoted_word: false,
            command_start: true,
            heredocs: Vec::new(),
        }
    }

    fn end_word(&mut self) {
        if self.word.is_empty() {
            return;
        }
        let phase = self.cases.last().copied();
        if !self.quoted_word
            && self.word == "esac"
            && (self.command_start || phase == Some(CasePhase::Pattern))
        {
            self.cases.pop();
        } else if !self.quoted_word && self.word == "case" && self.command_start {
            self.cases.push(CasePhase::Subject);
        } else if phase == Some(CasePhase::Subject) {
            self.set_phase(CasePhase::In);
        } else if !self.quoted_word && self.word == "in" && phase == Some(CasePhase::In) {
            self.set_phase(CasePhase::Pattern);
        }
        self.command_start = false;
        self.word.clear();
        self.quoted_word = false;
    }

    fn set_phase(&mut self, phase: CasePhase) {
        if let Some(last) = self.cases.last_mut() {
            *last = phase;
        }
    }
}

fn top(stack: &mut [Frame]) -> &mut Frame {
    let last = stack.len() - 1;
    &mut stack[last]
}

fn region_quoted_end(state: &mut Frame, s: &[char], i: usize) -> usize {
    let c = s[i];
    if state.quote == Some(Quote::Ansi) && c == '\\' && i + 1 < s.len() {
        return i + 1;
    }
    if c == '\'' {
        state.quote = None;
    }
    i
}

fn region_substitution(
    stack: &mut Vec<Frame>,
    s: &[char],
    i: usize,
    b: &mut Budget,
) -> R<Option<usize>> {
    let c = s[i];
    let state = top(stack);
    if c == '\\' {
        if let Some(next) = at(s, i + 1) {
            state.word.push(next);
        }
        state.quoted_word = true;
        return Ok(Some(i + 1));
    }
    if c == '$' && at(s, i + 1) == Some('(') {
        state.word.push_str("$()");
        state.quoted_word = true;
        stack.push(Frame::new());
        return Ok(Some(i + 1));
    }
    if c == '`' {
        let (_, end) = legacy_region(s, i, b)?;
        state.word.push('`');
        state.quoted_word = true;
        return Ok(Some(end - 1));
    }
    Ok(None)
}

fn open_region_quote(state: &mut Frame, s: &[char], i: usize) -> Option<usize> {
    let c = s[i];
    if c == '$' && at(s, i + 1) == Some('\'') {
        state.quote = Some(Quote::Ansi);
        state.word.push_str("$'");
        state.quoted_word = true;
        return Some(i + 1);
    }
    if c == '"' || c == '\'' {
        state.quote = Some(if c == '"' {
            Quote::Double
        } else {
            Quote::Single
        });
        state.word.push(c);
        state.quoted_word = true;
        return Some(i);
    }
    None
}

fn region_heredoc_operator(
    state: &mut Frame,
    s: &[char],
    i: usize,
    b: &mut Budget,
) -> R<Option<usize>> {
    if s[i] != '<' {
        return Ok(None);
    }
    if starts_with_at(s, i, "<<<") {
        state.end_word();
        return Ok(Some(i + 2));
    }
    if at(s, i + 1) == Some('<') && at(s, i + 2) != Some('<') {
        state.end_word();
        if let Some(delimiter) = heredoc_delimiter(s, i, b)? {
            let end = delimiter.end;
            state.heredocs.push(delimiter);
            return Ok(Some(end - 1));
        }
    }
    Ok(None)
}

fn region_heredoc_bodies(state: &mut Frame, s: &[char], i: usize, b: &mut Budget) -> R<usize> {
    state.end_word();
    let mut next = i + 1;
    for redirect in std::mem::take(&mut state.heredocs) {
        next = heredoc_body(
            s,
            next,
            redirect.operator,
            &redirect.value,
            redirect.quoted,
            b,
        )?
        .1;
    }
    state.command_start = true;
    Ok(next - 1)
}

fn case_phase_step(state: &mut Frame, s: &[char], i: usize) -> Option<usize> {
    let c = s[i];
    let phase = state.cases.last().copied();
    if c == ')' && phase == Some(CasePhase::Pattern) {
        state.set_phase(CasePhase::Body);
        state.command_start = true;
        return Some(i);
    }
    if c == '(' && phase == Some(CasePhase::Pattern) {
        return Some(i);
    }
    if c == ';' && at(s, i + 1) == Some(';') && phase == Some(CasePhase::Body) {
        state.set_phase(CasePhase::Pattern);
        state.command_start = true;
        return Some(i + 1);
    }
    None
}

fn close_region_paren(stack: &mut Vec<Frame>, c: char) -> bool {
    let state = top(stack);
    if ";|&\n".contains(c) {
        state.command_start = true;
    }
    if c == '(' {
        state.depth += 1;
    }
    if c != ')' {
        return false;
    }
    state.depth -= 1;
    if state.depth != 0 {
        return false;
    }
    stack.pop();
    stack.is_empty()
}

fn is_region_break(c: char) -> bool {
    is_js_space(c) || ";|&()".contains(c)
}

fn execution_region(s: &[char], start: usize, b: &mut Budget) -> R<(String, usize)> {
    if s[start] == '`' {
        return legacy_region(s, start, b);
    }
    let from = start + 2;
    let mut stack = vec![Frame::new()];
    let mut i = from;
    while i < s.len() {
        b.spend(1)?;
        let c = s[i];
        let quote = top(&mut stack).quote;
        if matches!(quote, Some(Quote::Single | Quote::Ansi)) {
            i = region_quoted_end(top(&mut stack), s, i) + 1;
            continue;
        }
        if let Some(next) = region_substitution(&mut stack, s, i, b)? {
            i = next + 1;
            continue;
        }
        let state = top(&mut stack);
        if state.quote == Some(Quote::Double) {
            if c == '"' {
                state.quote = None;
            }
            i += 1;
            continue;
        }
        if let Some(next) = open_region_quote(state, s, i) {
            i = next + 1;
            continue;
        }
        if c == '#' && is_region_break(at(s, i.wrapping_sub(1)).unwrap_or(' ')) {
            i = skip_comment(s, i, b)?;
            continue;
        }
        if let Some(next) = region_heredoc_operator(state, s, i, b)? {
            i = next + 1;
            continue;
        }
        if c == '\n' && !state.heredocs.is_empty() {
            i = region_heredoc_bodies(state, s, i, b)? + 1;
            continue;
        }
        if is_region_break(c) {
            state.end_word();
        } else {
            state.word.push(c);
        }
        if let Some(next) = case_phase_step(state, s, i) {
            i = next + 1;
            continue;
        }
        if close_region_paren(&mut stack, c) {
            b.spend(i - from + 1)?;
            return Ok((slice(s, from, i), i + 1));
        }
        i += 1;
    }
    b.spend(s.len().saturating_sub(from) + 1)?;
    Ok((slice(s, from, s.len()), s.len()))
}

fn has_expansion(s: &[char], i: usize, process_substitution: bool) -> bool {
    let c = at(s, i);
    c == Some('`')
        || (c == Some('$') && at(s, i + 1) == Some('('))
        || (process_substitution && in_set(c, "<>") && at(s, i + 1) == Some('('))
}

fn scan_expansions_chars(s: &[char], b: &mut Budget) -> R<Vec<String>> {
    let mut nested = Vec::new();
    let mut i = 0;
    while i < s.len() {
        b.spend(1)?;
        if s[i] == '\\' && in_set(at(s, i + 1), "$`\\\r\n") {
            let continued = continuation_end(s, i);
            i = if continued != i { continued } else { i + 2 };
            continue;
        }
        if has_expansion(s, i, false) {
            let (text, end) = execution_region(s, i, b)?;
            nested.push(text);
            i = end;
        } else {
            i += 1;
        }
    }
    Ok(nested)
}

pub fn scan_expansions(input: &str, b: &mut Budget) -> R<Vec<String>> {
    let chars: Vec<char> = input.chars().collect();
    scan_expansions_chars(&chars, b)
}

const COMPOUND_KEYWORDS: [&str; 11] = [
    "if", "then", "elif", "else", "while", "until", "do", "case", "for", "select", "function",
];

#[derive(Debug, Clone, Default)]
pub struct Word {
    pub value: String,
    pub start: usize,
    pub end: usize,
    pub raw: String,
    pub quoted: bool,
    pub literal: bool,
    pub dynamic: bool,
}

#[derive(Debug, Clone)]
pub struct Redirect {
    pub operator: String,
    pub word: Word,
    pub body: String,
    pub fd: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Command {
    pub words: Vec<Word>,
    pub redirects: Vec<Redirect>,
    pub pipe_from: Option<usize>,
    pub nested: Vec<String>,
    pub scope: usize,
    pub pipe_to: bool,
    pub background: bool,
    pub closed_scope: Option<usize>,
    pub scope_exit: Option<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct Scope {
    pub parent: Option<usize>,
    pub isolated: bool,
    pub conditional: bool,
    pub pipeline_last: bool,
    pub body_start: usize,
    pub body: String,
}

pub const ROOT_SCOPE: usize = 0;

#[derive(Debug, Clone, Default)]
pub struct Scan {
    pub arena: Vec<Command>,
    pub commands: Vec<usize>,
    pub nested: Vec<String>,
    pub scopes: Vec<Scope>,
}

impl Scan {
    pub fn command(&self, id: usize) -> &Command {
        &self.arena[id]
    }

    pub fn commands(&self) -> impl Iterator<Item = &Command> {
        self.commands.iter().map(|id| &self.arena[*id])
    }
}

struct Scanner<'a> {
    input: Vec<char>,
    budget: &'a mut Budget,
    scan: Scan,
    pending_heredocs: Vec<(usize, usize)>,
    scope: usize,
    current: usize,
    word: Option<Word>,
    quote: Option<Quote>,
    pending_redirect: Option<String>,
    pending_descriptor: Option<String>,
    i: usize,
}

impl Scanner<'_> {
    fn new_command(&mut self, pipe_from: Option<usize>) -> usize {
        self.scan.arena.push(Command {
            pipe_from,
            scope: self.scope,
            ..Command::default()
        });
        self.scan.arena.len() - 1
    }

    fn cmd(&mut self) -> &mut Command {
        &mut self.scan.arena[self.current]
    }

    fn word(&mut self) -> &mut Word {
        let i = self.i;
        self.word.get_or_insert_with(|| Word {
            start: i,
            end: i,
            literal: true,
            ..Word::default()
        })
    }

    fn at(&self, i: usize) -> Option<char> {
        at(&self.input, i)
    }

    fn flush_word(&mut self) {
        let Some(mut word) = self.word.take() else {
            return;
        };
        word.end = self.i;
        word.raw = slice(&self.input, word.start, self.i);
        if let Some(operator) = self.pending_redirect.take() {
            let heredoc = operator == "<<" || operator == "<<-";
            let fd = self.pending_descriptor.take();
            let current = self.current;
            let redirects = &mut self.cmd().redirects;
            redirects.push(Redirect {
                operator,
                word,
                body: String::new(),
                fd,
            });
            let index = redirects.len() - 1;
            if heredoc {
                self.pending_heredocs.push((current, index));
            }
        } else {
            self.cmd().words.push(word);
        }
    }

    fn flush_command(&mut self, pipe: bool, background: bool) {
        self.flush_word();
        let previous = self.current;
        let scope = self.scope;
        let command = &mut self.scan.arena[previous];
        command.pipe_to = pipe;
        command.background = background;
        let closed = command.closed_scope;
        let keyword = command
            .words
            .first()
            .is_some_and(|w| !w.quoted && COMPOUND_KEYWORDS.contains(&w.value.as_str()));
        let keep = !command.words.is_empty() || !command.redirects.is_empty();
        if let Some(closed) = closed.filter(|_| pipe || background) {
            self.scan.scopes[closed].isolated = true;
            self.scan.scopes[closed].pipeline_last = false;
        }
        if keyword {
            self.scan.scopes[scope].conditional = true;
        }
        if keep {
            self.scan.commands.push(previous);
        }
        self.current = self.new_command(pipe.then_some(previous));
        self.pending_redirect = None;
    }

    fn consume_heredocs(&mut self) -> R<()> {
        for (owner, index) in std::mem::take(&mut self.pending_heredocs) {
            let redirect = &self.scan.arena[owner].redirects[index];
            let operator = redirect.operator.clone();
            let delimiter = redirect.word.value.clone();
            let quoted = redirect.word.quoted;
            let (body, end) = heredoc_body(
                &self.input,
                self.i,
                &operator,
                &delimiter,
                quoted,
                self.budget,
            )?;
            self.i = end;
            if !quoted {
                let chars: Vec<char> = body.chars().collect();
                for text in scan_expansions_chars(&chars, self.budget)? {
                    self.budget.spend(1)?;
                    self.scan.nested.push(text.clone());
                    self.scan.arena[owner].nested.push(text);
                }
            }
            self.scan.arena[owner].redirects[index].body = body;
        }
        Ok(())
    }

    fn scan_quoted_char(&mut self) {
        let c = self.input[self.i];
        if self.quote == Some(Quote::Ansi) && c == '\\' && self.i + 1 < self.input.len() {
            let next = self.input[self.i + 1];
            let word = self.word();
            if next != '\'' && next != '\\' {
                word.value.push(c);
            }
            word.value.push(next);
            self.i += 2;
            return;
        }
        if c == '\'' {
            self.quote = None;
        } else {
            self.word().value.push(c);
        }
        self.i += 1;
    }

    fn scan_double_quoted_char(&mut self, c: char) {
        if c == '"' {
            self.quote = None;
        } else {
            self.word().value.push(c);
        }
        self.i += 1;
    }

    fn scan_escape(&mut self) {
        let next = self.at(self.i + 1);
        let double = self.quote == Some(Quote::Double);
        let word = self.word();
        word.quoted = true;
        let Some(next) = next else {
            word.value.push('\\');
            self.i += 1;
            return;
        };
        if double && !"\"$`\\".contains(next) {
            word.value.push('\\');
        }
        word.value.push(next);
        self.i += 2;
    }

    fn scan_substitution(&mut self) -> R<()> {
        let word = self.word();
        word.literal = false;
        word.dynamic = true;
        let (text, end) = execution_region(&self.input, self.i, self.budget)?;
        self.scan.nested.push(text.clone());
        self.cmd().nested.push(text);
        self.word().value.push('\0');
        self.i = end;
        Ok(())
    }

    fn mark_parameter_expansion(&mut self, c: char) {
        if c == '$'
            && self
                .at(self.i + 1)
                .is_some_and(|n| n.is_ascii_alphanumeric() || "_@*#?$!{-".contains(n))
        {
            self.word().dynamic = true;
        }
    }

    fn open_quote(&mut self, c: char) -> bool {
        if c == '$' && self.at(self.i + 1) == Some('\'') {
            self.word().quoted = true;
            self.quote = Some(Quote::Ansi);
            self.i += 2;
            return true;
        }
        if c == '"' || c == '\'' {
            self.word().quoted = true;
            self.quote = Some(if c == '"' {
                Quote::Double
            } else {
                Quote::Single
            });
            self.i += 1;
            return true;
        }
        false
    }

    fn is_brace_keyword(&self, c: char) -> bool {
        (c == '{' || c == '}')
            && self.word.is_none()
            && self.scan.arena[self.current].words.is_empty()
            && {
                let next = self.at(self.i + 1).unwrap_or(' ');
                is_js_space(next) || ";&|".contains(next)
            }
    }

    fn mark_function_definition(&mut self) {
        self.flush_word();
        let words = &self.scan.arena[self.current].words;
        if words.len() == 1 && !words[0].quoted && is_identifier(&words[0].value) {
            self.scan.scopes[self.scope].conditional = true;
        }
    }

    fn open_scope(&mut self, c: char, incoming_pipe: bool) {
        self.scan.scopes.push(Scope {
            parent: Some(self.scope),
            isolated: c == '(' || incoming_pipe,
            conditional: false,
            pipeline_last: c == '{' && incoming_pipe,
            body_start: self.i + 1,
            body: String::new(),
        });
        self.scope = self.scan.scopes.len() - 1;
        let scope = self.scope;
        self.cmd().scope = scope;
    }

    fn close_scope(&mut self) {
        let closed = self.scope;
        let body_start = self.scan.scopes[closed].body_start;
        self.scan.scopes[closed].body = slice(&self.input, body_start, self.i);
        self.scope = self.scan.scopes[closed].parent.unwrap_or(ROOT_SCOPE);
        let scope = self.scope;
        let command = self.cmd();
        command.scope = scope;
        command.closed_scope = Some(closed);
        let exit = self.new_command(None);
        self.scan.arena[exit].scope_exit = Some(closed);
        self.scan.commands.push(exit);
    }

    fn scan_operator(&mut self, c: char, brace_keyword: bool) -> R<()> {
        let doubled = (c == '&' || c == '|') && self.at(self.i + 1) == Some(c);
        let pipe = c == '|' && !doubled;
        let background = c == '&' && !doubled;
        if doubled {
            self.scan.scopes[self.scope].conditional = true;
        }
        let incoming_pipe = self.scan.arena[self.current].pipe_from.is_some();
        if c == '(' {
            self.mark_function_definition();
        }
        self.flush_command(pipe, background);
        if c == '(' || (brace_keyword && c == '{') {
            self.open_scope(c, incoming_pipe);
        } else if (c == ')' || (brace_keyword && c == '}'))
            && self.scan.scopes[self.scope].parent.is_some()
        {
            self.close_scope();
        }
        self.i += if doubled { 2 } else { 1 };
        if c == '\n' {
            self.consume_heredocs()?;
        }
        Ok(())
    }

    fn drop_descriptor_word(&mut self) -> Option<String> {
        let digits = self
            .word
            .as_ref()
            .is_some_and(|w| !w.value.is_empty() && w.value.chars().all(|c| c.is_ascii_digit()));
        if digits {
            self.word.take().map(|w| w.value)
        } else {
            None
        }
    }

    fn queue_heredoc(&mut self, delimiter: Delimiter) {
        self.drop_descriptor_word();
        self.flush_word();
        let current = self.current;
        let redirects = &mut self.cmd().redirects;
        redirects.push(Redirect {
            operator: delimiter.operator.to_string(),
            word: Word {
                value: delimiter.value,
                quoted: delimiter.quoted,
                ..Word::default()
            },
            body: String::new(),
            fd: None,
        });
        let index = redirects.len() - 1;
        self.pending_heredocs.push((current, index));
        self.i = delimiter.end;
        self.pending_redirect = None;
    }

    fn redirect_operator(&self, c: char) -> String {
        let i = self.i;
        let mut operator = c.to_string();
        if self.at(i + 1) == Some(c) {
            operator.push(c);
        }
        if operator == "<<" && self.at(i + 2) == Some('<') {
            operator = "<<<".to_string();
        } else if operator == "<<" && self.at(i + 2) == Some('-') {
            operator = "<<-".to_string();
        } else if self.at(i + 1) == Some('&') {
            operator.push('&');
        }
        operator
    }

    fn scan_redirect(&mut self, c: char) -> R<()> {
        if c == '<' && self.at(self.i + 1) == Some('<') && self.at(self.i + 2) != Some('<') {
            if let Some(delimiter) = heredoc_delimiter(&self.input, self.i, self.budget)? {
                self.queue_heredoc(delimiter);
                return Ok(());
            }
        }
        let descriptor = self.drop_descriptor_word();
        self.flush_word();
        self.pending_descriptor = descriptor;
        let operator = self.redirect_operator(c);
        self.i += operator.len();
        self.pending_redirect = Some(operator);
        Ok(())
    }

    fn run(&mut self) -> R<()> {
        while self.i < self.input.len() {
            self.budget.spend(1)?;
            if matches!(self.quote, Some(Quote::Single | Quote::Ansi)) {
                self.scan_quoted_char();
                continue;
            }
            let continued = continuation_end(&self.input, self.i);
            if continued != self.i {
                self.i = continued;
                continue;
            }
            let c = self.input[self.i];
            if c == '\\' {
                self.scan_escape();
                continue;
            }
            if has_expansion(&self.input, self.i, self.quote.is_none()) {
                self.scan_substitution()?;
                continue;
            }
            self.mark_parameter_expansion(c);
            if self.quote == Some(Quote::Double) {
                self.scan_double_quoted_char(c);
                continue;
            }
            if self.open_quote(c) {
                continue;
            }
            if c == '#' && self.word.is_none() {
                self.i = skip_comment(&self.input, self.i, self.budget)?;
                continue;
            }
            let brace_keyword = self.is_brace_keyword(c);
            if brace_keyword || "\n;&|()".contains(c) {
                self.scan_operator(c, brace_keyword)?;
                continue;
            }
            if c == '<' || c == '>' {
                self.scan_redirect(c)?;
                continue;
            }
            if is_js_space(c) {
                self.flush_word();
                self.i += 1;
                continue;
            }
            self.word().value.push(c);
            self.i += 1;
        }
        self.flush_command(false, false);
        Ok(())
    }
}

pub(crate) fn is_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn scan_shell(input: &str, budget: &mut Budget) -> R<Scan> {
    let mut scanner = Scanner {
        input: input.chars().collect(),
        budget,
        scan: Scan {
            scopes: vec![Scope::default()],
            ..Scan::default()
        },
        pending_heredocs: Vec::new(),
        scope: ROOT_SCOPE,
        current: 0,
        word: None,
        quote: None,
        pending_redirect: None,
        pending_descriptor: None,
        i: 0,
    };
    scanner.current = scanner.new_command(None);
    scanner.run()?;
    Ok(scanner.scan)
}
