use std::collections::{HashMap, HashSet};
use std::path::Path;

use protobuf::Message;
use scip::symbol::{is_local_symbol, parse_symbol};
use scip::types::descriptor::Suffix;
use scip::types::symbol_information::Kind as ScipKind;
use scip::types::{Descriptor, Document, Index, SymbolInformation, SymbolRole};

use crate::model::{pick_owner, Def, Graph, GraphError, Kind, Loc, Ref, RootIndex};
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
        let mut parts = vec![self.crate_name.replace('-', "_")];
        let mut i = 0;
        while i < self.descriptors.len() {
            let d = &self.descriptors[i];
            let suffix = self.suffix(i);
            if suffix == Suffix::Type && d.name == "impl" {
                let params = self.impl_params(i);
                parts.extend(params.first().map(|s| s.to_string()));
                i += 1 + params.len();
                continue;
            }
            let named = [
                Suffix::Namespace,
                Suffix::Type,
                Suffix::Term,
                Suffix::Method,
                Suffix::Macro,
            ];
            if named.contains(&suffix) && !(suffix == Suffix::Namespace && d.name == "crate") {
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
        match self.impl_params(i)[..] {
            [_, tr] if i + 3 == n - 1 => Some((trait_name(tr), last.name.clone())),
            _ => None,
        }
    }

    fn trait_method(&self) -> Option<(String, String)> {
        let n = self.descriptors.len();
        if n < 2 || self.suffix(n - 1) != Suffix::Method || self.suffix(n - 2) != Suffix::Type {
            return None;
        }
        let ty = &self.descriptors[n - 2].name;
        (ty != "impl").then(|| (ty.clone(), self.descriptors[n - 1].name.clone()))
    }
}

fn suffix(d: &Descriptor) -> Suffix {
    d.suffix.enum_value_or_default()
}

fn trait_name(raw: &str) -> String {
    raw.trim_matches('`')
        .split('<')
        .next()
        .unwrap_or(raw)
        .to_string()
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
        None => match parsed
            .descriptors
            .last()
            .map(|d| d.suffix.enum_value_or_default())
        {
            Some(Suffix::Method) => Kind::Function,
            Some(Suffix::Namespace) => Kind::Module,
            _ => Kind::Other,
        },
    }
}

fn is_test_path(path: &str) -> bool {
    path.split('/').any(|seg| seg == "tests") || path.ends_with("tests.rs")
}

fn normalize(dir: &str, rel: &str) -> String {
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

#[derive(Default)]
struct Builder {
    graph: Graph,
    seen: HashSet<(String, u32, String)>,
}

impl Builder {
    fn add_document(&mut self, path: &str, doc: &Document) {
        let info: HashMap<&str, &SymbolInformation> =
            doc.symbols.iter().map(|s| (s.symbol.as_str(), s)).collect();
        let global = |s: &str| !s.is_empty() && !is_local_symbol(s);
        let is_def = |roles: i32| roles & SymbolRole::Definition as i32 != 0;
        let bodies: Vec<(Span, &str)> = doc
            .occurrences
            .iter()
            .filter(|o| global(&o.symbol) && is_def(o.symbol_roles))
            .filter_map(|o| Some((Span::from_scip(&o.enclosing_range)?, o.symbol.as_str())))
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
                let enclosing = innermost(&bodies, &span).map(|s| s.to_string());
                self.graph
                    .refs
                    .entry(occ.symbol.clone())
                    .or_default()
                    .push(Ref {
                        symbol: occ.symbol.clone(),
                        loc,
                        enclosing,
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
        if self.graph.def_at.contains_key(symbol) {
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
            symbol: symbol.to_string(),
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
        link_traits(g);
        self.graph
    }
}

fn link_traits(g: &mut Graph) {
    let symbols: HashSet<&str> = g
        .defs
        .iter()
        .map(|d| d.symbol.as_str())
        .chain(g.refs.keys().map(String::as_str))
        .collect();
    let mut methods: HashMap<(String, String), Vec<(&str, String)>> = HashMap::new();
    let mut impls: Vec<(&str, String, (String, String))> = Vec::new();
    for &s in &symbols {
        let Some(p) = Parsed::of(s) else { continue };
        if let Some(key) = p.trait_method() {
            methods.entry(key).or_default().push((s, p.crate_name));
        } else if let Some(key) = p.trait_impl() {
            impls.push((s, p.crate_name, key));
        }
    }
    let mut links: Vec<(String, String)> = Vec::new();
    for (imp, krate, key) in impls {
        let Some(cands) = methods.get(&key) else {
            continue;
        };
        let pick = cands.iter().min_by_key(|(s, c)| (*c != krate, *s));
        if let Some((tr, _)) = pick {
            links.push((imp.to_string(), tr.to_string()));
        }
    }
    for (imp, tr) in links {
        g.impls.entry(tr.clone()).or_default().push(imp.clone());
        g.traits.insert(imp, tr);
    }
    for v in g.impls.values_mut() {
        v.sort();
    }
}

impl Graph {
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
        let mut b = Builder::default();
        for ((root, index), root_paths) in roots.iter().zip(&indexes).zip(&paths) {
            for (doc, path) in index.documents.iter().zip(root_paths) {
                let owner = pick_owner(path, indexed_by[path.as_str()].iter().copied());
                if owner.is_some_and(|o| std::ptr::eq(o, root)) {
                    b.add_document(path, doc);
                }
            }
        }
        Ok(b.finish())
    }
}
