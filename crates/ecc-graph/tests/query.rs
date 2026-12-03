use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use protobuf::Message;
use scip::types::{Document, Index, Occurrence, SymbolRole};

use ecc_graph::{
    callers, deps, impact, index, refs, render, resolve, unused, Def, Graph, Hit, Resolved,
    RootIndex,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn ws_root() -> RootIndex {
    RootIndex {
        name: "ws".into(),
        dir: "ws".into(),
        scip: fixtures().join("mini-ws.scip"),
        members: vec!["ws/alpha".into(), "ws/beta".into(), "ws/gamma-tools".into()],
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

fn line_of(file: &str, needle: &str) -> u32 {
    let text = std::fs::read_to_string(fixtures().join("mini").join(file)).unwrap();
    text.lines().position(|l| l.contains(needle)).unwrap() as u32 + 1
}

fn at<'a>(hits: &'a [Hit], path: &str, line: u32) -> Vec<&'a Hit> {
    hits.iter()
        .filter(|h| h.path == path && h.line == line)
        .collect()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).unwrap();
        }
    }
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("ecc-graph-query")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn git_init(dir: &Path) {
    let ok = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git init");
}

fn set_env() {
    std::env::set_var("ECC_GRAPH_INDEXER", fixtures().join("fake-ra.sh"));
    std::env::set_var("FAKE_SCIP_DIR", fixtures());
    std::env::set_var("ECC_GRAPH_BIN", env!("CARGO_BIN_EXE_ecc-graph"));
}

fn indexed(name: &str) -> PathBuf {
    let root = tmp(name);
    copy_dir(&fixtures().join("mini"), &root);
    git_init(&root);
    set_env();
    index(&root, false).expect("index fixture repo");
    root
}

fn run(dir: &Path, args: &[&str]) -> Output {
    set_env();
    Command::new(env!("CARGO_BIN_EXE_ecc-graph"))
        .args(args)
        .current_dir(dir)
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap())
        .output()
        .unwrap()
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
        via[0].group.as_deref(),
        Some("via trait Prices::cost - may dispatch to other impls")
    );
    assert_eq!(via[0].enclosing, "alpha::total");
}

/// callers of a trait method list every impl under the "impl" group.
#[test]
fn callers_of_trait_method_list_impls() {
    let g = load();
    let trait_cost = one(&g, "alpha::Prices::cost");
    let hits = callers(&g, trait_cost, 1);
    let mut impls: Vec<&str> = hits
        .iter()
        .filter(|h| h.group.as_deref() == Some("impl"))
        .map(|h| h.enclosing.as_str())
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
        .any(|h| h.path == "solo/src/lib.rs" && h.enclosing == "solo::run" && !h.is_test));
    assert!(hits
        .iter()
        .any(|h| h.enclosing == "alpha::tests::total_of_a" && h.is_test));
    assert!(hits
        .iter()
        .any(|h| h.enclosing == "beta::outer" && h.depth == 2));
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
    let empty = tmp("empty-repo");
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
    let plain = tmp("plain-dir");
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

fn two_trait_graph() -> Graph {
    let dir = tmp("two-traits");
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
    let g = two_trait_graph();
    let imp = g.def(&sym(IMPL)).expect("impl def");
    assert_eq!(g.traits_of(&imp.symbol).len(), 2);
    let hits = callers(&g, imp, 1);
    let a = "via trait a::Shown::shown - may dispatch to other impls";
    let b = "via trait b::Shown::shown - may dispatch to other impls";
    assert_eq!(sites(&hits), [(9, 1, Some(a)), (12, 1, Some(b))]);
    assert_eq!(
        hits.iter().find(|h| h.line == 9).unwrap().group.as_deref(),
        Some(a)
    );
}

/// impact at depth 2 follows the enclosing impl method through its traits and keeps the label.
#[test]
fn impact_depth_two_through_trait_call() {
    let g = two_trait_graph();
    let leaf = g.def(&sym("leaf().")).expect("leaf def");
    let hits = impact(&g, leaf, 2);
    let a = "via trait a::Shown::shown - may dispatch to other impls";
    let b = "via trait b::Shown::shown - may dispatch to other impls";
    assert_eq!(
        sites(&hits),
        [(6, 1, None), (9, 2, Some(a)), (12, 2, Some(b))]
    );
    assert!(
        hits.iter().all(|h| h.group.as_deref() == Some("wb-rules")),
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
        .map(|h| h.enclosing.as_str())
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
    let root = tmp("no-index");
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
    assert_eq!(r[0].enclosing, "beta");
    assert_eq!(at(&callers(&g, b, 1), path, line).len(), 1);
    assert_eq!(at(&impact(&g, b, 3), path, line).len(), 1);
}

fn unused_hits(filter: Option<&str>) -> Vec<Hit> {
    let (hits, unreadable) = unused(&load(), filter, &fixtures().join("mini"));
    assert!(unreadable.is_empty(), "{unreadable:?}");
    hits
}

fn unused_names(hits: &[Hit]) -> Vec<&str> {
    hits.iter().map(|h| h.enclosing.as_str()).collect()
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
        .find(|h| h.enclosing == "beta::never_called")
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
    let h = hits.iter().find(|h| h.enclosing == "beta::only_tested");
    assert_eq!(h.and_then(|h| h.group.as_deref()), Some("tests only"));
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
    assert!(hits.iter().all(|h| h.crate_name == "beta"), "{hits:?}");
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
        let names: Vec<String> = unused_hits(Some(filter))
            .into_iter()
            .map(|h| h.enclosing)
            .collect();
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
    let h = hits.iter().find(|h| h.enclosing == "alpha::Config");
    assert_eq!(h.map(|h| h.group.clone()), Some(None), "{hits:?}");
}

/// A ref from a file under tests/ outside any test function still counts as test-only use.
#[test]
fn unused_integration_test_refs_are_tests_only() {
    let hits = unused_hits(Some("gamma-tools"));
    let h = hits
        .iter()
        .find(|h| h.enclosing == "gamma_tools::used_by_integration");
    assert_eq!(h.and_then(|h| h.group.as_deref()), Some("tests only"));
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
        .filter(|h| h.group.as_deref() == Some(group))
        .map(|h| h.enclosing.as_str())
        .collect()
}

/// deps lists the symbols a module needs from outside it, grouped by the target's crate.
#[test]
fn deps_needs_grouped_by_crate() {
    let d = deps_of("beta::split");
    assert_eq!(grouped(&d.needs, "needs:alpha"), ["alpha::rate"], "{d:?}");
    assert_eq!(grouped(&d.needs, "needs:beta"), ["beta::base"], "{d:?}");
    let base = d
        .needs
        .iter()
        .find(|h| h.enclosing == "beta::base")
        .unwrap();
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
        !d.used_by
            .iter()
            .any(|h| h.enclosing.starts_with("beta::split")),
        "{d:?}"
    );
}

/// A crate that both needs and uses the module is reported as a cycle.
#[test]
fn deps_flags_cycle() {
    let d = deps_of("beta::split");
    assert_eq!(
        d.cycles,
        ["cycle: beta - needs beta::base, used by beta::uses_split"]
    );
}

/// A module with needs and users in disjoint crates has no cycle.
#[test]
fn deps_no_cycle_when_crates_disjoint() {
    let d = deps_of("beta::tally");
    assert_eq!(grouped(&d.needs, "needs:alpha"), ["alpha::tick"], "{d:?}");
    assert_eq!(d.used_by.len(), 1, "{d:?}");
    assert_eq!(
        d.used_by[0].group.as_deref(),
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
    let all: Vec<&str> = d
        .needs
        .iter()
        .chain(&d.used_by)
        .map(|h| h.enclosing.as_str())
        .collect();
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
    assert!(d.cycles[0].starts_with("cycle: alpha - needs "), "{d:?}");
    let u = &grouped(&d.used_by, "used by:alpha");
    assert_eq!(u.len(), 1, "{d:?}");
    assert!(
        d.cycles[0].ends_with(&format!(", used by {}", u[0])),
        "{d:?}"
    );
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
    assert!(d.cycles[0].ends_with("used by beta::uses_split"), "{d:?}");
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

/// --json emits needs, used-by and cycle hits each tagged with its group and crate.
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
    for want in ["needs:alpha", "needs:beta", "used by:beta", "cycle:beta"] {
        assert!(groups.contains(&want), "{groups:?}");
    }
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
