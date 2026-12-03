use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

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
            if r.import || !self.sites.insert((r.loc.path.clone(), r.loc.line)) {
                continue;
            }
            self.push(ref_hit(g, r, via.clone(), depth));
            if let Some(enc) = enclosing_fn(g, r) {
                if self.seen.insert(enc.symbol.as_str()) {
                    self.next.push_back((enc, depth + 1));
                }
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

fn is_pub(root: &Path, d: &Def, files: &mut HashMap<String, Vec<String>>) -> bool {
    let lines = files.entry(d.loc.path.clone()).or_insert_with(|| {
        std::fs::read_to_string(root.join(&d.loc.path))
            .map(|t| t.lines().map(str::to_string).collect())
            .unwrap_or_default()
    });
    lines
        .get(d.loc.line.saturating_sub(1) as usize)
        .map(|l| l.trim_start())
        .is_some_and(|l| l.starts_with("pub ") || l.starts_with("pub("))
}

pub fn unused(g: &Graph, crate_filter: Option<&str>, root: &Path) -> Vec<Hit> {
    let want = crate_filter.map(|c| c.replace('-', "_"));
    let mut files = HashMap::new();
    let mut hits: Vec<Hit> = g
        .defs()
        .filter(|d| {
            matches!(
                d.kind,
                Kind::Function | Kind::Method | Kind::Struct | Kind::Enum | Kind::Trait
            ) && !d.is_test
                && d.name != "main"
                && g.trait_of(&d.symbol).is_none()
                && want.as_deref().is_none_or(|c| d.crate_name == c)
        })
        .filter_map(|d| {
            let (start, end) = d.body.unwrap_or((d.loc.line, d.loc.line));
            let outside: Vec<&Ref> = g
                .refs_to(&d.symbol)
                .iter()
                .filter(|r| r.loc.path != d.loc.path || !(start..=end).contains(&r.loc.line))
                .collect();
            let tests_only = outside.iter().all(|r| {
                r.enclosing
                    .as_deref()
                    .and_then(|s| g.def(s))
                    .is_some_and(|e| e.is_test)
            });
            if !tests_only || !is_pub(root, d, &mut files) {
                return None;
            }
            let mut hit = def_hit(d);
            hit.group = (!outside.is_empty()).then(|| "tests only".to_string());
            Some(hit)
        })
        .collect();
    hits.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    hits
}
