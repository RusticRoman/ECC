use std::collections::{HashSet, VecDeque};

use serde::Serialize;

use crate::model::{Def, Graph, Kind, Ref};

pub enum Resolved<'a> {
    One(&'a Def),
    Many(Vec<&'a Def>),
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hit {
    pub path: String,
    pub line: u32,
    pub enclosing: String,
    pub group: Option<String>,
    pub depth: u32,
    pub crate_name: String,
    pub is_test: bool,
}

pub fn resolve<'a>(g: &'a Graph, input: &str) -> Resolved<'a> {
    let mut found: Vec<&Def> = match file_line(input) {
        Some((path, line)) => g
            .defs()
            .filter(|d| d.loc.path == path)
            .filter_map(|d| {
                d.body
                    .filter(|(s, e)| (*s..=*e).contains(&line))
                    .map(|b| (b.1 - b.0, d))
            })
            .min_by_key(|(span, _)| *span)
            .map(|(_, d)| d)
            .into_iter()
            .collect(),
        None if input.contains("::") => {
            let want = input.replace('-', "_");
            let suffix = format!("::{want}");
            g.defs()
                .filter(|d| d.display == want || d.display.ends_with(&suffix))
                .collect()
        }
        None => g.defs().filter(|d| d.name == input).collect(),
    };
    found.sort_by(|a, b| a.loc.cmp(&b.loc));
    match found.len() {
        0 => Resolved::None,
        1 => Resolved::One(found[0]),
        _ => Resolved::Many(found),
    }
}

fn file_line(input: &str) -> Option<(&str, u32)> {
    let (path, line) = input.rsplit_once(':')?;
    if path.is_empty() || path.ends_with(':') {
        return None;
    }
    Some((path, line.parse().ok()?))
}

pub fn def_hit(d: &Def, group: Option<String>) -> Hit {
    Hit {
        path: d.loc.path.clone(),
        line: d.loc.line,
        enclosing: d.display.clone(),
        group,
        depth: 1,
        crate_name: d.crate_name.clone(),
        is_test: d.is_test,
    }
}

fn ref_hit(g: &Graph, r: &Ref, group: Option<String>, depth: u32) -> Hit {
    let enc = r.enclosing.as_deref().and_then(|s| g.def(s));
    Hit {
        path: r.loc.path.clone(),
        line: r.loc.line,
        enclosing: enc.map_or_else(|| "-".to_string(), |d| d.display.clone()),
        group,
        depth,
        crate_name: enc.map(|d| d.crate_name.clone()).unwrap_or_default(),
        is_test: enc.is_some_and(|d| d.is_test),
    }
}

pub fn refs(g: &Graph, d: &Def) -> Vec<Hit> {
    g.refs_to(&d.symbol)
        .iter()
        .map(|r| ref_hit(g, r, None, 1))
        .collect()
}

fn short(display: &str) -> &str {
    display.split_once("::").map_or(display, |(_, rest)| rest)
}

fn enclosing_fn<'a>(g: &'a Graph, r: &Ref) -> Option<&'a Def> {
    r.enclosing
        .as_deref()
        .and_then(|s| g.def(s))
        .filter(|d| d.kind != Kind::Module)
}

struct Walk<'a> {
    g: &'a Graph,
    hits: Vec<Hit>,
    sites: HashSet<(String, u32)>,
    seen: HashSet<&'a str>,
    next: VecDeque<(&'a Def, u32)>,
}

impl<'a> Walk<'a> {
    fn new(g: &'a Graph, d: &'a Def) -> Walk<'a> {
        Walk {
            g,
            hits: Vec::new(),
            sites: HashSet::new(),
            seen: HashSet::from([d.symbol.as_str()]),
            next: VecDeque::new(),
        }
    }

    fn add(&mut self, target: &str, depth: u32, group: impl Fn(&Hit) -> Option<String>) {
        for r in self.g.refs_to(target) {
            if !self.sites.insert((r.loc.path.clone(), r.loc.line)) {
                continue;
            }
            let mut hit = ref_hit(self.g, r, None, depth);
            hit.group = group(&hit);
            self.hits.push(hit);
            if let Some(enc) = enclosing_fn(self.g, r) {
                if self.seen.insert(enc.symbol.as_str()) {
                    self.next.push_back((enc, depth + 1));
                }
            }
        }
    }

    fn run(mut self, max: u32, group: impl Fn(&Hit) -> Option<String>) -> Vec<Hit> {
        while let Some((d, depth)) = self.next.pop_front() {
            if depth <= max {
                self.add(&d.symbol, depth, &group);
            }
        }
        self.hits
    }
}

pub fn callers(g: &Graph, d: &Def, depth: u32) -> Vec<Hit> {
    let mut w = Walk::new(g, d);
    w.add(&d.symbol, 1, |_| None);
    if let Some(tr) = g.trait_of(&d.symbol) {
        let label = g.def(tr).map_or(tr, |t| short(&t.display));
        let group = format!("via trait {label} - may dispatch to other impls");
        w.add(tr, 1, |_| Some(group.clone()));
    }
    for imp in g.impls_of(&d.symbol).iter().filter_map(|s| g.def(s)) {
        w.hits.push(def_hit(imp, Some("impl".to_string())));
    }
    w.run(depth, |_| None)
}

pub fn callees(g: &Graph, d: &Def) -> Vec<Hit> {
    g.refs_in(&d.symbol)
        .into_iter()
        .filter_map(|r| {
            let t = g.def(&r.symbol)?;
            matches!(t.kind, Kind::Function | Kind::Method).then(|| Hit {
                path: r.loc.path.clone(),
                line: r.loc.line,
                ..def_hit(t, None)
            })
        })
        .collect()
}

pub fn impact(g: &Graph, d: &Def, depth: u32) -> Vec<Hit> {
    let by_crate = |h: &Hit| Some(h.crate_name.clone());
    let mut w = Walk::new(g, d);
    w.add(&d.symbol, 1, by_crate);
    if let Some(tr) = g.trait_of(&d.symbol) {
        w.add(tr, 1, by_crate);
    }
    w.run(depth, by_crate)
}
