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
    pub via: Option<String>,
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

pub fn def_hit(d: &Def) -> Hit {
    Hit {
        path: d.loc.path.clone(),
        line: d.loc.line,
        enclosing: d.display.clone(),
        group: None,
        via: None,
        depth: 1,
        crate_name: d.crate_name.clone(),
        is_test: d.is_test,
    }
}

fn ref_hit(g: &Graph, r: &Ref, via: Option<String>, depth: u32) -> Hit {
    let enc = r.enclosing.as_deref().and_then(|s| g.def(s));
    Hit {
        path: r.loc.path.clone(),
        line: r.loc.line,
        enclosing: enc.map_or_else(|| "-".to_string(), |d| d.display.clone()),
        group: None,
        via,
        depth,
        crate_name: enc.map_or_else(|| "-".to_string(), |d| d.crate_name.clone()),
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

fn via_trait(g: &Graph, tr: &str) -> String {
    let label = g.def(tr).map_or(tr, |t| short(&t.display));
    format!("via trait {label} - may dispatch to other impls")
}

struct Walk<'a, F: Fn(&Hit) -> Option<String>> {
    g: &'a Graph,
    group: F,
    expand_impls: bool,
    hits: Vec<Hit>,
    sites: HashSet<(String, u32)>,
    seen: HashSet<&'a str>,
    next: VecDeque<(&'a Def, u32)>,
}

impl<'a, F: Fn(&Hit) -> Option<String>> Walk<'a, F> {
    fn run(g: &'a Graph, d: &'a Def, max: u32, expand_impls: bool, group: F) -> Vec<Hit> {
        let mut w = Walk {
            g,
            group,
            expand_impls,
            hits: Vec::new(),
            sites: HashSet::new(),
            seen: HashSet::from([d.symbol.as_str()]),
            next: VecDeque::from([(d, 1)]),
        };
        for imp in g.impls_of(&d.symbol).iter().filter_map(|s| g.def(s)) {
            let mut hit = def_hit(imp);
            hit.via = Some("impl".to_string());
            w.push(hit);
        }
        while let Some((d, depth)) = w.next.pop_front() {
            if depth <= max {
                w.visit(d, depth);
            }
        }
        w.hits
    }

    fn push(&mut self, mut hit: Hit) {
        hit.group = (self.group)(&hit);
        self.hits.push(hit);
    }

    fn visit(&mut self, d: &Def, depth: u32) {
        let g = self.g;
        self.add(&d.symbol, depth, None);
        for tr in g.traits_of(&d.symbol) {
            self.add(tr, depth, Some(via_trait(g, tr)));
        }
        if self.expand_impls {
            for imp in g.impls_of(&d.symbol) {
                self.add(imp, depth, None);
            }
        }
    }

    fn add(&mut self, target: &str, depth: u32, via: Option<String>) {
        let g = self.g;
        for r in g.refs_to(target) {
            let Some(enc) = enclosing_fn(g, r) else {
                continue;
            };
            if !self.sites.insert((r.loc.path.clone(), r.loc.line)) {
                continue;
            }
            self.push(ref_hit(g, r, via.clone(), depth));
            if self.seen.insert(enc.symbol.as_str()) {
                self.next.push_back((enc, depth + 1));
            }
        }
    }
}

pub fn callers(g: &Graph, d: &Def, depth: u32) -> Vec<Hit> {
    Walk::run(g, d, depth, false, |h| h.via.clone())
}

pub fn callees(g: &Graph, d: &Def) -> Vec<Hit> {
    g.refs_in(&d.symbol)
        .into_iter()
        .filter_map(|r| {
            let t = g.def(&r.symbol)?;
            matches!(t.kind, Kind::Function | Kind::Method).then(|| Hit {
                path: r.loc.path.clone(),
                line: r.loc.line,
                ..def_hit(t)
            })
        })
        .collect()
}

pub fn impact(g: &Graph, d: &Def, depth: u32) -> Vec<Hit> {
    Walk::run(g, d, depth, true, |h| Some(h.crate_name.clone()))
}
