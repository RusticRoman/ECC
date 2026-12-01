use std::collections::HashMap;
use std::sync::OnceLock;

const MAX_CODE_POINT: u32 = 0x10_FFFF;
const BACKTRACK_LIMIT: usize = 10_000_000;
const DIGIT: &[(u32, u32)] = &[(0x30, 0x39)];
const WORD: &[(u32, u32)] = &[(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A)];
const SPACE: &[(u32, u32)] = &[
    (0x09, 0x0D),
    (0x20, 0x20),
    (0xA0, 0xA0),
    (0x1680, 0x1680),
    (0x2000, 0x200A),
    (0x2028, 0x2029),
    (0x202F, 0x202F),
    (0x205F, 0x205F),
    (0x3000, 0x3000),
    (0xFEFF, 0xFEFF),
];
const LINE_TERMINATORS: &[(u32, u32)] = &[(0x0A, 0x0A), (0x0D, 0x0D), (0x2028, 0x2029)];
const WORD_CLASS: &str = r"[0-9A-Z_a-z]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsRegexError {
    Syntax,
    Timeout,
}

enum Engine {
    Plain(regex::Regex),
    Fancy(fancy_regex::Regex),
}

pub struct JsRegex {
    engine: Engine,
}

impl JsRegex {
    pub fn new(source: &str, ignore_case: bool) -> Result<JsRegex, JsRegexError> {
        let chars: Vec<char> = source.chars().collect();
        let (names, capture_count) = scan_groups(&chars)?;
        let mut parser = Parser {
            named: !names.is_empty(),
            names,
            closed: vec![false; capture_count],
            capture_count,
            next_capture: 0,
            s: chars,
            pos: 0,
            ignore_case,
        };
        let node = parser.disjunction()?;
        if parser.pos < parser.s.len() {
            return Err(JsRegexError::Syntax);
        }
        let fancy = needs_fancy(&node);
        let mut pattern = String::new();
        emit(&node, fancy, &mut pattern);
        let engine = if fancy {
            fancy_regex::RegexBuilder::new(&pattern)
                .backtrack_limit(BACKTRACK_LIMIT)
                .build()
                .map(Engine::Fancy)
                .map_err(|_| JsRegexError::Syntax)?
        } else {
            regex::Regex::new(&pattern)
                .map(Engine::Plain)
                .map_err(|_| JsRegexError::Syntax)?
        };
        Ok(JsRegex { engine })
    }

    pub fn is_match(&self, text: &str) -> Result<bool, JsRegexError> {
        match &self.engine {
            Engine::Plain(re) => Ok(re.is_match(text)),
            Engine::Fancy(re) => re.is_match(text).map_err(|_| JsRegexError::Timeout),
        }
    }
}

enum Node {
    Set(Vec<(u32, u32)>),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Capture(Box<Node>),
    Look {
        behind: bool,
        negate: bool,
        child: Box<Node>,
    },
    Start,
    End,
    WordBoundary(bool),
    Backref(usize),
    Repeat {
        child: Box<Node>,
        min: u64,
        max: Option<u64>,
        greedy: bool,
    },
}

enum ClassAtom {
    Char(u32),
    Set(Vec<(u32, u32)>),
}

type Parsed<T> = Result<T, JsRegexError>;

fn scan_groups(s: &[char]) -> Parsed<(Vec<(String, usize)>, usize)> {
    let mut names = Vec::new();
    let mut count = 0;
    let mut i = 0;
    let mut in_class = false;
    while i < s.len() {
        match s[i] {
            '\\' => i += 1,
            '[' if !in_class => in_class = true,
            ']' if in_class => in_class = false,
            '(' if !in_class => {
                if s.get(i + 1) != Some(&'?') {
                    count += 1;
                } else if s.get(i + 2) == Some(&'<') && !matches!(s.get(i + 3), Some('=' | '!')) {
                    let start = i + 3;
                    let end = s[start..]
                        .iter()
                        .position(|c| *c == '>')
                        .map(|p| start + p)
                        .ok_or(JsRegexError::Syntax)?;
                    let name: String = s[start..end].iter().collect();
                    if !valid_group_name(&name) || names.iter().any(|(n, _)| *n == name) {
                        return Err(JsRegexError::Syntax);
                    }
                    count += 1;
                    names.push((name, count));
                }
            }
            _ => {}
        }
        i += 1;
    }
    Ok((names, count))
}

fn valid_group_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c == '$' || c == '_' || c.is_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c == '$' || c == '_' || c == '\u{200c}' || c == '\u{200d}' || c.is_alphanumeric())
}

struct Parser {
    s: Vec<char>,
    pos: usize,
    named: bool,
    names: Vec<(String, usize)>,
    closed: Vec<bool>,
    capture_count: usize,
    next_capture: usize,
    ignore_case: bool,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.s.get(self.pos).copied()
    }

    fn at(&self, offset: usize) -> Option<char> {
        self.s.get(self.pos + offset).copied()
    }

    fn starts_with(&self, text: &str) -> bool {
        text.chars().enumerate().all(|(i, c)| self.at(i) == Some(c))
    }

    fn disjunction(&mut self) -> Parsed<Node> {
        let mut alternatives = vec![self.alternative()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            alternatives.push(self.alternative()?);
        }
        Ok(if alternatives.len() == 1 {
            alternatives.remove(0)
        } else {
            Node::Alt(alternatives)
        })
    }

    fn alternative(&mut self) -> Parsed<Node> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            items.push(self.term()?);
        }
        Ok(Node::Seq(items))
    }

    fn term(&mut self) -> Parsed<Node> {
        match self.peek() {
            Some('^') => {
                self.pos += 1;
                return Ok(Node::Start);
            }
            Some('$') => {
                self.pos += 1;
                return Ok(Node::End);
            }
            Some('\\') if matches!(self.at(1), Some('b' | 'B')) => {
                let boundary = self.at(1) == Some('b');
                self.pos += 2;
                return Ok(Node::WordBoundary(boundary));
            }
            _ => {}
        }
        if self.starts_with("(?<=") || self.starts_with("(?<!") {
            let negate = self.at(3) == Some('!');
            self.pos += 4;
            let child = self.disjunction()?;
            self.expect_close()?;
            return Ok(Node::Look {
                behind: true,
                negate,
                child: Box::new(child),
            });
        }
        let atom = if self.starts_with("(?=") || self.starts_with("(?!") {
            let negate = self.at(2) == Some('!');
            self.pos += 3;
            let child = self.disjunction()?;
            self.expect_close()?;
            Node::Look {
                behind: false,
                negate,
                child: Box::new(child),
            }
        } else {
            self.atom()?
        };
        self.quantified(atom)
    }

    fn quantified(&mut self, atom: Node) -> Parsed<Node> {
        let (min, max) = match self.peek() {
            Some('*') => {
                self.pos += 1;
                (0, None)
            }
            Some('+') => {
                self.pos += 1;
                (1, None)
            }
            Some('?') => {
                self.pos += 1;
                (0, Some(1))
            }
            Some('{') => match self.braced_quantifier() {
                Some((min, max, len)) => {
                    self.pos += len;
                    (min, max)
                }
                None => return Ok(atom),
            },
            _ => return Ok(atom),
        };
        if max.is_some_and(|max| max < min) {
            return Err(JsRegexError::Syntax);
        }
        let greedy = if self.peek() == Some('?') {
            self.pos += 1;
            false
        } else {
            true
        };
        Ok(Node::Repeat {
            child: Box::new(atom),
            min,
            max,
            greedy,
        })
    }

    fn braced_quantifier(&self) -> Option<(u64, Option<u64>, usize)> {
        let mut i = self.pos + 1;
        let min = self.digits(&mut i)?;
        let max = match self.s.get(i) {
            Some('}') => Some(min),
            Some(',') => {
                i += 1;
                if self.s.get(i) == Some(&'}') {
                    None
                } else {
                    Some(self.digits(&mut i)?)
                }
            }
            _ => return None,
        };
        if self.s.get(i) != Some(&'}') {
            return None;
        }
        Some((min, max, i + 1 - self.pos))
    }

    fn digits(&self, i: &mut usize) -> Option<u64> {
        let start = *i;
        let mut value: u64 = 0;
        while let Some(d) = self.s.get(*i).and_then(|c| c.to_digit(10)) {
            value = value.saturating_mul(10).saturating_add(u64::from(d));
            *i += 1;
        }
        (*i > start).then_some(value)
    }

    fn expect_close(&mut self) -> Parsed<()> {
        if self.peek() != Some(')') {
            return Err(JsRegexError::Syntax);
        }
        self.pos += 1;
        Ok(())
    }

    fn atom(&mut self) -> Parsed<Node> {
        let c = self.peek().ok_or(JsRegexError::Syntax)?;
        match c {
            '.' => {
                self.pos += 1;
                Ok(Node::Set(complement(LINE_TERMINATORS)))
            }
            '(' => self.group(),
            '[' => self.class(),
            '\\' => self.atom_escape(),
            '*' | '+' | '?' => Err(JsRegexError::Syntax),
            '{' if self.braced_quantifier().is_some() => Err(JsRegexError::Syntax),
            _ => {
                self.pos += 1;
                Ok(self.literal(c as u32))
            }
        }
    }

    fn literal(&self, c: u32) -> Node {
        Node::Set(self.fold(vec![(c, c)]))
    }

    fn fold(&self, ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
        let ranges = normalize(ranges);
        if self.ignore_case {
            case_closure(ranges)
        } else {
            ranges
        }
    }

    fn group(&mut self) -> Parsed<Node> {
        if self.starts_with("(?:") {
            self.pos += 3;
            let child = self.disjunction()?;
            self.expect_close()?;
            return Ok(child);
        }
        let named = self.starts_with("(?<");
        if self.at(1) == Some('?') && !named {
            return Err(JsRegexError::Syntax);
        }
        if named {
            let end = self.s[self.pos..]
                .iter()
                .position(|c| *c == '>')
                .ok_or(JsRegexError::Syntax)?;
            self.pos += end + 1;
        } else {
            self.pos += 1;
        }
        let index = self.next_capture;
        self.next_capture += 1;
        let child = self.disjunction()?;
        self.expect_close()?;
        if let Some(slot) = self.closed.get_mut(index) {
            *slot = true;
        }
        Ok(Node::Capture(Box::new(child)))
    }

    fn backref(&self, number: usize) -> Node {
        if self.closed.get(number - 1).copied().unwrap_or(false) {
            Node::Backref(number)
        } else {
            Node::Seq(Vec::new())
        }
    }

    fn atom_escape(&mut self) -> Parsed<Node> {
        let c = self.at(1).ok_or(JsRegexError::Syntax)?;
        if ('1'..='9').contains(&c) {
            let mut i = self.pos + 1;
            let number = self.digits(&mut i).unwrap_or(0);
            if number as usize <= self.capture_count {
                self.pos = i;
                return Ok(self.backref(number as usize));
            }
        }
        if c == 'k' && self.named {
            let start = self.pos + 2;
            if self.s.get(start) != Some(&'<') {
                return Err(JsRegexError::Syntax);
            }
            let end = self.s[start..]
                .iter()
                .position(|c| *c == '>')
                .map(|p| start + p)
                .ok_or(JsRegexError::Syntax)?;
            let name: String = self.s[start + 1..end].iter().collect();
            let number = self
                .names
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, number)| *number)
                .ok_or(JsRegexError::Syntax)?;
            self.pos = end + 1;
            return Ok(self.backref(number));
        }
        if c == 'c' && !self.at(2).is_some_and(|l| l.is_ascii_alphabetic()) {
            self.pos += 1;
            return Ok(self.literal('\\' as u32));
        }
        Ok(match self.character_escape(false)? {
            ClassAtom::Char(code) => self.literal(code),
            ClassAtom::Set(ranges) => Node::Set(self.fold(ranges)),
        })
    }

    fn character_escape(&mut self, in_class: bool) -> Parsed<ClassAtom> {
        let c = self.at(1).ok_or(JsRegexError::Syntax)?;
        self.pos += 2;
        let code = match c {
            'd' => return Ok(ClassAtom::Set(DIGIT.to_vec())),
            'D' => return Ok(ClassAtom::Set(complement(DIGIT))),
            's' => return Ok(ClassAtom::Set(SPACE.to_vec())),
            'S' => return Ok(ClassAtom::Set(complement(SPACE))),
            'w' => return Ok(ClassAtom::Set(WORD.to_vec())),
            'W' => return Ok(ClassAtom::Set(complement(WORD))),
            'f' => 0x0C,
            'n' => 0x0A,
            'r' => 0x0D,
            't' => 0x09,
            'v' => 0x0B,
            'b' if in_class => 0x08,
            'k' if self.named => return Err(JsRegexError::Syntax),
            'c' => {
                let letter = self.peek().filter(|l| {
                    l.is_ascii_alphabetic() || (in_class && (l.is_ascii_digit() || *l == '_'))
                });
                match letter {
                    Some(l) => {
                        self.pos += 1;
                        l as u32 % 32
                    }
                    None => {
                        self.pos -= 1;
                        '\\' as u32
                    }
                }
            }
            '0'..='7' => {
                let mut value = c.to_digit(8).unwrap_or(0);
                if let Some(d1) = self.peek().and_then(|d| d.to_digit(8)) {
                    value = value * 8 + d1;
                    self.pos += 1;
                    if c <= '3' {
                        if let Some(d2) = self.peek().and_then(|d| d.to_digit(8)) {
                            value = value * 8 + d2;
                            self.pos += 1;
                        }
                    }
                }
                value
            }
            'x' => match self.hex(2) {
                Some(value) => value,
                None => 'x' as u32,
            },
            'u' => match self.hex(4) {
                Some(high) if (0xD800..0xDC00).contains(&high) && self.starts_with("\\u") => {
                    let saved = self.pos;
                    self.pos += 2;
                    match self.hex(4) {
                        Some(low) if (0xDC00..0xE000).contains(&low) => {
                            0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00)
                        }
                        _ => {
                            self.pos = saved;
                            high
                        }
                    }
                }
                Some(value) => value,
                None => 'u' as u32,
            },
            other => other as u32,
        };
        Ok(ClassAtom::Char(code))
    }

    fn hex(&mut self, len: usize) -> Option<u32> {
        let digits: Option<Vec<u32>> = (0..len)
            .map(|i| self.at(i).and_then(|c| c.to_digit(16)))
            .collect();
        let value = digits?.into_iter().fold(0, |acc, d| acc * 16 + d);
        self.pos += len;
        Some(value)
    }

    fn class_atom(&mut self) -> Parsed<ClassAtom> {
        match self.peek() {
            Some('\\') => self.character_escape(true),
            Some(c) => {
                self.pos += 1;
                Ok(ClassAtom::Char(c as u32))
            }
            None => Err(JsRegexError::Syntax),
        }
    }

    fn class(&mut self) -> Parsed<Node> {
        self.pos += 1;
        let negate = self.peek() == Some('^');
        if negate {
            self.pos += 1;
        }
        let mut ranges = Vec::new();
        loop {
            match self.peek() {
                None => return Err(JsRegexError::Syntax),
                Some(']') => {
                    self.pos += 1;
                    break;
                }
                _ => {}
            }
            let first = self.class_atom()?;
            if self.peek() == Some('-') && self.at(1).is_some_and(|c| c != ']') {
                self.pos += 1;
                let second = self.class_atom()?;
                match (first, second) {
                    (ClassAtom::Char(a), ClassAtom::Char(b)) => {
                        if a > b {
                            return Err(JsRegexError::Syntax);
                        }
                        ranges.push((a, b));
                    }
                    (first, second) => {
                        push_atom(&mut ranges, first);
                        push_atom(&mut ranges, second);
                        ranges.push((0x2D, 0x2D));
                    }
                }
            } else {
                push_atom(&mut ranges, first);
            }
        }
        let folded = self.fold(ranges);
        Ok(Node::Set(if negate { complement(&folded) } else { folded }))
    }
}

fn push_atom(ranges: &mut Vec<(u32, u32)>, atom: ClassAtom) {
    match atom {
        ClassAtom::Char(c) => ranges.push((c, c)),
        ClassAtom::Set(set) => ranges.extend(set),
    }
}

fn normalize(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1.saturating_add(1) => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

fn complement(ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut next = 0;
    for &(start, end) in &normalize(ranges.to_vec()) {
        if start > next {
            out.push((next, start - 1));
        }
        next = end + 1;
    }
    if next <= MAX_CODE_POINT {
        out.push((next, MAX_CODE_POINT));
    }
    out
}

fn contains(ranges: &[(u32, u32)], c: u32) -> bool {
    let index = ranges.partition_point(|&(_, end)| end < c);
    ranges.get(index).is_some_and(|&(start, _)| start <= c)
}

fn canonicalize(c: u32) -> u32 {
    let Some(ch) = char::from_u32(c).filter(|_| c <= 0xFFFF) else {
        return c;
    };
    let mut upper = ch.to_uppercase();
    let (Some(u), None) = (upper.next(), upper.next()) else {
        return c;
    };
    let u = u as u32;
    if u > 0xFFFF || (c >= 128 && u < 128) {
        c
    } else {
        u
    }
}

struct CaseTable {
    cased: Vec<u32>,
    classes: HashMap<u32, Vec<u32>>,
}

fn case_table() -> &'static CaseTable {
    static TABLE: OnceLock<CaseTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut classes: HashMap<u32, Vec<u32>> = HashMap::new();
        for c in (0..=0xFFFF).filter(|c| !(0xD800..0xE000).contains(c)) {
            classes.entry(canonicalize(c)).or_default().push(c);
        }
        classes.retain(|_, members| members.len() > 1);
        let mut cased: Vec<u32> = classes.values().flatten().copied().collect();
        cased.sort_unstable();
        CaseTable { cased, classes }
    })
}

fn case_closure(ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    let table = case_table();
    let mut out = ranges.clone();
    for &c in &table.cased {
        if contains(&ranges, c) {
            if let Some(members) = table.classes.get(&canonicalize(c)) {
                out.extend(members.iter().map(|&m| (m, m)));
            }
        }
    }
    normalize(out)
}

fn needs_fancy(node: &Node) -> bool {
    match node {
        Node::Look { .. } | Node::Backref(_) => true,
        Node::Seq(items) | Node::Alt(items) => items.iter().any(needs_fancy),
        Node::Capture(child) | Node::Repeat { child, .. } => needs_fancy(child),
        _ => false,
    }
}

fn zero_width(node: &Node) -> bool {
    match node {
        Node::Set(_) | Node::Backref(_) => false,
        Node::Seq(items) | Node::Alt(items) => items.iter().all(zero_width),
        Node::Capture(child) => zero_width(child),
        Node::Look { .. } | Node::Start | Node::End | Node::WordBoundary(_) => true,
        Node::Repeat { child, max, .. } => *max == Some(0) || zero_width(child),
    }
}

fn emit_set(ranges: &[(u32, u32)], out: &mut String) {
    let scalar: Vec<(u32, u32)> = ranges
        .iter()
        .flat_map(|&(start, end)| {
            [(start, end.min(0xD7FF)), (start.max(0xE000), end)]
                .into_iter()
                .filter(|(s, e)| s <= e)
        })
        .collect();
    match scalar.as_slice() {
        [] => out.push_str(r"[^\x{0}-\x{10FFFF}]"),
        [(start, end)] if start == end => out.push_str(&format!(r"\x{{{start:X}}}")),
        _ => {
            out.push('[');
            for (start, end) in scalar {
                if start == end {
                    out.push_str(&format!(r"\x{{{start:X}}}"));
                } else {
                    out.push_str(&format!(r"\x{{{start:X}}}-\x{{{end:X}}}"));
                }
            }
            out.push(']');
        }
    }
}

fn emit_group(node: &Node, fancy: bool, out: &mut String) {
    out.push_str("(?:");
    emit(node, fancy, out);
    out.push(')');
}

fn emit(node: &Node, fancy: bool, out: &mut String) {
    match node {
        Node::Set(ranges) => emit_set(ranges, out),
        Node::Seq(items) => {
            for item in items {
                emit(item, fancy, out);
            }
        }
        Node::Alt(items) => {
            out.push_str("(?:");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push('|');
                }
                emit(item, fancy, out);
            }
            out.push(')');
        }
        Node::Capture(child) => {
            out.push('(');
            emit(child, fancy, out);
            out.push(')');
        }
        Node::Look {
            behind,
            negate,
            child,
        } => {
            out.push_str(match (behind, negate) {
                (false, false) => "(?=",
                (false, true) => "(?!",
                (true, false) => "(?<=",
                (true, true) => "(?<!",
            });
            emit(child, fancy, out);
            out.push(')');
        }
        Node::Start => out.push('^'),
        Node::End => out.push('$'),
        Node::WordBoundary(boundary) => {
            if !fancy {
                out.push_str(if *boundary { r"(?-u:\b)" } else { r"(?-u:\B)" });
            } else if *boundary {
                out.push_str(&format!(
                    "(?:(?<={WORD_CLASS})(?!{WORD_CLASS})|(?<!{WORD_CLASS})(?={WORD_CLASS}))"
                ));
            } else {
                out.push_str(&format!(
                    "(?:(?<={WORD_CLASS})(?={WORD_CLASS})|(?<!{WORD_CLASS})(?!{WORD_CLASS}))"
                ));
            }
        }
        Node::Backref(number) => out.push_str(&format!(r"(?({number})\k<{number}>|)")),
        Node::Repeat {
            child,
            min,
            max,
            greedy,
        } => {
            if zero_width(child) {
                if *min > 0 {
                    emit(child, fancy, out);
                } else {
                    out.push_str(if *greedy { "(?:" } else { "(?:|" });
                    emit(child, fancy, out);
                    out.push_str(if *greedy { "|)" } else { ")" });
                }
                return;
            }
            match child.as_ref() {
                Node::Set(_) | Node::Capture(_) => emit(child, fancy, out),
                other => emit_group(other, fancy, out),
            }
            match (min, max) {
                (0, None) => out.push('*'),
                (1, None) => out.push('+'),
                (0, Some(1)) => out.push('?'),
                (min, None) => out.push_str(&format!("{{{min},}}")),
                (min, Some(max)) if min == max => out.push_str(&format!("{{{min}}}")),
                (min, Some(max)) => out.push_str(&format!("{{{min},{max}}}")),
            }
            if !greedy {
                out.push('?');
            }
        }
    }
}
