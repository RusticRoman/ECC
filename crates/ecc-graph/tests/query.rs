use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use protobuf::Message;
use scip::types::{Document, Index, Occurrence, SymbolRole};

use ecc_graph::{
    callers, deps, impact, index, nextest_lines, refs, render, resolve, tests_for, unused, Cycle,
    Def, Graph, Hit, Resolved, RootIndex, TestFn,
};

mod common;
use common::{copy_dir, fixtures, git_init, line_of, runner, solo_root, tmp, ws_root};

fn load() -> Graph {
    Graph::load(&fixtures().join("mini"), &[ws_root(), solo_root()]).expect("fixtures load")
}

fn one<'a>(g: &'a Graph, input: &str) -> &'a Def {
    match resolve(g, input) {
        Resolved::One(d) => d,
        Resolved::Many(v) => panic!("{input} is ambiguous: {v:?}"),
        Resolved::None => panic!("{input} matches nothing"),
    }
}

fn enc(h: &Hit) -> &str {
    h.enclosing.as_deref().unwrap_or("-")
}

fn grp(h: &Hit) -> Option<String> {
    h.group.as_ref().map(ToString::to_string)
}

fn at<'a>(hits: &'a [Hit], path: &str, line: u32) -> Vec<&'a Hit> {
    hits.iter()
        .filter(|h| h.path == path && h.line == line)
        .collect()
}

fn indexed(name: &str) -> PathBuf {
    let root = tmp("ecc-graph-query", name);
    copy_dir(&fixtures().join("mini"), &root);
    git_init(&root);
    index(&root, false, &runner(&[])).expect("index fixture repo");
    root
}

fn run_in(dir: &Path, args: &[&str], ceiling: &Path) -> Output {
    runner(&[])
        .apply(&mut Command::new(env!("CARGO_BIN_EXE_ecc-graph")))
        .args(args)
        .current_dir(dir)
        .env("GIT_CEILING_DIRECTORIES", ceiling)
        .output()
        .unwrap()
}

fn run(dir: &Path, args: &[&str]) -> Output {
    run_in(dir, args, dir.parent().unwrap())
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// callers of an impl method: direct sites ungrouped, trait-method sites under the via-trait label.
#[test]
fn callers_of_impl_split_direct_and_via_trait() {
    let g = load();
    let a_cost = one(&g, "alpha::A::cost");
    let hits = callers(&g, a_cost, 1);
    let closure = at(
        &hits,
        "ws/beta/src/lib.rs",
        line_of("ws/beta/src/lib.rs", "let f = ||"),
    );
    assert_eq!(closure.len(), 1, "{hits:?}");
    assert_eq!(closure[0].group, None);
    let via = at(&hits, "ws/alpha/src/lib.rs", 21);
    assert_eq!(via.len(), 1, "{hits:?}");
    assert_eq!(
        grp(via[0]).as_deref(),
        Some("via trait Prices::cost - may dispatch to other impls")
    );
    assert_eq!(enc(via[0]), "alpha::total");
}

/// callers of a trait method list every impl under the "impl" group.
#[test]
fn callers_of_trait_method_list_impls() {
    let g = load();
    let trait_cost = one(&g, "alpha::Prices::cost");
    let hits = callers(&g, trait_cost, 1);
    let mut impls: Vec<&str> = hits
        .iter()
        .filter(|h| grp(h).as_deref() == Some("impl"))
        .map(enc)
        .collect();
    impls.sort_unstable();
    assert_eq!(impls, ["alpha::A::cost", "alpha::B::cost"]);
    assert!(hits
        .iter()
        .any(|h| h.group.is_none() && h.path == "ws/alpha/src/lib.rs" && h.line == 21));
}

/// callers and impact skip module-level references such as use imports; refs keeps them.
#[test]
fn callers_and_impact_skip_use_imports_refs_keeps_them() {
    let g = load();
    let prices = one(&g, "alpha::Prices");
    let use_line = line_of("ws/beta/src/lib.rs", "use alpha::Prices;");
    let path = "ws/beta/src/lib.rs";
    assert_eq!(at(&refs(&g, prices), path, use_line).len(), 1);
    assert!(at(&callers(&g, prices, 1), path, use_line).is_empty());
    assert!(at(&impact(&g, prices, 3), path, use_line).is_empty());
    let b = one(&g, "alpha::B");
    let cont = line_of(path, "    B,");
    assert_eq!(at(&refs(&g, b), path, cont).len(), 1);
    assert!(at(&callers(&g, b, 1), path, cont).is_empty());
    assert!(at(&impact(&g, b, 3), path, cont).is_empty());
}

/// Callers drop only import references: a module-level static initializer naming the symbol stays.
#[test]
fn callers_keep_module_level_non_import_refs() {
    let g = load();
    let dyn_total = one(&g, "alpha::dyn_total");
    let path = "ws/beta/src/lib.rs";
    let line = line_of(path, "= alpha::dyn_total;");
    assert_eq!(at(&callers(&g, dyn_total, 1), path, line).len(), 1);
    assert_eq!(at(&impact(&g, dyn_total, 3), path, line).len(), 1);
}

/// A bare name shared by two crates is ambiguous; the CLI lists both and exits 2.
#[test]
fn bare_name_ambiguous_lists_both() {
    let g = load();
    match resolve(&g, "session_items") {
        Resolved::Many(v) => assert_eq!(v.len(), 2),
        _ => panic!("session_items should be ambiguous"),
    }
    let root = indexed("ambiguous");
    let out = run(&root, &["callers", "session_items"]);
    assert_eq!(out.status.code(), Some(2));
    let text = stdout(&out);
    assert!(text.starts_with("ambiguous: 2 matches\n"), "{text}");
    assert!(
        text.contains("ws/alpha/src/lib.rs:28  alpha::session_items"),
        "{text}"
    );
    assert!(
        text.contains("ws/beta/src/lib.rs:3  beta::session_items"),
        "{text}"
    );
}

/// A `::` path picks one def, and its callers exclude the other crate's same-name call site.
#[test]
fn qualified_path_resolves_one() {
    let g = load();
    let beta = one(&g, "beta::session_items");
    assert_eq!(beta.display, "beta::session_items");
    let hits = callers(&g, beta, 1);
    assert!(at(&hits, "ws/beta/src/lib.rs", 4).is_empty(), "{hits:?}");
}

/// `path:line` resolves to the innermost def whose body holds the line.
#[test]
fn file_line_picks_innermost() {
    let g = load();
    let line = line_of("ws/beta/src/lib.rs", "alpha::total(&alpha::A)");
    let d = one(&g, &format!("ws/beta/src/lib.rs:{line}"));
    assert_eq!(d.display, "beta::inner");
}

/// impact reaches callers across roots and marks test functions.
#[test]
fn impact_depth_marks_tests() {
    let g = load();
    let total = one(&g, "alpha::total");
    let hits = impact(&g, total, 3);
    assert!(hits
        .iter()
        .any(|h| h.path == "solo/src/lib.rs" && enc(h) == "solo::run" && !h.is_test));
    assert!(hits
        .iter()
        .any(|h| enc(h) == "alpha::tests::total_of_a" && h.is_test));
    assert!(hits.iter().any(|h| enc(h) == "beta::outer" && h.depth == 2));
    let text = render(&hits, &[], false);
    assert!(
        text.lines()
            .any(|l| l.contains("alpha::tests::total_of_a") && l.ends_with("  [test]")),
        "{text}"
    );
}

/// Hit lines read `path:line  enclosing` and come sorted by path and line.
#[test]
fn output_lines_sorted_with_two_spaces() {
    let root = indexed("sorted");
    let out = run(&root, &["refs", "alpha::total"]);
    assert_eq!(out.status.code(), Some(0));
    let text = stdout(&out);
    let re_ok = |l: &str| {
        let (loc, rest) = l.split_once("  ").unwrap_or(("", ""));
        let (path, line) = loc.rsplit_once(':').unwrap_or(("", ""));
        !path.is_empty()
            && !path.contains(char::is_whitespace)
            && !line.is_empty()
            && line.bytes().all(|b| b.is_ascii_digit())
            && rest.chars().next().is_some_and(|c| !c.is_whitespace())
    };
    let hits: Vec<&str> = text
        .lines()
        .filter(|l| !l.starts_with("[ecc-graph]"))
        .collect();
    assert_eq!(hits.len(), 3, "{text}");
    for l in &hits {
        assert!(re_ok(l), "bad hit line {l:?}");
    }
    let keys: Vec<(String, u32)> = hits
        .iter()
        .map(|l| {
            let (path, line) = l.split_once("  ").unwrap().0.rsplit_once(':').unwrap();
            (path.to_string(), line.parse().unwrap())
        })
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
}

/// No Cargo roots or no git repo: one line, exit 2, and no rebuild is started.
#[test]
fn no_roots_and_not_git_messages() {
    let empty = tmp("ecc-graph-query", "empty-repo");
    git_init(&empty);
    let out = run(&empty, &["refs", "anything"]);
    assert_eq!(out.status.code(), Some(2));
    let text = format!("{}{}", stdout(&out), String::from_utf8_lossy(&out.stderr));
    assert!(
        text.starts_with("[ecc-graph] no Cargo roots under "),
        "{text}"
    );
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(!empty.join(".ecc-graph/rebuild.lock").exists());
    let plain = tmp("ecc-graph-query", "plain-dir");
    let out = run(&plain, &["refs", "anything"]);
    assert_eq!(out.status.code(), Some(2));
    let text = format!("{}{}", stdout(&out), String::from_utf8_lossy(&out.stderr));
    assert_eq!(text, "[ecc-graph] not in a git repo\n");
    assert!(!plain.join(".ecc-graph").exists());
}

/// `--json` prints an object with `status` and `hits` arrays.
#[test]
fn json_has_status_and_hits() {
    let root = indexed("json");
    let out = run(&root, &["--json", "callers", "alpha::A::cost"]);
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert!(v["status"].is_array(), "{v}");
    let hits = v["hits"].as_array().expect("hits array");
    assert!(!hits.is_empty());
    assert!(hits[0]["path"].is_string() && hits[0]["line"].is_u64());
}

fn sym(desc: &str) -> String {
    format!("rust-analyzer cargo wb-rules 0.1.0 {desc}")
}

fn occ(desc: &str, line: i32, body: Option<[i32; 4]>) -> Occurrence {
    Occurrence {
        range: vec![line, 4, 10],
        symbol: sym(desc),
        symbol_roles: if body.is_some() {
            SymbolRole::Definition as i32
        } else {
            0
        },
        enclosing_range: body.map(|b| b.to_vec()).unwrap_or_default(),
        ..Default::default()
    }
}

const IMPL: &str = "impl#[Rule][Shown]shown().";

fn two_trait_graph(name: &str) -> Graph {
    let dir = tmp("ecc-graph-query", name);
    let doc = Document {
        relative_path: "src/lib.rs".into(),
        occurrences: vec![
            occ("a/Shown#shown().", 0, Some([0, 0, 0, 30])),
            occ("b/Shown#shown().", 1, Some([1, 0, 1, 30])),
            occ("a/Shown#", 2, None),
            occ("b/Shown#", 3, None),
            occ(IMPL, 4, Some([4, 0, 6, 1])),
            occ("leaf().", 5, None),
            occ("f1().", 7, Some([7, 0, 9, 1])),
            occ("a/Shown#shown().", 8, None),
            occ("f2().", 10, Some([10, 0, 12, 1])),
            occ("b/Shown#shown().", 11, None),
            occ("leaf().", 13, Some([13, 0, 13, 20])),
        ],
        ..Default::default()
    };
    let index = Index {
        documents: vec![doc],
        ..Default::default()
    };
    let scip = dir.join("wb.scip");
    std::fs::write(&scip, index.write_to_bytes().unwrap()).unwrap();
    let root = RootIndex {
        name: "wb".into(),
        dir: "wb".into(),
        scip,
        members: vec!["wb".into()],
    };
    Graph::load(&dir, &[root]).unwrap()
}

fn sites(hits: &[Hit]) -> Vec<(u32, u32, Option<&str>)> {
    let mut v: Vec<_> = hits
        .iter()
        .map(|h| (h.line, h.depth, h.via.as_deref()))
        .collect();
    v.sort();
    v
}

/// An impl linked under two same-name traits reaches callers through both, each labeled.
#[test]
fn impl_under_two_traits_reaches_callers_through_both() {
    let g = two_trait_graph("two-traits-callers");
    let imp = g.def(&sym(IMPL)).expect("impl def");
    assert_eq!(g.traits_of(&imp.symbol).len(), 2);
    let hits = callers(&g, imp, 1);
    let a = "via trait Shown::shown - may dispatch to other impls";
    assert_eq!(sites(&hits), [(9, 1, Some(a)), (12, 1, Some(a))]);
    assert_eq!(
        grp(hits.iter().find(|h| h.line == 9).unwrap()).as_deref(),
        Some(a)
    );
}

/// impact at depth 2 follows the enclosing impl method through its traits and keeps the label.
#[test]
fn impact_depth_two_through_trait_call() {
    let g = two_trait_graph("two-traits-impact");
    let leaf = g.def(&sym("leaf().")).expect("leaf def");
    let hits = impact(&g, leaf, 2);
    let a = "via trait Shown::shown - may dispatch to other impls";
    assert_eq!(
        sites(&hits),
        [(6, 1, None), (9, 2, Some(a)), (12, 2, Some(a))]
    );
    assert!(
        hits.iter().all(|h| grp(h).as_deref() == Some("wb-rules")),
        "{hits:?}"
    );
    let text = render(&hits, &[], false);
    assert!(text.contains(&format!("({a})")), "{text}");
}

/// impact on a trait method lists its impls, as callers does.
#[test]
fn impact_on_trait_method_lists_impls() {
    let g = load();
    let trait_cost = one(&g, "alpha::Prices::cost");
    let hits = impact(&g, trait_cost, 1);
    let mut impls: Vec<&str> = hits
        .iter()
        .filter(|h| h.via.as_deref() == Some("impl"))
        .map(enc)
        .collect();
    impls.sort_unstable();
    assert_eq!(impls, ["alpha::A::cost", "alpha::B::cost"]);
}

/// callers on a trait method lists impls but not their direct call sites; impact includes them.
#[test]
fn callers_of_trait_method_skip_impl_call_sites() {
    let g = load();
    let trait_cost = one(&g, "alpha::Prices::cost");
    let direct = line_of("ws/beta/src/lib.rs", "let f = ||");
    assert!(at(&callers(&g, trait_cost, 1), "ws/beta/src/lib.rs", direct).is_empty());
    assert_eq!(
        at(&impact(&g, trait_cost, 1), "ws/beta/src/lib.rs", direct).len(),
        1
    );
}

/// With no index the query prints the not-indexed status, starts a rebuild and exits 2.
#[test]
fn no_index_starts_rebuild_and_exits_2() {
    let root = tmp("ecc-graph-query", "no-index");
    copy_dir(&fixtures().join("mini"), &root);
    git_init(&root);
    let out = run(&root, &["refs", "alpha::total"]);
    assert_eq!(out.status.code(), Some(2));
    let text = stdout(&out);
    assert!(text.contains("[ecc-graph] not indexed: ws\n"), "{text}");
    assert!(
        text.ends_with("[ecc-graph] no index yet; rebuild started, rerun when it finishes\n"),
        "{text}"
    );
    assert!(!text.contains("old index"), "{text}");
}

/// Callers and impact keep a module-level macro reference with no enclosing def.
#[test]
fn callers_and_impact_keep_item_level_macro_refs() {
    let g = load();
    let b = one(&g, "alpha::B");
    let path = "ws/beta/src/lib.rs";
    let line = line_of(path, "touch!(alpha::B);");
    let all = refs(&g, b);
    let r = at(&all, path, line);
    assert_eq!(r.len(), 1);
    assert_eq!(enc(r[0]), "beta");
    assert_eq!(at(&callers(&g, b, 1), path, line).len(), 1);
    assert_eq!(at(&impact(&g, b, 3), path, line).len(), 1);
}

fn unused_hits(filter: Option<&str>) -> Vec<Hit> {
    let u = unused(&load(), filter, &fixtures().join("mini")).expect("crate exists");
    assert!(u.unreadable.is_empty(), "{:?}", u.unreadable);
    u.hits
}

fn unused_names(hits: &[Hit]) -> Vec<&str> {
    hits.iter().map(enc).collect()
}

/// unused lists a pub fn nobody calls, and leaves private items to the compiler.
#[test]
fn unused_lists_uncalled_pub_fn() {
    let hits = unused_hits(None);
    let names = unused_names(&hits);
    assert!(names.contains(&"beta::never_called"), "{names:?}");
    assert!(
        !names.iter().any(|n| n.ends_with("never_called_private")),
        "{names:?}"
    );
    let h = hits
        .iter()
        .find(|h| enc(h) == "beta::never_called")
        .unwrap();
    assert_eq!(h.path, "ws/beta/src/lib.rs");
    assert_eq!(h.line, line_of("ws/beta/src/lib.rs", "pub fn never_called"));
    assert_eq!(h.group, None);
}

/// unused omits a pub fn called from another crate.
#[test]
fn unused_omits_cross_crate_called() {
    let names = unused_names(&unused_hits(None)).join(" ");
    assert!(
        !names.split(' ').any(|n| n == "alpha::session_items"),
        "{names}"
    );
    assert!(!names.split(' ').any(|n| n == "alpha::total"), "{names}");
}

/// unused includes items referenced only from tests, marked tests only.
#[test]
fn unused_marks_tests_only() {
    let hits = unused_hits(None);
    let h = hits.iter().find(|h| enc(h) == "beta::only_tested");
    assert_eq!(h.and_then(grp).as_deref(), Some("tests only"));
    assert!(!unused_names(&hits)
        .iter()
        .any(|n| n.ends_with("only_tested_is_six")));
}

/// unused never lists trait impl methods, main or test functions.
#[test]
fn unused_skips_impl_methods_and_main() {
    let names = unused_names(&unused_hits(None)).join(" ");
    for bad in ["cost", "show", "fmt", "default", "main", "total_of_a"] {
        assert!(
            !names.split(' ').any(|n| n.rsplit("::").next() == Some(bad)),
            "{bad} in {names}"
        );
    }
}

/// `unused --crate` keeps one crate, prints the blind-spot status line first and the header.
#[test]
fn unused_crate_filter() {
    let hits = unused_hits(Some("beta"));
    assert!(!hits.is_empty());
    assert!(
        hits.iter().all(|h| h.crate_name.as_deref() == Some("beta")),
        "{hits:?}"
    );
    let root = indexed("unused");
    let out = run(&root, &["unused", "--crate", "beta"]);
    assert_eq!(out.status.code(), Some(0));
    let text = stdout(&out);
    assert!(
        text.starts_with("[ecc-graph] unused cannot see: "),
        "{text}"
    );
    let body: Vec<&str> = text
        .lines()
        .skip_while(|l| l.starts_with("[ecc-graph]"))
        .collect();
    assert_eq!(body[0], "candidates (check before deleting):", "{text}");
    assert!(
        body.iter()
            .any(|l| l.ends_with("beta::only_tested  [tests only]")),
        "{text}"
    );
    assert!(!text.contains("alpha::"), "{text}");
}

/// `--crate` matches a hyphenated package written with `-` or `_`.
#[test]
fn unused_crate_filter_hyphenated() {
    for filter in ["gamma-tools", "gamma_tools"] {
        let hits = unused_hits(Some(filter));
        let names = unused_names(&hits);
        assert_eq!(
            names,
            [
                "gamma_tools::gamma_dead",
                "gamma_tools::used_by_integration"
            ]
        );
    }
}

/// A dead pub struct is listed even though its own impl and constructor refer to it.
#[test]
fn unused_lists_dead_type_with_impl() {
    let hits = unused_hits(None);
    let h = hits.iter().find(|h| enc(h) == "alpha::Config");
    assert_eq!(h.map(|h| h.group.clone()), Some(None), "{hits:?}");
}

/// A ref from a file under tests/ outside any test function still counts as test-only use.
#[test]
fn unused_integration_test_refs_are_tests_only() {
    let hits = unused_hits(Some("gamma-tools"));
    let h = hits
        .iter()
        .find(|h| enc(h) == "gamma_tools::used_by_integration");
    assert_eq!(h.and_then(grp).as_deref(), Some("tests only"));
}

/// pub(crate) and pub(super) items count as pub; an unreferenced private fn is left out.
#[test]
fn unused_visibility() {
    let hits = unused_hits(Some("beta"));
    let names = unused_names(&hits);
    assert!(names.contains(&"beta::crate_dead"), "{names:?}");
    assert!(names.contains(&"beta::nested::super_dead"), "{names:?}");
    assert!(
        !names.iter().any(|n| n.ends_with("lonely_private")),
        "{names:?}"
    );
}

fn deps_of(module: &str) -> ecc_graph::Deps {
    deps(&load(), module).unwrap_or_else(|| panic!("{module} matches nothing"))
}

fn grouped<'a>(hits: &'a [Hit], group: &str) -> Vec<&'a str> {
    hits.iter()
        .filter(|h| grp(h).as_deref() == Some(group))
        .map(enc)
        .collect()
}

/// deps lists the symbols a module needs from outside it, grouped by the target's crate.
#[test]
fn deps_needs_grouped_by_crate() {
    let d = deps_of("beta::split");
    assert_eq!(grouped(&d.needs, "needs:alpha"), ["alpha::rate"], "{d:?}");
    assert_eq!(grouped(&d.needs, "needs:beta"), ["beta::base"], "{d:?}");
    let base = d.needs.iter().find(|h| enc(h) == "beta::base").unwrap();
    assert_eq!(base.path, "ws/beta/src/lib.rs");
    assert_eq!(base.line, line_of("ws/beta/src/lib.rs", "pub fn base"));
}

/// deps used-by lists references from outside the module only, grouped by the site's crate.
#[test]
fn deps_used_by_outside_only() {
    let d = deps_of("beta::split");
    assert_eq!(
        grouped(&d.used_by, "used by:beta"),
        ["beta::check::helper_from_test", "beta::uses_split"],
        "{d:?}"
    );
    assert!(
        !d.used_by.iter().any(|h| enc(h).starts_with("beta::split")),
        "{d:?}"
    );
}

/// A crate that both needs and uses the module is reported as a cycle.
#[test]
fn deps_flags_cycle() {
    let d = deps_of("beta::split");
    assert_eq!(
        d.cycles,
        [Cycle {
            crate_name: "beta".into(),
            needs: "beta::base".into(),
            used_by: "beta::uses_split".into(),
        }]
    );
}

/// A module with needs and users in disjoint crates has no cycle.
#[test]
fn deps_no_cycle_when_crates_disjoint() {
    let d = deps_of("beta::tally");
    assert_eq!(grouped(&d.needs, "needs:alpha"), ["alpha::tick"], "{d:?}");
    assert_eq!(d.used_by.len(), 1, "{d:?}");
    assert_eq!(
        grp(&d.used_by[0]).as_deref(),
        Some("used by:gamma_tools"),
        "{d:?}"
    );
    assert!(d.cycles.is_empty(), "{d:?}");
}

/// A use inside the module is a need; a use of a module item from outside is not a user.
#[test]
fn deps_imports_count_as_needs_only() {
    let d = deps_of("beta::splitter");
    assert!(
        grouped(&d.needs, "needs:alpha").contains(&"alpha::Gear"),
        "{d:?}"
    );
    let use_line = line_of("ws/beta/src/lib.rs", "use splitter::spin as _;");
    assert!(
        at(&d.used_by, "ws/beta/src/lib.rs", use_line).is_empty(),
        "{d:?}"
    );
    assert!(grouped(&d.used_by, "used by:beta").is_empty(), "{d:?}");
}

/// A sibling module whose name shares a prefix is not part of the module.
#[test]
fn deps_prefix_sibling_excluded() {
    let d = deps_of("beta::split");
    let all: Vec<&str> = d.needs.iter().chain(&d.used_by).map(enc).collect();
    assert!(
        !all.iter()
            .any(|e| *e == "alpha::Gear" || e.contains("splitter")),
        "{all:?}"
    );
    assert!(
        !d.used_by.iter().any(|h| h.path == "ws/alpha/tests/cyc.rs"),
        "{d:?}"
    );
}

/// A crate the module needs that also uses the module is a cross-crate cycle.
#[test]
fn deps_flags_cross_crate_cycle() {
    let d = deps_of("beta::splitter");
    assert_eq!(d.cycles.len(), 1, "{d:?}");
    assert_eq!(d.cycles[0].crate_name, "alpha", "{d:?}");
    let u = &grouped(&d.used_by, "used by:alpha");
    assert_eq!(u.len(), 1, "{d:?}");
    assert_eq!(d.cycles[0].used_by, u[0], "{d:?}");
}

/// The cycle example used-by edge is a non-test site when one exists.
#[test]
fn deps_cycle_example_prefers_non_test() {
    let d = deps_of("beta::split");
    assert!(
        d.used_by
            .iter()
            .any(|h| h.is_test && h.path == "ws/beta/src/check/tests.rs"),
        "{d:?}"
    );
    assert_eq!(d.cycles[0].used_by, "beta::uses_split", "{d:?}");
}

/// A crate name with `-` is read as `_`.
#[test]
fn deps_dash_in_input() {
    let d = deps_of("gamma-tools");
    assert_eq!(
        grouped(&d.needs, "needs:beta"),
        ["beta::tally::sum"],
        "{d:?}"
    );
}

/// --json emits needs and used-by hits tagged with their group, and cycles as their own array.
#[test]
fn deps_json_groups() {
    let root = indexed("deps-json");
    let out = run(&root, &["deps", "beta::split", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let groups: Vec<&str> = v["hits"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h["group"].as_str())
        .collect();
    for want in ["needs:alpha", "needs:beta", "used by:beta"] {
        assert!(groups.contains(&want), "{groups:?}");
    }
    assert_eq!(v["cycles"][0]["crate_name"], "beta", "{v}");
}

/// An unknown module prints one no-match line and exits 2; a known one prints all groups.
#[test]
fn deps_unknown_module_exit_2() {
    let root = indexed("deps-unknown");
    let out = run(&root, &["deps", "nope::missing"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stdout(&out).contains("[ecc-graph] no module matches nope::missing"),
        "{}",
        stdout(&out)
    );
    let out = run(&root, &["deps", "beta::split"]);
    assert_eq!(out.status.code(), Some(0));
    let text = stdout(&out);
    for want in ["needs:\n", "used by:\n", "cycle: beta - needs beta::base"] {
        assert!(text.contains(want), "{text}");
    }
}

/// A type used in another crate only through a trait impl there is not listed.
#[test]
fn unused_cross_crate_impl_counts_as_use() {
    let names = unused_names(&unused_hits(None)).join(" ");
    assert!(!names.split(' ').any(|n| n == "alpha::Shown"), "{names}");
}

/// Impl headers of each supported shape are the type's own refs, so dead types are listed.
#[test]
fn unused_impl_header_shapes() {
    let hits = unused_hits(Some("alpha"));
    let names = unused_names(&hits);
    for t in ["Raw", "Lazy", "Qual", "Multi", "Commented"] {
        assert!(
            names.contains(&format!("alpha::{t}").as_str()),
            "{t}: {names:?}"
        );
    }
    assert!(!names.contains(&"alpha::Mark"), "{names:?}");
}

fn twin_occ(desc: &str, line: i32, body: Option<[i32; 4]>) -> Occurrence {
    Occurrence {
        symbol: format!("rust-analyzer cargo p 0.1.0 {desc}"),
        ..occ(desc, line, body)
    }
}

fn twin_graph(name: &str) -> Graph {
    let dir = tmp("ecc-graph-query", name);
    let doc = |path: &str, occurrences: Vec<Occurrence>| Document {
        relative_path: path.into(),
        occurrences,
        ..Default::default()
    };
    let index = Index {
        documents: vec![
            doc(
                "src/lib.rs",
                vec![
                    twin_occ("connect().", 0, Some([0, 0, 0, 19])),
                    twin_occ("other().", 1, Some([1, 0, 1, 17])),
                ],
            ),
            doc(
                "src/m.rs",
                vec![
                    twin_occ("m/f().", 0, Some([0, 0, 2, 1])),
                    twin_occ("other().", 1, None),
                ],
            ),
            doc(
                "tests/a.rs",
                vec![
                    twin_occ("connect().", 0, Some([0, 0, 0, 15])),
                    twin_occ("helper().", 1, Some([1, 0, 1, 20])),
                ],
            ),
            doc(
                "tests/a/m.rs",
                vec![
                    twin_occ("m/g().", 0, Some([0, 0, 2, 1])),
                    twin_occ("helper().", 1, None),
                ],
            ),
        ],
        ..Default::default()
    };
    let scip = dir.join("p.scip");
    std::fs::write(&scip, index.write_to_bytes().unwrap()).unwrap();
    let root = RootIndex {
        name: "p".into(),
        dir: "p".into(),
        scip,
        members: vec!["p".into()],
    };
    Graph::load(&dir, &[root]).unwrap()
}

/// A path matching one def outside test paths and a twin inside them resolves to the one outside; the twin stays reachable by path:line.
#[test]
fn resolve_prefers_library_over_test_twin() {
    let g = twin_graph("twin-resolve");
    assert_eq!(one(&g, "p::connect").loc.path, "p/src/lib.rs");
    assert_eq!(one(&g, "p/tests/a.rs:1").loc.path, "p/tests/a.rs");
}

/// When a module path matches defs outside and inside test paths, only those outside are deps members.
#[test]
fn deps_members_skip_test_twin() {
    let d = deps(&twin_graph("twin-deps"), "p::m").expect("p::m matches");
    assert!(!d.needs.is_empty());
    let under_tests: Vec<&Hit> = d
        .needs
        .iter()
        .filter(|h| h.path.starts_with("p/tests/"))
        .collect();
    assert!(under_tests.is_empty(), "{under_tests:?}");
}

fn tests_of(g: &Graph, target: &str) -> Vec<(String, u32, String)> {
    let t = tests_for(g, &[one(g, target)], &fixtures().join("mini"));
    t.tests
        .into_iter()
        .map(|t| (t.hit.path, t.hit.line, t.name))
        .collect()
}

fn synthetic(path: &str, package: &str, name: &str, cases: bool) -> TestFn {
    TestFn {
        hit: Hit {
            path: path.into(),
            line: 1,
            enclosing: Some(format!("{package}::{name}")),
            group: None,
            via: None,
            depth: 1,
            crate_name: Some(package.into()),
            is_test: true,
        },
        package: package.into(),
        name: name.into(),
        cases,
    }
}

fn root_at(dir: &str) -> RootIndex {
    RootIndex {
        name: dir.into(),
        dir: dir.into(),
        scip: PathBuf::new(),
        members: vec![dir.into()],
    }
}

/// tests-for finds a test in another package's integration target and an in-crate unit test.
#[test]
fn tests_for_finds_unit_and_integration_tests() {
    let g = load();
    assert_eq!(
        tests_of(&g, "beta::tally::sum"),
        [(
            "ws/gamma-tools/tests/it.rs".to_string(),
            9,
            "tallies".to_string()
        )]
    );
    let t = tests_for(
        &g,
        &[one(&g, "beta::only_tested")],
        &fixtures().join("mini"),
    );
    assert_eq!(t.tests.len(), 1, "{t:?}");
    assert_eq!(
        (t.tests[0].hit.path.as_str(), t.tests[0].hit.line),
        (
            "ws/beta/src/lib.rs",
            line_of("ws/beta/src/lib.rs", "fn only_tested_is_six")
        )
    );
    assert_eq!(t.tests[0].name, "tests::only_tested_is_six");
    assert_eq!(t.tests[0].package, "beta");
    assert!(!t.tests[0].cases);
    assert!(t.unreached.is_empty());
}

/// tests-for follows calls of any depth: a direct test caller and tests two calls away.
#[test]
fn tests_for_follows_two_calls() {
    let g = load();
    let sites = |target: &str| -> Vec<(String, u32)> {
        tests_of(&g, target)
            .into_iter()
            .map(|(p, l, _)| (p, l))
            .collect()
    };
    let helper_test = ("ws/beta/src/check/tests.rs".to_string(), 2);
    let spins = ("ws/alpha/tests/cyc.rs".to_string(), 2);
    assert_eq!(sites("beta::split::helper"), vec![helper_test.clone()]);
    assert_eq!(sites("alpha::rate"), vec![spins, helper_test]);
}

/// A target no test reaches is listed by its display in unreached.
#[test]
fn tests_for_lists_unreached() {
    let g = load();
    let t = tests_for(
        &g,
        &[one(&g, "beta::never_called")],
        &fixtures().join("mini"),
    );
    assert!(t.tests.is_empty(), "{t:?}");
    assert_eq!(t.unreached, ["beta::never_called"]);
}

/// --nextest prints one runnable line per Cargo root that owns a test.
#[test]
fn nextest_line_per_root() {
    let g = load();
    let mut tests = tests_for(
        &g,
        &[one(&g, "beta::only_tested")],
        &fixtures().join("mini"),
    )
    .tests;
    tests.push(synthetic("solo/src/lib.rs", "solo", "tests::runs", false));
    let lines = nextest_lines(&tests, &[ws_root(), solo_root()]);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(
        lines[0],
        "cargo nextest run --manifest-path ws/Cargo.toml -E '(package(=beta) & (test(=tests::only_tested_is_six)))'"
    );
    assert_eq!(
        lines[1],
        "cargo nextest run --manifest-path solo/Cargo.toml -E '(package(=solo) & (test(=tests::runs)))'"
    );
}

/// More than 40 tests in a package collapse to package(=p); 40 do not; no test gives no line.
#[test]
fn nextest_collapses_over_forty() {
    let roots = [root_at("p")];
    let mut tests: Vec<TestFn> = (0..40)
        .map(|i| synthetic("p/src/lib.rs", "p", &format!("tests::t{i}"), false))
        .collect();
    let forty = nextest_lines(&tests, &roots);
    assert_eq!(forty.len(), 1);
    assert!(forty[0].contains("(package(=p) & (test(="), "{forty:?}");
    tests.push(synthetic("p/src/lib.rs", "p", "tests::t40", false));
    assert_eq!(
        nextest_lines(&tests, &roots),
        ["cargo nextest run --manifest-path p/Cargo.toml -E 'package(=p)'"]
    );
    assert!(nextest_lines(&[], &roots).is_empty());
}

/// An rstest or test_case function is matched by its name as a prefix.
#[test]
fn nextest_cases_use_prefix() {
    let tests = [synthetic("p/src/lib.rs", "p", "tests::rate_cases", true)];
    assert_eq!(
        nextest_lines(&tests, &[root_at("p")]),
        ["cargo nextest run --manifest-path p/Cargo.toml -E '(package(=p) & (test(/^tests::rate_cases::/)))'"]
    );
}
