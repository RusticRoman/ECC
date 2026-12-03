use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use serde::Serialize;

use crate::load::is_test_path;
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

struct Sources<'a> {
    root: &'a Path,
    files: HashMap<String, Option<Vec<String>>>,
    def_files: HashSet<String>,
}

impl Sources<'_> {
    fn line(&mut self, path: &str, line: u32) -> Option<&str> {
        let root = self.root;
        self.files
            .entry(path.to_string())
            .or_insert_with(|| {
                std::fs::read_to_string(root.join(path))
                    .ok()
                    .map(|t| t.lines().map(str::to_string).collect())
            })
            .as_ref()?
            .get(line.checked_sub(1)? as usize)
            .map(|l| l.trim_start())
    }

    fn impl_target(&mut self, path: &str, line: u32) -> Option<String> {
        let text = strip_comment(self.line(path, line)?);
        if let Some(t) = impl_target(text) {
            return Some(t.to_string());
        }
        let target = type_name(text.strip_prefix("for ")?).to_string();
        let prev = (1..line)
            .rev()
            .find(|&n| self.line(path, n).is_some_and(|l| !l.is_empty()))?;
        self.line(path, prev)
            .and_then(|l| impl_target(strip_comment(l)))
            .map(|_| target)
    }

    fn unreadable(&self) -> Vec<String> {
        let mut missing: Vec<String> = self
            .files
            .iter()
            .filter(|(p, v)| v.is_none() && self.def_files.contains(*p))
            .map(|(p, _)| format!("[ecc-graph] cannot read {p}; its items are skipped"))
            .collect();
        missing.sort();
        missing
    }
}

fn strip_comment(line: &str) -> &str {
    line.split_once("//")
        .map_or(line, |(code, _)| code)
        .trim_end()
}

fn type_name(target: &str) -> &str {
    let target = target.trim_start();
    let end = target
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .unwrap_or(target.len());
    target[..end].rsplit("::").next().unwrap_or("")
}

fn impl_target(line: &str) -> Option<&str> {
    let line = line.strip_prefix("unsafe ").map_or(line, str::trim_start);
    let rest = line.strip_prefix("impl")?;
    let rest = match rest.strip_prefix('<') {
        Some(generic) => {
            let mut depth = 1;
            let mut prev = ' ';
            let end = generic.find(|c| {
                depth += match (prev, c) {
                    (_, '<') => 1,
                    ('-', '>') => 0,
                    (_, '>') => -1,
                    _ => 0,
                };
                prev = c;
                depth == 0
            })?;
            &generic[end + 1..]
        }
        None if rest.starts_with(char::is_whitespace) => rest,
        None => return None,
    };
    let target = rest.rsplit_once(" for ").map_or(rest, |(_, t)| t);
    Some(type_name(target))
}

fn site_crate<'a>(g: &'a Graph, files: &HashMap<&str, &'a str>, r: &Ref) -> Option<&'a str> {
    r.enclosing
        .as_deref()
        .and_then(|s| g.def(s))
        .map(|d| d.crate_name.as_str())
        .or_else(|| files.get(r.loc.path.as_str()).copied())
}

fn file_crates(g: &Graph) -> HashMap<&str, &str> {
    g.defs()
        .map(|d| (d.loc.path.as_str(), d.crate_name.as_str()))
        .collect()
}

fn own_ref(g: &Graph, d: &Def, r: &Ref, files: &HashMap<&str, &str>, src: &mut Sources) -> bool {
    let (start, end) = d.body.unwrap_or((d.loc.line, d.loc.line));
    if r.loc.path == d.loc.path && (start..=end).contains(&r.loc.line) {
        return true;
    }
    if !matches!(d.kind, Kind::Struct | Kind::Enum | Kind::Trait)
        || site_crate(g, files, r) != Some(d.crate_name.as_str())
    {
        return false;
    }
    let member = format!("{}::", d.display);
    if r.enclosing
        .as_deref()
        .and_then(|s| g.def(s))
        .is_some_and(|e| e.display.starts_with(&member))
    {
        return true;
    }
    src.impl_target(&r.loc.path, r.loc.line)
        .is_some_and(|t| t == d.name)
}

fn test_ref(g: &Graph, r: &Ref) -> bool {
    is_test_path(&r.loc.path)
        || r.enclosing
            .as_deref()
            .and_then(|s| g.def(s))
            .is_some_and(|e| e.is_test)
}

pub fn unused(g: &Graph, crate_filter: Option<&str>, root: &Path) -> (Vec<Hit>, Vec<String>) {
    let want = crate_filter.map(crate_key);
    let mut src = Sources {
        root,
        files: HashMap::new(),
        def_files: HashSet::new(),
    };
    let files = file_crates(g);
    let mut hits = Vec::new();
    for d in g.defs() {
        if !matches!(
            d.kind,
            Kind::Function | Kind::Method | Kind::Struct | Kind::Enum | Kind::Trait
        ) || d.is_test
            || d.name == "main"
            || g.trait_of(&d.symbol).is_some()
            || want
                .as_deref()
                .is_some_and(|c| crate_key(&d.crate_name) != c)
        {
            continue;
        }
        let outside: Vec<&Ref> = g
            .refs_to(&d.symbol)
            .iter()
            .filter(|r| !own_ref(g, d, r, &files, &mut src))
            .collect();
        if !outside.iter().all(|r| test_ref(g, r)) {
            continue;
        }
        src.def_files.insert(d.loc.path.clone());
        let is_pub = src
            .line(&d.loc.path, d.loc.line)
            .is_some_and(|l| l.starts_with("pub ") || l.starts_with("pub("));
        if is_pub {
            let mut hit = def_hit(d);
            hit.group = (!outside.is_empty()).then(|| "tests only".to_string());
            hits.push(hit);
        }
    }
    hits.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    (hits, src.unreadable())
}

#[derive(Debug, Clone, Default)]
pub struct Deps {
    pub needs: Vec<Hit>,
    pub used_by: Vec<Hit>,
    pub cycles: Vec<String>,
}

fn crate_key(name: &str) -> String {
    name.replace('-', "_")
}

fn deps_members<'a>(g: &'a Graph, module: &str, is_file: bool) -> HashSet<&'a str> {
    let want = crate_key(module);
    let prefix = format!("{want}::");
    g.defs()
        .filter(|d| {
            if is_file {
                d.loc.path == module
            } else {
                (d.kind == Kind::Module && d.display == want) || d.display.starts_with(&prefix)
            }
        })
        .map(|d| d.symbol.as_str())
        .collect()
}

fn deps_refs(g: &Graph, module: &str, is_file: bool, members: &HashSet<&str>) -> Deps {
    let files = file_crates(g);
    let mut out = Deps::default();
    let mut needed = HashSet::new();
    let mut sites = HashSet::new();
    for r in g.refs.values().flatten() {
        let from_inside = r.enclosing.as_deref().is_some_and(|s| members.contains(s))
            || (is_file && r.loc.path == module);
        let to_inside = members.contains(r.symbol.as_str());
        if from_inside && !to_inside {
            if let Some(t) = g.def(&r.symbol).filter(|t| t.kind != Kind::Module) {
                if needed.insert(t.symbol.as_str()) {
                    let mut hit = def_hit(t);
                    hit.crate_name = crate_key(&t.crate_name);
                    hit.group = Some(format!("needs:{}", hit.crate_name));
                    out.needs.push(hit);
                }
            }
        } else if to_inside
            && !from_inside
            && !r.import
            && sites.insert((r.loc.path.as_str(), r.loc.line))
        {
            let mut hit = ref_hit(g, r, None, 1);
            hit.crate_name = site_crate(g, &files, r).map_or_else(|| "-".to_string(), crate_key);
            hit.is_test = test_ref(g, r);
            hit.group = Some(format!("used by:{}", hit.crate_name));
            out.used_by.push(hit);
        }
    }
    let key = |h: &Hit| (h.group.clone(), h.path.clone(), h.line);
    out.needs.sort_by_cached_key(key);
    out.used_by.sort_by_cached_key(key);
    out
}

fn deps_cycles(d: &Deps) -> Vec<String> {
    let mut cycles = Vec::new();
    for (i, n) in d.needs.iter().enumerate() {
        let c = &n.crate_name;
        if i > 0 && d.needs[i - 1].crate_name == *c {
            continue;
        }
        let mut users = d.used_by.iter().filter(|h| h.crate_name == *c);
        let first = users.clone().next();
        if let Some(u) = users.find(|h| !h.is_test).or(first) {
            cycles.push(format!(
                "cycle: {c} - needs {}, used by {}",
                n.enclosing, u.enclosing
            ));
        }
    }
    cycles
}

pub fn deps(g: &Graph, module: &str) -> Option<Deps> {
    let is_file = module.contains('/') || module.ends_with(".rs");
    let members = deps_members(g, module, is_file);
    if members.is_empty() {
        return None;
    }
    let mut out = deps_refs(g, module, is_file, &members);
    out.cycles = deps_cycles(&out);
    Some(out)
}
