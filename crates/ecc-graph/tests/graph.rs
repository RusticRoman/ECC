use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ecc_graph::{owner_of, Def, Graph, RootIndex};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn ws_root() -> RootIndex {
    RootIndex {
        name: "ws".into(),
        dir: "ws".into(),
        scip: fixtures().join("mini-ws.scip"),
        members: vec!["ws/alpha".into(), "ws/beta".into()],
    }
}

fn solo_root() -> RootIndex {
    RootIndex {
        name: "solo".into(),
        dir: "solo".into(),
        scip: fixtures().join("mini-solo.scip"),
        members: vec!["solo".into()],
    }
}

fn load(roots: &[RootIndex]) -> Graph {
    Graph::load(&fixtures().join("mini"), roots).expect("fixture indexes load")
}

fn by_display<'a>(g: &'a Graph, display: &str) -> &'a Def {
    let found: Vec<&Def> = g.defs().filter(|d| d.display == display).collect();
    assert_eq!(
        found.len(),
        1,
        "one def displayed as {display}, got {found:?}"
    );
    found[0]
}

fn line_of(file: &str, needle: &str) -> u32 {
    let text = std::fs::read_to_string(fixtures().join("mini").join(file)).unwrap();
    let idx = text.lines().position(|l| l.contains(needle)).unwrap();
    idx as u32 + 1
}

/// Calls through a trait and a direct impl call resolve, and impl/trait links come from the index.
#[test]
fn direct_and_trait_calls_resolve() {
    let g = load(&[ws_root()]);
    let a_cost = by_display(&g, "alpha::A::cost");
    let b_cost = by_display(&g, "alpha::B::cost");
    let trait_cost = by_display(&g, "alpha::Prices::cost");
    let closure_line = line_of("ws/beta/src/lib.rs", "let f = ||");
    assert!(g
        .refs_to(&a_cost.symbol)
        .iter()
        .any(|r| r.loc.path == "ws/beta/src/lib.rs" && r.loc.line == closure_line));
    assert_eq!(g.trait_of(&a_cost.symbol), Some(trait_cost.symbol.as_str()));
    let impls: HashSet<&str> = g
        .impls_of(&trait_cost.symbol)
        .iter()
        .map(String::as_str)
        .collect();
    let want: HashSet<&str> = [a_cost.symbol.as_str(), b_cost.symbol.as_str()].into();
    assert_eq!(impls, want);
}

/// A call inside a nested fn is enclosed by that fn; a closure call is enclosed by its outer fn.
#[test]
fn nested_fn_and_closure_get_innermost_enclosing() {
    let g = load(&[ws_root()]);
    let total = by_display(&g, "alpha::total");
    let a_cost = by_display(&g, "alpha::A::cost");
    let inner = by_display(&g, "beta::inner");
    let outer = by_display(&g, "beta::outer");
    let inner_call = g
        .refs_to(&total.symbol)
        .iter()
        .find(|r| r.loc.path == "ws/beta/src/lib.rs")
        .expect("call to total in beta");
    assert_eq!(inner_call.enclosing.as_deref(), Some(inner.symbol.as_str()));
    let closure_call = g
        .refs_to(&a_cost.symbol)
        .iter()
        .find(|r| r.loc.path == "ws/beta/src/lib.rs")
        .expect("closure call to A::cost in beta");
    assert_eq!(
        closure_call.enclosing.as_deref(),
        Some(outer.symbol.as_str())
    );
    assert!(g
        .refs_in(&inner.symbol)
        .iter()
        .any(|r| r.symbol == total.symbol));
}

/// Two functions with the same name in different crates stay separate symbols.
#[test]
fn same_name_functions_stay_distinct() {
    let g = load(&[ws_root()]);
    let named: Vec<&Def> = g.defs().filter(|d| d.name == "session_items").collect();
    let crates: HashSet<&str> = named.iter().map(|d| d.crate_name.as_str()).collect();
    assert_eq!(named.len(), 2);
    assert_eq!(crates, ["alpha", "beta"].into());
    let alpha = by_display(&g, "alpha::session_items");
    let beta = by_display(&g, "beta::session_items");
    let refs = g.refs_to(&alpha.symbol);
    assert_eq!(refs.len(), 1, "{refs:?}");
    assert_eq!(refs[0].enclosing.as_deref(), Some(beta.symbol.as_str()));
}

/// Loading two roots that share a package yields one ref per site and git-root paths.
#[test]
fn merge_dedupes_shared_file_across_roots() {
    let g = load(&[ws_root(), solo_root()]);
    let total = by_display(&g, "alpha::total");
    let refs = g.refs_to(&total.symbol);
    let sites: HashSet<(&str, u32)> = refs
        .iter()
        .map(|r| (r.loc.path.as_str(), r.loc.line))
        .collect();
    assert_eq!(sites.len(), refs.len(), "{refs:?}");
    assert!(refs.iter().any(|r| r.loc.path == "solo/src/lib.rs"));
    for d in g.defs().filter(|d| d.crate_name == "alpha") {
        assert!(d.loc.path.starts_with("ws/alpha/"), "{d:?}");
    }
    for r in g.defs().flat_map(|d| g.refs_to(&d.symbol)) {
        assert!(!r.loc.path.contains(".."), "{r:?}");
    }
}

/// A file belongs to the root that lists its package as a member, whatever the root order.
#[test]
fn owner_is_member_root_not_build_order() {
    let file = "ws/alpha/src/lib.rs";
    let a = [solo_root(), ws_root()];
    let b = [ws_root(), solo_root()];
    assert_eq!(owner_of(file, &a).map(|r| r.dir.as_str()), Some("ws"));
    assert_eq!(owner_of(file, &b).map(|r| r.dir.as_str()), Some("ws"));
}

/// Defs inside a `tests` module are marked as tests; ordinary defs are not.
#[test]
fn test_module_defs_marked() {
    let g = load(&[ws_root()]);
    assert!(by_display(&g, "alpha::tests::total_of_a").is_test);
    assert!(!by_display(&g, "alpha::total").is_test);
}
