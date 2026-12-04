use std::collections::HashMap;
use std::path::PathBuf;

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct Loc {
    pub path: String,
    pub line: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Function,
    Method,
    Struct,
    Enum,
    Trait,
    Field,
    Module,
    Other,
}

#[derive(Debug, Clone, Serialize)]
pub struct Def {
    pub symbol: String,
    pub name: String,
    pub display: String,
    pub crate_name: String,
    pub kind: Kind,
    pub loc: Loc,
    pub body: Option<(u32, u32)>,
    pub is_test: bool,
}

impl Def {
    pub fn is_fn(&self) -> bool {
        matches!(self.kind, Kind::Function | Kind::Method)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Ref {
    pub loc: Loc,
    pub enclosing: Option<String>,
    pub import: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootIndex {
    pub name: String,
    pub dir: String,
    pub scip: PathBuf,
    pub members: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum GraphError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("cannot decode SCIP index {}: {message}", path.display())]
    Decode { path: PathBuf, message: String },
    #[error("no SCIP index to load")]
    NoIndex,
    #[error("not in a git repo")]
    NotGitRepo,
    #[error("no Cargo roots under {}", git_root.display())]
    NoRoots { git_root: PathBuf },
    #[error("cargo metadata failed in {dir}: {message}")]
    Metadata { dir: String, message: String },
    #[error("rust-analyzer missing; run: rustup component add rust-analyzer")]
    IndexerMissing,
    #[error("indexer failed in {dir}: {message}")]
    Indexer { dir: String, message: String },
    #[error("rebuild already running{}", pid.map(|p| format!(" (pid {p})")).unwrap_or_default())]
    Locked { pid: Option<i32> },
    #[error("git: {message}")]
    Git { message: String },
    #[error("health needs a Cargo root: cd into one or pass --root (roots: {dirs})")]
    NeedsRoot { dirs: String },
}

#[derive(Debug, Default)]
pub struct Graph {
    pub(crate) defs: Vec<Def>,
    pub(crate) def_at: HashMap<String, usize>,
    pub(crate) refs: HashMap<String, Vec<Ref>>,
    pub(crate) inside: HashMap<String, Vec<(String, usize)>>,
    pub(crate) impls: HashMap<String, Vec<String>>,
    pub(crate) traits: HashMap<String, Vec<String>>,
}

impl Graph {
    pub fn def(&self, symbol: &str) -> Option<&Def> {
        self.def_at.get(symbol).map(|&i| &self.defs[i])
    }

    pub fn defs(&self) -> impl Iterator<Item = &Def> {
        self.defs.iter()
    }

    pub fn refs_to(&self, symbol: &str) -> &[Ref] {
        self.refs.get(symbol).map_or(&[], Vec::as_slice)
    }

    pub fn refs_in(&self, symbol: &str) -> Vec<(&str, &Ref)> {
        self.inside
            .get(symbol)
            .into_iter()
            .flatten()
            .map(|(target, i)| (target.as_str(), &self.refs[target][*i]))
            .collect()
    }

    pub fn enclosing_def(&self, r: &Ref) -> Option<&Def> {
        r.enclosing.as_deref().and_then(|s| self.def(s))
    }

    pub fn impls_of(&self, trait_method: &str) -> &[String] {
        self.impls.get(trait_method).map_or(&[], Vec::as_slice)
    }

    pub fn traits_of(&self, impl_method: &str) -> &[String] {
        self.traits.get(impl_method).map_or(&[], Vec::as_slice)
    }

    pub fn fn_at(&self, path: &str, line: u32) -> Option<&Def> {
        fn_at_line(&self.fns_in(path), line)
    }

    pub(crate) fn fns_in(&self, path: &str) -> Vec<&Def> {
        self.defs
            .iter()
            .filter(|d| d.is_fn() && d.loc.path == path)
            .collect()
    }
}

pub(crate) fn fn_at_line<'a>(fns: &[&'a Def], line: u32) -> Option<&'a Def> {
    fns.iter()
        .copied()
        .find(|d| d.loc.line == line)
        .or_else(|| fn_around(fns, line, line))
}

pub(crate) fn fn_around<'a>(fns: &[&'a Def], first: u32, last: u32) -> Option<&'a Def> {
    fns.iter()
        .filter_map(|&d| {
            d.body
                .filter(|&(start, end)| start <= first && last <= end)
                .map(|(start, end)| (end - start, d))
        })
        .min_by_key(|&(len, _)| len)
        .map(|(_, d)| d)
}

pub(crate) fn crate_key(name: &str) -> String {
    name.replace('-', "_")
}

pub(crate) fn same_crate(name: &str, key: &str) -> bool {
    name.len() == key.len()
        && name
            .bytes()
            .zip(key.bytes())
            .all(|(a, b)| a == b || (a == b'-' && b == b'_'))
}

pub fn owner_of<'a>(file: &str, roots: &'a [RootIndex]) -> Option<&'a RootIndex> {
    pick_owner(
        file,
        roots
            .iter()
            .filter(|r| under(file, &r.dir) || r.members.iter().any(|m| under(file, m))),
    )
}

pub(crate) fn pick_owner<'a>(
    file: &str,
    candidates: impl Iterator<Item = &'a RootIndex>,
) -> Option<&'a RootIndex> {
    let rank = |a: &&RootIndex, b: &&RootIndex| (a.dir.len(), &a.dir).cmp(&(b.dir.len(), &b.dir));
    let candidates: Vec<&RootIndex> = candidates.collect();
    candidates
        .iter()
        .copied()
        .filter(|r| r.members.iter().any(|m| under(file, m)))
        .min_by(rank)
        .or_else(|| candidates.iter().copied().min_by(rank))
}

pub(crate) fn under(file: &str, dir: &str) -> bool {
    dir.is_empty()
        || file
            .strip_prefix(dir)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}
