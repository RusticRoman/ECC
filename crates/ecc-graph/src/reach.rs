use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use crate::load::{display_of, raw_symbol, strip_generics};
use crate::model::{crate_key, same_crate, Def, Graph, Kind, Ref};
use crate::query::{
    crate_main, def_hit, deps_members, is_path_module, ref_hit, resolve, Hit, Resolved, Sources,
};
use crate::testfns::test_kind;

pub enum Target<'a> {
    Defs(Vec<&'a Def>),
    External(Vec<&'a str>),
}

fn is_fn(d: &Def) -> bool {
    matches!(d.kind, Kind::Function | Kind::Method)
}

fn same_segment(have: &str, want: &str) -> bool {
    have == want || (want == "std" && matches!(have, "core" | "alloc"))
}

fn names_external(display: &str, want: &[&str]) -> bool {
    let have: Vec<&str> = display.split("::").collect();
    let (Some((last, want_rest)), Some((have_last, have_rest))) =
        (want.split_last(), have.split_last())
    else {
        return false;
    };
    if have_last != last {
        return false;
    }
    let mut rest = have_rest.iter();
    want_rest.iter().all(|w| rest.any(|h| same_segment(h, w)))
}

pub fn target<'a>(g: &'a Graph, input: &str) -> Option<Target<'a>> {
    match resolve(g, input) {
        Resolved::One(d) => return Some(Target::Defs(vec![d])),
        Resolved::Many(defs) => return Some(Target::Defs(defs)),
        Resolved::None => {}
    }
    let path = strip_generics(input.trim_end_matches('!'));
    let want: Vec<&str> = path.split("::").filter(|s| !s.is_empty()).collect();
    let last = want.last()?;
    let mut found: Vec<&str> = g
        .refs
        .keys()
        .map(String::as_str)
        .filter(|s| raw_symbol(s).contains(last) && g.def(s).is_none())
        .filter(|s| display_of(s).is_some_and(|d| names_external(&d, &want)))
        .collect();
    found.sort_unstable();
    (!found.is_empty()).then_some(Target::External(found))
}

pub fn sources<'a>(g: &'a Graph, input: &str) -> Vec<&'a Def> {
    let mut found: Vec<&Def> = match resolve(g, input) {
        Resolved::One(d) => vec![d],
        Resolved::Many(defs) => defs,
        Resolved::None => Vec::new(),
    };
    found.retain(|d| is_fn(d));
    if found.is_empty() {
        let members = deps_members(g, input, is_path_module(input));
        found = members
            .into_iter()
            .filter_map(|s| g.def(s))
            .filter(|d| is_fn(d))
            .collect();
    }
    found.sort_by(|a, b| a.loc.cmp(&b.loc));
    found.dedup_by(|a, b| a.symbol == b.symbol);
    found
}

#[derive(Clone, Copy)]
struct Step<'a> {
    from: &'a str,
    site: &'a Ref,
    via_impl: bool,
}

struct Walk<'a> {
    seen: HashMap<&'a str, Option<Step<'a>>>,
    found: Option<Step<'a>>,
}

fn walk<'a>(g: &'a Graph, from: &[&'a Def], goal: impl Fn(&str) -> bool) -> Walk<'a> {
    let mut w = Walk {
        seen: from.iter().map(|d| (d.symbol.as_str(), None)).collect(),
        found: None,
    };
    let mut queue: VecDeque<&str> = from.iter().map(|d| d.symbol.as_str()).collect();
    while let Some(sym) = queue.pop_front() {
        let mut calls: Vec<(&str, &Ref)> = g
            .refs_in(sym)
            .into_iter()
            .filter(|(_, r)| !r.import)
            .collect();
        calls.sort_by(|a, b| (&a.1.loc, a.0).cmp(&(&b.1.loc, b.0)));
        for (t, site) in calls {
            let callee = g.def(t).is_some_and(is_fn);
            let impls = if callee { g.impls_of(t) } else { &[] };
            let next = std::iter::once((t, false)).chain(impls.iter().map(|i| (i.as_str(), true)));
            for (t, via_impl) in next {
                let step = Step {
                    from: sym,
                    site,
                    via_impl,
                };
                if goal(t) {
                    w.found = Some(step);
                    return w;
                }
                if !w.seen.contains_key(t) && g.def(t).is_some_and(is_fn) {
                    w.seen.insert(t, Some(step));
                    queue.push_back(t);
                }
            }
        }
    }
    w
}

pub fn reaches(g: &Graph, from: &[&Def], to: &Target) -> Option<Vec<Hit>> {
    let goal: HashSet<&str> = match to {
        Target::Defs(defs) => defs.iter().map(|d| d.symbol.as_str()).collect(),
        Target::External(syms) => syms.iter().copied().collect(),
    };
    if from.iter().any(|d| goal.contains(d.symbol.as_str())) {
        return Some(Vec::new());
    }
    let w = walk(g, from, |s| goal.contains(s));
    let mut steps = vec![w.found?];
    while let Some(Some(prev)) = steps.last().and_then(|s| w.seen.get(s.from)) {
        steps.push(*prev);
    }
    let hits = steps
        .iter()
        .rev()
        .zip(1..)
        .map(|(s, depth)| ref_hit(g, s.site, s.via_impl.then(|| "impl".into()), depth))
        .collect();
    Some(hits)
}

pub(crate) fn reached<'a>(g: &'a Graph, from: &[&'a Def]) -> HashSet<&'a str> {
    walk(g, from, |_| false).seen.into_keys().collect()
}

pub struct Untested {
    pub hits: Vec<Hit>,
    pub reached: usize,
    pub total: usize,
    pub unreadable: Vec<String>,
}

pub fn untested(g: &Graph, crate_filter: Option<&str>, all: bool, root: &Path) -> Option<Untested> {
    let want = crate_filter.map(crate_key);
    if let Some(c) = &want {
        if !g.defs().any(|d| same_crate(&d.crate_name, c)) {
            return None;
        }
    }
    let mut src = Sources::new(root);
    let mut tests: Vec<&Def> = Vec::new();
    let mut candidates: Vec<&Def> = Vec::new();
    for d in g.defs().filter(|d| is_fn(d)) {
        if test_kind(&mut src, d).is_some() {
            tests.push(d);
            continue;
        }
        if d.is_test
            || crate_main(d)
            || want
                .as_deref()
                .is_some_and(|c| !same_crate(&d.crate_name, c))
        {
            continue;
        }
        if !all {
            if !g.traits_of(&d.symbol).is_empty() {
                continue;
            }
            src.def_files.insert(d.loc.path.clone());
            let is_pub = src
                .line(&d.loc.path, d.loc.line)
                .is_some_and(|l| l.starts_with("pub ") || l.starts_with("pub("));
            if !is_pub {
                continue;
            }
        }
        candidates.push(d);
    }
    let seen = reached(g, &tests);
    let total = candidates.len();
    let mut hits: Vec<Hit> = candidates
        .into_iter()
        .filter(|d| !seen.contains(d.symbol.as_str()))
        .map(def_hit)
        .collect();
    hits.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    Some(Untested {
        reached: total - hits.len(),
        total,
        hits,
        unreadable: src.unreadable(),
    })
}
