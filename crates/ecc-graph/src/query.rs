use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::Path;

use serde::{Serialize, Serializer};

use crate::load::{is_test_path, normalize, raw_symbol};
use crate::model::{crate_key, fn_at_line, same_crate, Def, Graph, Kind, Ref};

pub enum Resolved<'a> {
    One(&'a Def),
    Many(Vec<&'a Def>),
    None,
}

impl<'a> Resolved<'a> {
    pub fn into_vec(self) -> Vec<&'a Def> {
        match self {
            Resolved::One(d) => vec![d],
            Resolved::Many(defs) => defs,
            Resolved::None => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Via(String),
    Crate(String),
    TestsOnly,
    Needs(String),
    UsedBy(String),
    Changed(String),
    Effect(&'static str),
}

impl fmt::Display for Group {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Group::Via(s) | Group::Crate(s) | Group::Changed(s) => f.write_str(s),
            Group::TestsOnly => f.write_str("tests only"),
            Group::Effect(e) => f.write_str(e),
            Group::Needs(c) => write!(f, "needs:{c}"),
            Group::UsedBy(c) => write!(f, "used by:{c}"),
        }
    }
}

impl Serialize for Group {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hit {
    pub path: String,
    pub line: u32,
    pub enclosing: Option<String>,
    pub group: Option<Group>,
    pub via: Option<String>,
    pub depth: u32,
    pub crate_name: Option<String>,
    pub is_test: bool,
}

pub fn resolve<'a>(g: &'a Graph, input: &str) -> Resolved<'a> {
    let mut found: Vec<&Def> = match file_line(input) {
        Some((path, line)) => g
            .defs()
            .filter(|d| d.loc.path == path && d.kind != Kind::Module)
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
            let want = crate_key(input);
            let suffix = format!("::{want}");
            g.defs()
                .filter(|d| d.display == want || d.display.ends_with(&suffix))
                .collect()
        }
        None => g.defs().filter(|d| d.name == input).collect(),
    };
    found.sort_by(|a, b| a.loc.cmp(&b.loc));
    let mut outside = found.iter().filter(|d| !is_test_path(&d.loc.path));
    if let (Some(d), None) = (outside.next(), outside.next()) {
        return Resolved::One(d);
    }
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

pub fn repo_path(path: &str, cwd: &Path, git_root: &Path) -> String {
    let root = git_root
        .canonicalize()
        .unwrap_or_else(|_| git_root.to_path_buf());
    [cwd.join(path), git_root.join(path)]
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .find_map(|p| {
            p.strip_prefix(&root)
                .ok()
                .map(|rel| rel.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| {
            let base = cwd
                .strip_prefix(git_root)
                .ok()
                .or_else(|| cwd.strip_prefix(&root).ok());
            match (Path::new(path).strip_prefix(&root), base) {
                (Ok(rel), _) => normalize("", &rel.to_string_lossy()),
                (_, Some(base)) => normalize(&base.to_string_lossy(), path),
                _ => normalize("", path),
            }
        })
}

pub fn locate(input: &str, cwd: &Path, git_root: &Path) -> String {
    match file_line(input) {
        Some((path, line)) => format!("{}:{line}", repo_path(path, cwd, git_root)),
        None => input.to_string(),
    }
}

pub fn def_hit(d: &Def) -> Hit {
    Hit {
        path: d.loc.path.clone(),
        line: d.loc.line,
        enclosing: Some(d.display.clone()),
        group: None,
        via: None,
        depth: 1,
        crate_name: Some(d.crate_name.clone()),
        is_test: d.is_test,
    }
}

pub(crate) fn ref_hit(g: &Graph, r: &Ref, via: Option<String>, depth: u32) -> Hit {
    let enc = g.enclosing_def(r);
    Hit {
        path: r.loc.path.clone(),
        line: r.loc.line,
        enclosing: enc.map(|d| d.display.clone()),
        group: None,
        via,
        depth,
        crate_name: enc.map(|d| d.crate_name.clone()),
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
    display
        .rmatch_indices("::")
        .nth(1)
        .map_or(display, |(i, _)| &display[i + 2..])
}

fn via_trait(g: &Graph, tr: &str) -> String {
    let label = g.def(tr).map_or(tr, |t| short(&t.display));
    format!("via trait {label} - may dispatch to other impls")
}

pub(crate) struct Walk<'a, F: Fn(&Hit) -> Option<Group>> {
    g: &'a Graph,
    group: F,
    expand_impls: bool,
    hits: Vec<Hit>,
    sites: HashSet<(String, u32)>,
    pub(crate) seen: HashSet<&'a str>,
    next: VecDeque<(&'a Def, u32)>,
}

impl<'a, F: Fn(&Hit) -> Option<Group>> Walk<'a, F> {
    fn run(g: &'a Graph, d: &'a Def, max: u32, expand_impls: bool, group: F) -> Vec<Hit> {
        Self::reach(g, d, max, expand_impls, group).hits
    }

    pub(crate) fn reach(g: &'a Graph, d: &'a Def, max: u32, expand_impls: bool, group: F) -> Self {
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
        w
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
            if let Some(enc) = g.enclosing_def(r).filter(|d| d.kind != Kind::Module) {
                if self.seen.insert(enc.symbol.as_str()) {
                    self.next.push_back((enc, depth + 1));
                }
            }
        }
    }
}

pub fn callers(g: &Graph, d: &Def, depth: u32) -> Vec<Hit> {
    Walk::run(g, d, depth, false, |h| h.via.clone().map(Group::Via))
}

pub struct DiffImpact {
    pub hits: Vec<Hit>,
    pub lone: Vec<String>,
}

pub fn diff_impact(g: &Graph, changed: &[String], depth: u32) -> DiffImpact {
    let set: HashSet<&str> = changed.iter().map(String::as_str).collect();
    let mut fns: HashMap<String, Vec<&Def>> = HashMap::new();
    let mut out = DiffImpact {
        hits: Vec::new(),
        lone: Vec::new(),
    };
    for d in changed.iter().filter_map(|s| g.def(s)) {
        let group = Group::Changed(format!("{} ({}:{})", d.display, d.loc.path, d.loc.line));
        let before = out.hits.len();
        out.hits.extend(
            callers(g, d, depth)
                .into_iter()
                .filter(|h| {
                    let in_file = fns
                        .entry(h.path.clone())
                        .or_insert_with(|| g.fns_in(&h.path));
                    fn_at_line(in_file, h.line).is_none_or(|e| !set.contains(e.symbol.as_str()))
                })
                .map(|h| Hit {
                    group: Some(group.clone()),
                    ..h
                }),
        );
        if out.hits.len() == before {
            out.lone.push(d.display.clone());
        }
    }
    out
}

pub fn callees(g: &Graph, d: &Def) -> Vec<Hit> {
    g.refs_in(&d.symbol)
        .into_iter()
        .filter_map(|(target, r)| {
            let t = g.def(target)?;
            t.is_fn().then(|| Hit {
                path: r.loc.path.clone(),
                line: r.loc.line,
                ..def_hit(t)
            })
        })
        .collect()
}

pub fn impact(g: &Graph, d: &Def, depth: u32) -> Vec<Hit> {
    Walk::run(g, d, depth, true, |h| {
        h.crate_name.clone().map(Group::Crate)
    })
}

pub(crate) struct Sources<'a> {
    root: &'a Path,
    pub(crate) files: HashMap<String, Option<Vec<String>>>,
    pub(crate) def_files: HashSet<String>,
}

impl<'a> Sources<'a> {
    pub(crate) fn new(root: &'a Path) -> Self {
        Sources {
            root,
            files: HashMap::new(),
            def_files: HashSet::new(),
        }
    }

    pub(crate) fn line(&mut self, path: &str, line: u32) -> Option<&str> {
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

    pub(crate) fn unreadable(&self) -> Vec<String> {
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

pub(crate) fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    let mut escaped = false;
    let mut prev = ' ';
    for (i, c) in line.char_indices() {
        if quoted {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => quoted = false,
                _ => {}
            }
        } else if c == '"' && prev != '\'' {
            quoted = true;
        } else if c == '/' && prev == '/' {
            return line[..i - 1].trim_end();
        }
        prev = if quoted { ' ' } else { c };
    }
    line.trim_end()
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
    g.enclosing_def(r)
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
    if g.enclosing_def(r)
        .is_some_and(|e| e.display.starts_with(&member))
    {
        return true;
    }
    src.impl_target(&r.loc.path, r.loc.line)
        .is_some_and(|t| t == d.name)
}

fn test_ref(g: &Graph, r: &Ref) -> bool {
    is_test_path(&r.loc.path) || g.enclosing_def(r).is_some_and(|e| e.is_test)
}

pub(crate) fn crate_main(d: &Def) -> bool {
    d.name == "main" && d.display.matches("::").count() == 1
}

pub struct Unused {
    pub hits: Vec<Hit>,
    pub unreadable: Vec<String>,
}

pub fn unused(g: &Graph, crate_filter: Option<&str>, root: &Path) -> Option<Unused> {
    let want = crate_filter.map(crate_key);
    if let Some(c) = &want {
        if !g.defs().any(|d| same_crate(&d.crate_name, c)) {
            return None;
        }
    }
    let mut src = Sources::new(root);
    let files = file_crates(g);
    let mut hits = Vec::new();
    for d in g.defs() {
        if !matches!(
            d.kind,
            Kind::Function | Kind::Method | Kind::Struct | Kind::Enum | Kind::Trait
        ) || d.is_test
            || crate_main(d)
            || !g.traits_of(&d.symbol).is_empty()
            || want
                .as_deref()
                .is_some_and(|c| !same_crate(&d.crate_name, c))
        {
            continue;
        }
        let mut tested = false;
        let mut used = false;
        for r in g.refs_to(&d.symbol) {
            if own_ref(g, d, r, &files, &mut src) {
                continue;
            }
            if !test_ref(g, r) {
                used = true;
                break;
            }
            tested = true;
        }
        if used {
            continue;
        }
        src.def_files.insert(d.loc.path.clone());
        let is_pub = src
            .line(&d.loc.path, d.loc.line)
            .is_some_and(|l| l.starts_with("pub ") || l.starts_with("pub("));
        if is_pub {
            let mut hit = def_hit(d);
            hit.group = tested.then_some(Group::TestsOnly);
            hits.push(hit);
        }
    }
    hits.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    Some(Unused {
        hits,
        unreadable: src.unreadable(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cycle {
    pub crate_name: String,
    pub needs: String,
    pub used_by: String,
}

#[derive(Debug, Clone, Default)]
pub struct Deps {
    pub needs: Vec<Hit>,
    pub used_by: Vec<Hit>,
    pub cycles: Vec<Cycle>,
}

pub(crate) fn deps_members<'a>(g: &'a Graph, module: &str, is_file: bool) -> HashSet<&'a str> {
    let want = crate_key(module);
    let prefix = format!("{want}::");
    let found: Vec<&Def> = g
        .defs()
        .filter(|d| {
            if is_file {
                d.loc.path == module
            } else {
                (d.kind == Kind::Module && d.display == want) || d.display.starts_with(&prefix)
            }
        })
        .collect();
    let has_outside = want.contains("::") && found.iter().any(|d| !is_test_path(&d.loc.path));
    found
        .into_iter()
        .filter(|d| !has_outside || !is_test_path(&d.loc.path))
        .map(|d| d.symbol.as_str())
        .collect()
}

fn owner_type<'a>(g: &'a Graph, t: &'a Def) -> &'a Def {
    let raw = raw_symbol(&t.symbol);
    if !matches!(t.kind, Kind::Field | Kind::Other) || !raw.ends_with('.') || raw.ends_with(").") {
        return t;
    }
    let start = raw.rfind('/').map_or(0, |i| i + 1);
    raw[start..]
        .find('#')
        .and_then(|i| g.def_in(&raw[..start + i + 1], &t.loc.path))
        .filter(|p| matches!(p.kind, Kind::Struct | Kind::Enum))
        .unwrap_or(t)
}

fn deps_refs(g: &Graph, module: &str, is_file: bool, members: &HashSet<&str>) -> Deps {
    let files = file_crates(g);
    let mut out = Deps::default();
    let mut needed = HashSet::new();
    let mut sites = HashSet::new();
    for (target, refs) in &g.refs {
        let to_inside = members.contains(target.as_str());
        for r in refs {
            let from_inside = r.enclosing.as_deref().is_some_and(|s| members.contains(s))
                || (is_file && r.loc.path == module);
            if from_inside && !to_inside {
                let Some(t) = g.def(target).filter(|t| t.kind != Kind::Module) else {
                    continue;
                };
                let t = owner_type(g, t);
                if !members.contains(t.symbol.as_str()) && needed.insert(t.symbol.as_str()) {
                    out.needs
                        .push(tag(def_hit(t), crate_key(&t.crate_name), Group::Needs));
                }
            } else if to_inside
                && !from_inside
                && !r.import
                && sites.insert((r.loc.path.as_str(), r.loc.line))
            {
                let mut hit = ref_hit(g, r, None, 1);
                hit.is_test = test_ref(g, r);
                let c = site_crate(g, &files, r).map_or_else(|| "-".to_string(), crate_key);
                out.used_by.push(tag(hit, c, Group::UsedBy));
            }
        }
    }
    let key = |h: &Hit| (h.group.clone(), h.path.clone(), h.line);
    out.needs.sort_by_cached_key(key);
    out.used_by.sort_by_cached_key(key);
    out
}

fn tag(mut hit: Hit, c: String, group: fn(String) -> Group) -> Hit {
    hit.group = Some(group(c.clone()));
    hit.crate_name = Some(c);
    hit
}

fn deps_cycles(d: &Deps) -> Vec<Cycle> {
    let mut cycles = Vec::new();
    for (i, n) in d.needs.iter().enumerate() {
        let c = &n.crate_name;
        if i > 0 && d.needs[i - 1].crate_name == *c {
            continue;
        }
        let mut users = d.used_by.iter().filter(|h| h.crate_name == *c);
        let first = users.clone().next();
        if let Some(u) = users.find(|h| !h.is_test).or(first) {
            cycles.push(Cycle {
                crate_name: c.clone().unwrap_or_default(),
                needs: n.enclosing.clone().unwrap_or_default(),
                used_by: u.enclosing.clone().unwrap_or_else(|| u.path.clone()),
            });
        }
    }
    cycles
}

pub fn is_path_module(module: &str) -> bool {
    module.contains('/') || module.ends_with(".rs")
}

pub fn deps(g: &Graph, module: &str) -> Option<Deps> {
    let is_file = is_path_module(module);
    let members = deps_members(g, module, is_file);
    if members.is_empty() {
        return None;
    }
    let mut out = deps_refs(g, module, is_file, &members);
    out.cycles = deps_cycles(&out);
    Some(out)
}
