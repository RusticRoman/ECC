use std::borrow::Cow;
use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use protobuf::Message;
use scip::symbol::{is_local_symbol, parse_symbol};
use scip::types::descriptor::Suffix;
use scip::types::symbol_information::Kind as ScipKind;
use scip::types::{Descriptor, Document, Index, SymbolInformation, SymbolRole};

use crate::model::{
    crate_key, pick_owner, same_crate, under, Def, Graph, GraphError, Kind, Loc, Ref, RootIndex,
};
use crate::ranges::{innermost, Span};

struct Parsed {
    crate_name: String,
    descriptors: Vec<Descriptor>,
}

impl Parsed {
    fn of(symbol: &str) -> Option<Parsed> {
        let s = parse_symbol(symbol).ok()?;
        Some(Parsed {
            crate_name: s.package.name.clone(),
            descriptors: s.descriptors,
        })
    }

    fn suffix(&self, i: usize) -> Suffix {
        suffix(&self.descriptors[i])
    }

    fn impl_params(&self, i: usize) -> Vec<&str> {
        self.descriptors[i + 1..]
            .iter()
            .take_while(|d| suffix(d) == Suffix::TypeParameter)
            .map(|d| d.name.as_str())
            .collect()
    }

    fn display(&self) -> String {
        let mut parts = vec![crate_key(&self.crate_name)];
        let mut i = 0;
        while i < self.descriptors.len() {
            let d = &self.descriptors[i];
            let suffix = self.suffix(i);
            if suffix == Suffix::Type && d.name == "impl" {
                let params = self.impl_params(i);
                parts.extend(params.first().map(|s| base_name(s)));
                i += 1 + params.len();
                continue;
            }
            if NAMED.contains(&suffix) && !(suffix == Suffix::Namespace && d.name == "crate") {
                parts.push(d.name.clone());
            }
            i += 1;
        }
        parts.join("::")
    }

    fn in_tests_module(&self) -> bool {
        self.descriptors
            .iter()
            .any(|d| d.name == "tests" && suffix(d) == Suffix::Namespace)
    }

    fn trait_impl(&self) -> Option<(String, String)> {
        let n = self.descriptors.len();
        let last = self.descriptors.last()?;
        if self.suffix(n - 1) != Suffix::Method {
            return None;
        }
        let i = (0..n)
            .rev()
            .find(|&i| self.suffix(i) == Suffix::Type && self.descriptors[i].name == "impl")?;
        let params = self.impl_params(i);
        match params[..] {
            [_, .., tr] if i + 1 + params.len() == n - 1 => {
                Some((base_name(tr), last.name.clone()))
            }
            _ => None,
        }
    }

    fn type_name(&self) -> Option<&str> {
        let n = self.descriptors.len();
        let d = self.descriptors.last()?;
        (self.suffix(n - 1) == Suffix::Type && d.name != "impl").then_some(d.name.as_str())
    }
}

const NAMED: [Suffix; 5] = [
    Suffix::Namespace,
    Suffix::Type,
    Suffix::Term,
    Suffix::Method,
    Suffix::Macro,
];

fn suffix(d: &Descriptor) -> Suffix {
    d.suffix.enum_value_or_default()
}

fn base_name(raw: &str) -> String {
    let path = raw.trim_matches('`').split('<').next().unwrap_or(raw);
    path.rsplit("::").next().unwrap_or(path).to_string()
}

fn kind_of(info: Option<&SymbolInformation>, parsed: &Parsed) -> Kind {
    match info.and_then(|i| i.kind.enum_value().ok()) {
        Some(ScipKind::Function) => Kind::Function,
        Some(
            ScipKind::Method
            | ScipKind::TraitMethod
            | ScipKind::StaticMethod
            | ScipKind::AbstractMethod
            | ScipKind::ProtocolMethod
            | ScipKind::PureVirtualMethod
            | ScipKind::SingletonMethod,
        ) => Kind::Method,
        Some(ScipKind::Struct) => Kind::Struct,
        Some(ScipKind::Enum) => Kind::Enum,
        Some(ScipKind::Trait) => Kind::Trait,
        Some(ScipKind::Field) => Kind::Field,
        Some(ScipKind::Module | ScipKind::Namespace | ScipKind::Package) => Kind::Module,
        Some(_) => Kind::Other,
        None => match parsed.descriptors.last().map(suffix) {
            Some(Suffix::Method) => Kind::Function,
            Some(Suffix::Namespace) => Kind::Module,
            _ => Kind::Other,
        },
    }
}

fn use_body(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if let Some(r) = t.strip_prefix("use ") {
        return Some(r);
    }
    let r = t.strip_prefix("pub")?;
    let r = match r.strip_prefix('(') {
        Some(r) => r.split_once(')')?.1,
        None => r,
    };
    if !r.starts_with(char::is_whitespace) {
        return None;
    }
    r.trim_start().strip_prefix("use ")
}

fn import_lines(text: &[&str]) -> Vec<bool> {
    let mut open = false;
    text.iter()
        .map(|line| {
            open |= use_body(line).is_some();
            let hit = open;
            if open && line.contains(';') {
                open = false;
            }
            hit
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lead {
    Lib,
    Own,
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn first_segment(body: &str) -> &str {
    let body = body.trim_start();
    let body = body.strip_prefix("::").unwrap_or(body).trim_start();
    let end = body.find(|c: char| !is_ident(c)).unwrap_or(body.len());
    &body[..end]
}

fn use_at<'t>(text: &[&'t str], line: usize) -> Option<&'t str> {
    for i in (0..=line).rev() {
        let l = text.get(i)?;
        if i < line && l.contains(';') {
            return None;
        }
        if let Some(body) = use_body(l) {
            return Some(body);
        }
    }
    None
}

fn names(statement: &str, name: &str) -> bool {
    statement.split(|c: char| !is_ident(c)).any(|w| w == name)
}

fn use_naming<'t>(text: &[&'t str], name: &str) -> Option<&'t str> {
    let mut i = 0;
    while i < text.len() {
        let Some(body) = use_body(text[i]) else {
            i += 1;
            continue;
        };
        let mut statement = body.to_string();
        while !text[i].contains(';') && i + 1 < text.len() {
            i += 1;
            statement.push(' ');
            statement.push_str(text[i]);
        }
        let statement = statement.split(';').next().unwrap_or_default();
        if names(statement, name) {
            return Some(body);
        }
        i += 1;
    }
    None
}

fn path_lead(before: &str) -> Option<&str> {
    let mut first = None;
    let mut rest = before;
    while let Some(r) = rest.strip_suffix("::") {
        let prefix = r.trim_end_matches(is_ident);
        if prefix.len() == r.len() {
            break;
        }
        first = Some(&r[prefix.len()..]);
        rest = prefix;
    }
    first
}

pub(crate) fn lead(
    text: &[&str],
    line: u32,
    col: u32,
    name: &str,
    lib: &str,
    import: bool,
) -> Lead {
    let line = line as usize;
    let Some(l) = text.get(line) else {
        return Lead::Own;
    };
    let col = col as usize;
    if !l.is_char_boundary(col) {
        return Lead::Own;
    }
    let first = match import.then(|| use_at(text, line)).flatten() {
        Some(body) => Some(first_segment(body)),
        None => match path_lead(&l[..col]) {
            Some(seg)
                if !matches!(seg, "crate" | "self" | "super" | "Self") && !same_crate(lib, seg) =>
            {
                use_naming(text, seg).map(first_segment)
            }
            Some(seg) => Some(seg),
            None => use_naming(text, name).map(first_segment),
        },
    };
    match first {
        Some(seg) if same_crate(lib, seg) => Lead::Lib,
        _ => Lead::Own,
    }
}

pub(crate) fn display_of(symbol: &str) -> Option<String> {
    Parsed::of(raw_symbol(symbol)).map(|p| strip_generics(&p.display()))
}

pub(crate) fn strip_generics(text: &str) -> String {
    let mut depth = 0usize;
    text.chars()
        .filter(|&c| {
            match c {
                '<' => depth += 1,
                '>' => depth = depth.saturating_sub(1),
                _ => return depth == 0,
            }
            false
        })
        .collect()
}

pub(crate) fn is_test_path(path: &str) -> bool {
    path.split('/')
        .any(|seg| seg == "tests" || seg == "tests.rs")
}

pub(crate) fn normalize(dir: &str, rel: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for part in dir.split('/').chain(rel.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            p => out.push(p),
        }
    }
    out.join("/")
}

fn read_index(git_root: &Path, root: &RootIndex) -> Result<Index, GraphError> {
    let path = git_root.join(&root.scip);
    let bytes = std::fs::read(&path)?;
    Index::parse_from_bytes(&bytes).map_err(|e| GraphError::Decode {
        path,
        message: e.to_string(),
    })
}

pub(crate) fn raw_symbol(key: &str) -> &str {
    key.split_once(KEY_SEP).map_or(key, |(raw, _)| raw)
}

const KEY_SEP: &str = " @ ";

#[derive(Default)]
struct Keys {
    shared: HashMap<String, Vec<String>>,
}

impl Keys {
    fn of(docs: &[(&str, &Document)]) -> Keys {
        let mut first: HashMap<&str, &str> = HashMap::new();
        let mut paths: HashMap<&str, Vec<&str>> = HashMap::new();
        for (path, doc) in docs {
            for occ in &doc.occurrences {
                if !global(&occ.symbol) || !is_def(occ.symbol_roles) {
                    continue;
                }
                let p0 = *first.entry(&occ.symbol).or_insert(path);
                if p0 != *path {
                    let v = paths.entry(&occ.symbol).or_insert_with(|| vec![p0]);
                    if !v.contains(path) {
                        v.push(path);
                    }
                }
            }
        }
        let shared = paths
            .into_iter()
            .map(|(s, mut v)| {
                v.sort_by_key(|p| (target_rank(p), *p));
                (s.to_string(), v.into_iter().map(str::to_string).collect())
            })
            .collect();
        Keys { shared }
    }

    fn def<'a>(&self, symbol: &'a str, path: &str) -> Cow<'a, str> {
        if self.shared.contains_key(symbol) {
            Cow::Owned(format!("{symbol}{KEY_SEP}{path}"))
        } else {
            Cow::Borrowed(symbol)
        }
    }

    fn target<'a>(
        &self,
        symbol: &'a str,
        from: &str,
        lead: Lead,
        same_package: bool,
    ) -> Cow<'a, str> {
        let Some(paths) = self.shared.get(symbol) else {
            return Cow::Borrowed(symbol);
        };
        let lib = paths
            .first()
            .filter(|p| (!same_package || lead == Lead::Lib) && target_rank(p) == 0);
        let pick = match lib {
            Some(p) => p.as_str(),
            None if paths.iter().any(|p| p == from) => from,
            None => paths
                .iter()
                .min_by_key(|p| Reverse(ancestor_depth(p, from)))
                .map_or("", String::as_str),
        };
        Cow::Owned(format!("{symbol}{KEY_SEP}{pick}"))
    }
}

fn target_rank(path: &str) -> u8 {
    let p = format!("/{path}");
    if is_test_path(path) {
        6
    } else if p.ends_with("/build.rs") {
        5
    } else if p.contains("/benches/") {
        4
    } else if p.contains("/examples/") {
        3
    } else if p.contains("/src/bin/") {
        2
    } else if p.ends_with("/src/main.rs") {
        1
    } else {
        0
    }
}

fn ancestor_depth(def_file: &str, from: &str) -> Option<usize> {
    let dir = def_file.rsplit_once('/').map_or("", |(d, _)| d);
    under(from, dir).then(|| dir.split('/').filter(|s| !s.is_empty()).count())
}

fn global(s: &str) -> bool {
    !s.is_empty() && !is_local_symbol(s)
}

fn is_def(roles: i32) -> bool {
    roles & SymbolRole::Definition as i32 != 0
}

#[derive(Default)]
struct Builder {
    graph: Graph,
    keys: Keys,
    seen: HashSet<(String, u32, String)>,
}

impl Builder {
    fn add_document(&mut self, git_root: &Path, path: &str, doc: &Document) {
        let source: OnceCell<String> = OnceCell::new();
        let text: OnceCell<(Vec<&str>, Vec<bool>)> = OnceCell::new();
        let own_crate = doc
            .occurrences
            .iter()
            .filter(|o| global(&o.symbol) && is_def(o.symbol_roles))
            .find_map(|o| Parsed::of(&o.symbol))
            .map(|p| p.crate_name);
        let info: HashMap<&str, &SymbolInformation> =
            doc.symbols.iter().map(|s| (s.symbol.as_str(), s)).collect();
        let bodies: Vec<(Span, Cow<str>)> = doc
            .occurrences
            .iter()
            .filter(|o| global(&o.symbol) && is_def(o.symbol_roles))
            .filter_map(|o| {
                Some((
                    Span::from_scip(&o.enclosing_range)?,
                    self.keys.def(&o.symbol, path),
                ))
            })
            .collect();
        for occ in &doc.occurrences {
            let Some(span) = Span::from_scip(&occ.range) else {
                continue;
            };
            if !global(&occ.symbol) {
                continue;
            }
            let loc = Loc {
                path: path.to_string(),
                line: span.start.line + 1,
            };
            if is_def(occ.symbol_roles) {
                let body = Span::from_scip(&occ.enclosing_range)
                    .map(|b| (b.start.line + 1, b.end.line + 1));
                self.add_def(
                    &occ.symbol,
                    info.get(occ.symbol.as_str()).copied(),
                    loc,
                    body,
                );
            } else if self
                .seen
                .insert((loc.path.clone(), loc.line, occ.symbol.clone()))
            {
                let enclosing = innermost(&bodies, &span).map(|c| c.to_string());
                let (lines, imports) = text.get_or_init(|| {
                    let lines: Vec<&str> = source
                        .get_or_init(|| {
                            std::fs::read_to_string(git_root.join(path)).unwrap_or_default()
                        })
                        .lines()
                        .collect();
                    let imports = import_lines(&lines);
                    (lines, imports)
                });
                let import = imports
                    .get(span.start.line as usize)
                    .copied()
                    .unwrap_or(false);
                let shared = self.keys.shared.contains_key(&occ.symbol);
                let (how, same_package) = match shared.then(|| Parsed::of(&occ.symbol)).flatten() {
                    Some(p) => {
                        let name = p.descriptors.last().map_or("", |d| d.name.as_str());
                        (
                            lead(
                                lines,
                                span.start.line,
                                span.start.col,
                                name,
                                &p.crate_name,
                                import,
                            ),
                            own_crate.as_ref().is_none_or(|c| *c == p.crate_name),
                        )
                    }
                    None => (Lead::Own, true),
                };
                self.graph
                    .refs
                    .entry(
                        self.keys
                            .target(&occ.symbol, path, how, same_package)
                            .into_owned(),
                    )
                    .or_default()
                    .push(Ref {
                        loc,
                        enclosing,
                        import,
                    });
            }
        }
    }

    fn add_def(
        &mut self,
        symbol: &str,
        info: Option<&SymbolInformation>,
        loc: Loc,
        body: Option<(u32, u32)>,
    ) {
        let key = self.keys.def(symbol, &loc.path);
        if self.graph.def_at.contains_key(key.as_ref()) {
            return;
        }
        let Some(parsed) = Parsed::of(symbol) else {
            return;
        };
        let name = info
            .map(|i| i.display_name.clone())
            .filter(|n| !n.is_empty())
            .or_else(|| parsed.descriptors.last().map(|d| d.name.clone()))
            .unwrap_or_default();
        let def = Def {
            symbol: key.into_owned(),
            name,
            display: parsed.display(),
            crate_name: parsed.crate_name.clone(),
            kind: kind_of(info, &parsed),
            is_test: is_test_path(&loc.path) || parsed.in_tests_module(),
            loc,
            body,
        };
        self.graph
            .def_at
            .insert(def.symbol.clone(), self.graph.defs.len());
        self.graph.defs.push(def);
    }

    fn finish(mut self) -> Graph {
        let g = &mut self.graph;
        for refs in g.refs.values_mut() {
            refs.sort_by(|a, b| a.loc.cmp(&b.loc));
        }
        for (target, refs) in &g.refs {
            for (i, r) in refs.iter().enumerate() {
                if let Some(enc) = &r.enclosing {
                    g.inside
                        .entry(enc.clone())
                        .or_default()
                        .push((target.clone(), i));
                }
            }
        }
        link_traits(g, &self.keys);
        self.graph
    }
}

fn link_traits(g: &mut Graph, keys: &Keys) {
    let mut types: HashMap<String, Vec<(&str, String)>> = HashMap::new();
    for s in g
        .defs
        .iter()
        .map(|d| d.symbol.as_str())
        .chain(g.refs.keys().map(String::as_str))
    {
        let Some(p) = Parsed::of(raw_symbol(s)) else {
            continue;
        };
        if let Some(name) = p.type_name() {
            types
                .entry(name.to_string())
                .or_default()
                .push((s, p.crate_name));
        }
    }
    let mut links: Vec<(String, String)> = Vec::new();
    for def in &g.defs {
        let Some(p) = Parsed::of(raw_symbol(&def.symbol)) else {
            continue;
        };
        let Some((name, method)) = p.trait_impl() else {
            continue;
        };
        let Some(cands) = types.get(&name) else {
            continue;
        };
        let in_file = |t: &str| {
            g.refs
                .get(t)
                .is_some_and(|rs| rs.iter().any(|r| r.loc.path == def.loc.path))
        };
        let mut chosen: Vec<&str> = cands
            .iter()
            .map(|(t, _)| *t)
            .filter(|t| in_file(t))
            .collect();
        if chosen.is_empty() {
            chosen = cands
                .iter()
                .filter(|(_, c)| *c == def.crate_name)
                .map(|(t, _)| *t)
                .collect();
        }
        if chosen.is_empty() {
            chosen = cands.iter().map(|(t, _)| *t).collect();
        }
        chosen.sort_unstable();
        chosen.dedup();
        links.extend(chosen.into_iter().map(|t| {
            let method = format!("{}{method}().", raw_symbol(t));
            (
                def.symbol.clone(),
                keys.target(&method, &def.loc.path, Lead::Own, true)
                    .into_owned(),
            )
        }));
    }
    for (imp, tr) in links {
        g.impls.entry(tr.clone()).or_default().push(imp.clone());
        g.traits.entry(imp).or_default().push(tr);
    }
    for v in g.impls.values_mut().chain(g.traits.values_mut()) {
        v.sort();
        v.dedup();
    }
}

impl Graph {
    pub(crate) fn def_in(&self, raw: &str, path: &str) -> Option<&Def> {
        self.def(&format!("{raw}{KEY_SEP}{path}"))
            .or_else(|| self.def(raw))
    }

    pub fn load(git_root: &Path, roots: &[RootIndex]) -> Result<Graph, GraphError> {
        if roots.is_empty() {
            return Err(GraphError::NoIndex);
        }
        let indexes = roots
            .iter()
            .map(|r| read_index(git_root, r))
            .collect::<Result<Vec<_>, _>>()?;
        let paths: Vec<Vec<String>> = roots
            .iter()
            .zip(&indexes)
            .map(|(root, index)| {
                index
                    .documents
                    .iter()
                    .map(|doc| normalize(&root.dir, &doc.relative_path))
                    .collect()
            })
            .collect();
        let mut indexed_by: HashMap<&str, Vec<&RootIndex>> = HashMap::new();
        for (root, root_paths) in roots.iter().zip(&paths) {
            for path in root_paths {
                indexed_by.entry(path).or_default().push(root);
            }
        }
        let mut docs: Vec<(&str, &Document)> = Vec::new();
        for ((root, index), root_paths) in roots.iter().zip(&indexes).zip(&paths) {
            for (doc, path) in index.documents.iter().zip(root_paths) {
                let owner = pick_owner(path, indexed_by[path.as_str()].iter().copied());
                if owner.is_some_and(|o| std::ptr::eq(o, root)) {
                    docs.push((path, doc));
                }
            }
        }
        let mut b = Builder {
            keys: Keys::of(&docs),
            ..Builder::default()
        };
        for (path, doc) in docs {
            b.add_document(git_root, path, doc);
        }
        Ok(b.finish())
    }
}
