use crate::common::fs::last_segment;
use crate::common::js::is_js_space;

pub const SHELL_SEGMENT_SEPARATORS: [char; 5] = [';', '|', '&', '\n', '\r'];

pub fn is_segment_separator(ch: char) -> bool {
    SHELL_SEGMENT_SEPARATORS.contains(&ch)
}

const TIME_WORDS: [&str; 3] = ["time", "-p", "--"];

pub type TimedSegment = (Vec<String>, Vec<usize>);

#[derive(Default)]
struct Segmenter {
    segments: Vec<TimedSegment>,
    words: Vec<String>,
    time_tokens: Vec<usize>,
    current: String,
    has_word: bool,
    non_literal: bool,
}

impl Segmenter {
    fn flush_word(&mut self) {
        if self.has_word {
            if !self.non_literal && TIME_WORDS.contains(&self.current.as_str()) {
                self.time_tokens.push(self.words.len());
            }
            self.words.push(std::mem::take(&mut self.current));
        }
        self.current.clear();
        self.has_word = false;
        self.non_literal = false;
    }

    fn flush_segment(&mut self) {
        self.flush_word();
        let time_tokens = std::mem::take(&mut self.time_tokens);
        if !self.words.is_empty() {
            self.segments
                .push((std::mem::take(&mut self.words), time_tokens));
        }
    }

    fn push(&mut self, ch: char) {
        self.current.push(ch);
        self.has_word = true;
    }
}

pub fn quote_aware_segments(input: &str) -> Vec<Vec<String>> {
    quote_aware_segments_with_time(input)
        .into_iter()
        .map(|(words, _)| words)
        .collect()
}

pub fn quote_aware_segments_with_time(input: &str) -> Vec<TimedSegment> {
    let source: Vec<char> = input.chars().collect();
    let mut s = Segmenter::default();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut i = 0;
    while i < source.len() {
        let ch = source[i];
        i += 1;
        if escaped {
            s.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            let next = source.get(i).copied();
            if quote == Some('"')
                && next.is_some_and(|n| !matches!(n, '$' | '`' | '"' | '\\' | '\n'))
            {
                s.push(ch);
                continue;
            }
            if next == Some('\n') {
                i += 1;
                continue;
            }
            s.non_literal = true;
            escaped = true;
            s.has_word = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                s.current.push(ch);
            }
            s.has_word = true;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            s.non_literal = true;
            s.has_word = true;
            continue;
        }
        if is_segment_separator(ch) {
            s.flush_segment();
            continue;
        }
        if is_js_space(ch) {
            s.flush_word();
            continue;
        }
        s.push(ch);
    }
    s.flush_segment();
    s.segments
}

pub fn command_basename(token: Option<&str>) -> String {
    let Some(token) = token.filter(|t| !t.is_empty()) else {
        return String::new();
    };
    let base = last_segment(token);
    let cut = base.len().saturating_sub(4);
    let stem = match base.get(cut..) {
        Some(tail) if tail.eq_ignore_ascii_case(".exe") => &base[..cut],
        _ => base,
    };
    stem.to_lowercase()
}
