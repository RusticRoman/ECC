#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Pos {
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    pub start: Pos,
    pub end: Pos,
}

impl Span {
    pub fn from_scip(range: &[i32]) -> Option<Span> {
        let v: Vec<u32> = range
            .iter()
            .map(|&n| u32::try_from(n).ok())
            .collect::<Option<_>>()?;
        let (start, end) = match v[..] {
            [line, start, end] => ((line, start), (line, end)),
            [sl, sc, el, ec] => ((sl, sc), (el, ec)),
            _ => return None,
        };
        Some(Span {
            start: Pos {
                line: start.0,
                col: start.1,
            },
            end: Pos {
                line: end.0,
                col: end.1,
            },
        })
    }

    pub fn contains(&self, other: &Span) -> bool {
        self.start <= other.start && other.end <= self.end
    }
}

pub(crate) fn innermost<'a, T>(bodies: &'a [(Span, T)], at: &Span) -> Option<&'a T> {
    bodies
        .iter()
        .filter(|(body, _)| body.contains(at))
        .max_by_key(|(body, _)| (body.start, std::cmp::Reverse(body.end)))
        .map(|(_, item)| item)
}
