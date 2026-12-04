use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ecc_graph::{callers, owner_of, Def, Graph, RootIndex};
use protobuf::Message;
use scip::types::{Document, Index, Occurrence, SymbolRole};

mod common;
use common::{fixtures, line_of, solo_root, ws_root};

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
    assert_eq!(
        g.traits_of(&a_cost.symbol),
        std::slice::from_ref(&trait_cost.symbol)
    );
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
        .any(|(target, _)| *target == total.symbol));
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

/// A ref from another root's index lands under the same symbol as the def, with git-root paths.
#[test]
fn cross_root_ref_shares_symbol() {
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

/// Generic impls and impls of a trait from another crate link to the right trait method.
#[test]
fn trait_links_cover_generic_and_foreign_traits() {
    let g = load(&[ws_root()]);
    let wrap_show = by_display(&g, "alpha::Wrap::show");
    let alpha_show = by_display(&g, "alpha::show::Show::show");
    let beta_show = by_display(&g, "beta::Show::show");
    let c_show = by_display(&g, "beta::C::show");
    assert_eq!(
        g.traits_of(&wrap_show.symbol),
        std::slice::from_ref(&alpha_show.symbol)
    );
    assert_eq!(
        g.impls_of(&alpha_show.symbol),
        std::slice::from_ref(&wrap_show.symbol)
    );
    assert_eq!(
        g.impls_of(&beta_show.symbol),
        std::slice::from_ref(&c_show.symbol)
    );
    let a_fmt = by_display(&g, "alpha::A::fmt");
    let display_fmt = g
        .traits_of(&a_fmt.symbol)
        .first()
        .expect("Display impl links to core");
    assert!(
        display_fmt.contains(" core ") && display_fmt.ends_with("fmt/Display#fmt()."),
        "{display_fmt}"
    );
}

fn sym(pkg: &str, desc: &str) -> String {
    format!("rust-analyzer cargo {pkg} 0.1.0 {desc}")
}

fn occ(symbol: &str, range: [i32; 3], def_body: Option<[i32; 4]>) -> Occurrence {
    Occurrence {
        range: range.to_vec(),
        symbol: symbol.to_string(),
        symbol_roles: if def_body.is_some() {
            SymbolRole::Definition as i32
        } else {
            0
        },
        enclosing_range: def_body.map(|b| b.to_vec()).unwrap_or_default(),
        ..Default::default()
    }
}

fn doc(path: &str, occurrences: Vec<Occurrence>) -> Document {
    Document {
        relative_path: path.to_string(),
        occurrences,
        ..Default::default()
    }
}

fn write_index(dir: &Path, name: &str, documents: Vec<Document>) -> PathBuf {
    let path = dir.join(name);
    let index = Index {
        documents,
        ..Default::default()
    };
    std::fs::write(&path, index.write_to_bytes().unwrap()).unwrap();
    path
}

fn rules_doc(path: &str, marker: &str) -> Document {
    doc(
        path,
        vec![
            occ(&sym("wb-rules", "rules()."), [0, 7, 12], Some([0, 0, 3, 1])),
            occ(&sym("wb-rules", "helper()."), [1, 4, 10], None),
            occ(&sym("wb-rules", marker), [2, 4, 10], None),
            occ(&sym("wb-rules", "fmt/Shown#"), [4, 9, 14], None),
            occ(
                &sym("wb-rules", "impl#[Rule][`fmt::Shown`]shown()."),
                [5, 7, 12],
                Some([5, 4, 7, 5]),
            ),
        ],
    )
}

/// A file indexed by two roots through `..` gets one git-root path and its owner's occurrences only.
#[test]
fn shared_file_normalized_and_taken_from_owner() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ecc-graph-shared-file");
    std::fs::create_dir_all(&dir).unwrap();
    let wb_scip = write_index(
        &dir,
        "wb.scip",
        vec![
            rules_doc("../server/wb-rules/src/lib.rs", "wb_only()."),
            doc(
                "src/main.rs",
                vec![occ(&sym("wb-rules", "rules()."), [3, 4, 9], None)],
            ),
        ],
    );
    let server_scip = write_index(
        &dir,
        "server.scip",
        vec![rules_doc("wb-rules/src/lib.rs", "server_only().")],
    );
    let wb = RootIndex {
        name: "wb".into(),
        dir: "wb".into(),
        scip: wb_scip,
        members: vec!["wb".into()],
    };
    let server = RootIndex {
        name: "server".into(),
        dir: "server".into(),
        scip: server_scip,
        members: vec!["server/wb-rules".into()],
    };
    for roots in [[wb.clone(), server.clone()], [server.clone(), wb.clone()]] {
        let g = Graph::load(&dir, &roots).unwrap();
        let rules = g.def(&sym("wb-rules", "rules().")).expect("rules def");
        assert_eq!(rules.loc.path, "server/wb-rules/src/lib.rs");
        assert_eq!(g.defs().count(), 2);
        assert_eq!(g.refs_to(&sym("wb-rules", "helper().")).len(), 1);
        assert_eq!(g.refs_to(&sym("wb-rules", "server_only().")).len(), 1);
        assert!(g.refs_to(&sym("wb-rules", "wb_only().")).is_empty());
        let callers: Vec<&str> = g
            .refs_to(&rules.symbol)
            .iter()
            .map(|r| r.loc.path.as_str())
            .collect();
        assert_eq!(callers, ["wb/src/main.rs"]);
        for r in g
            .defs()
            .flat_map(|d| g.refs_to(&d.symbol))
            .chain(g.refs_in(&rules.symbol).into_iter().map(|(_, r)| r))
        {
            assert!(!r.loc.path.contains(".."), "{r:?}");
        }
        let shown = sym("wb-rules", "impl#[Rule][`fmt::Shown`]shown().");
        assert_eq!(g.traits_of(&shown), [sym("wb-rules", "fmt/Shown#shown().")]);
    }
}

/// Defs of one symbol in several files of a package (bin, build.rs, tests) stay separate, each with its own refs.
#[test]
fn same_symbol_in_several_files_stays_per_file() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ecc-graph-per-file-defs");
    std::fs::create_dir_all(&dir).unwrap();
    let main = sym("wb", "main().");
    let krate = sym("wb", "crate/");
    let helper = sym("wb", "helper().");
    let scip = write_index(
        &dir,
        "wb.scip",
        vec![
            doc(
                "src/lib.rs",
                vec![
                    occ(&krate, [0, 0, 1], Some([0, 0, 9, 0])),
                    occ(&helper, [2, 7, 13], Some([2, 0, 4, 1])),
                    occ(&main, [6, 4, 8], None),
                ],
            ),
            doc(
                "src/main.rs",
                vec![
                    occ(&main, [0, 3, 7], Some([0, 0, 3, 1])),
                    occ(&helper, [1, 4, 10], None),
                ],
            ),
            doc(
                "src/bin/tool.rs",
                vec![occ(&main, [0, 3, 7], Some([0, 0, 2, 1]))],
            ),
            doc(
                "tests/it.rs",
                vec![
                    occ(&krate, [0, 0, 1], Some([0, 0, 5, 0])),
                    occ(&helper, [2, 4, 10], None),
                ],
            ),
        ],
    );
    let root = RootIndex {
        name: "wb".into(),
        dir: "wb".into(),
        scip,
        members: vec!["wb".into()],
    };
    let g = Graph::load(&dir, &[root]).unwrap();
    let mains: Vec<&str> = g
        .defs()
        .filter(|d| d.name == "main")
        .map(|d| d.loc.path.as_str())
        .collect();
    assert_eq!(mains.len(), 2);
    assert!(mains.contains(&"wb/src/main.rs") && mains.contains(&"wb/src/bin/tool.rs"));
    let main_rs = g
        .defs()
        .find(|d| d.loc.path == "wb/src/main.rs" && d.name == "main")
        .unwrap();
    let callees: Vec<&str> = g
        .refs_in(&main_rs.symbol)
        .iter()
        .map(|(_, r)| r.loc.path.as_str())
        .collect();
    assert_eq!(callees, ["wb/src/main.rs"]);
    let from_lib = g
        .defs()
        .filter(|d| d.name == "main")
        .flat_map(|d| g.refs_to(&d.symbol))
        .find(|r| r.loc.path == "wb/src/lib.rs")
        .expect("lib.rs ref to main");
    let lib_root = g
        .enclosing_def(from_lib)
        .expect("enclosed by the crate root");
    assert_eq!(lib_root.loc.path, "wb/src/lib.rs");
    assert!(!lib_root.is_test);
    let helper_def = g.def(&helper).expect("helper keeps its symbol");
    let test_side: Vec<bool> = g
        .refs_to(&helper_def.symbol)
        .iter()
        .map(|r| g.enclosing_def(r).unwrap().is_test)
        .collect();
    assert_eq!(test_side, [false, true]);
}

/// A ref from a module file that defines no copy of the symbol goes to the def in the closest ancestor dir.
#[test]
fn ref_from_module_file_goes_to_closest_target() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ecc-graph-closest-target");
    std::fs::create_dir_all(&dir).unwrap();
    let krate = sym("wb", "crate/");
    let run = sym("wb", "run().");
    let scip = write_index(
        &dir,
        "wb.scip",
        vec![
            doc(
                "src/main.rs",
                vec![
                    occ(&krate, [0, 0, 1], Some([0, 0, 6, 0])),
                    occ(&run, [2, 3, 6], Some([2, 0, 4, 1])),
                ],
            ),
            doc(
                "src/bin/tool.rs",
                vec![
                    occ(&krate, [0, 0, 1], Some([0, 0, 4, 0])),
                    occ(&run, [0, 3, 6], Some([0, 0, 2, 1])),
                ],
            ),
            doc(
                "src/cli.rs",
                vec![
                    occ(&sym("wb", "cli/go()."), [0, 3, 5], Some([0, 0, 2, 1])),
                    occ(&run, [1, 11, 14], None),
                ],
            ),
        ],
    );
    let root = RootIndex {
        name: "wb".into(),
        dir: "wb".into(),
        scip,
        members: vec!["wb".into()],
    };
    let g = Graph::load(&dir, &[root]).unwrap();
    let run_in = |path: &str| {
        g.defs()
            .find(|d| d.name == "run" && d.loc.path == path)
            .unwrap()
    };
    let from_cli = |d: &Def| {
        callers(&g, d, 1)
            .into_iter()
            .filter(|h| h.path == "wb/src/cli.rs")
            .map(|h| (h.line, h.enclosing))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        from_cli(run_in("wb/src/main.rs")),
        [(2, Some("wb::cli::go".to_string()))]
    );
    assert!(from_cli(run_in("wb/src/bin/tool.rs")).is_empty());
}

const LIB_RS: &str = "pub fn connect() {}\n";
const TWIN_RS: &str = "fn connect() {}\n";

fn connect_def(path: &str) -> Occurrence {
    let (start, end) = if path == "src/lib.rs" {
        (7, 19)
    } else {
        (3, 15)
    };
    occ(
        &sym("p", "connect()."),
        [0, start, start + 7],
        Some([0, 0, 0, end]),
    )
}

fn twin_graph(name: &str, files: Vec<(&str, &str, Vec<Occurrence>)>) -> Graph {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    let mut documents = Vec::new();
    for (path, text, occurrences) in files {
        let file = dir.join("p").join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        documents.push(doc(path, occurrences));
    }
    let scip = write_index(&dir, "p.scip", documents);
    let root = RootIndex {
        name: "p".into(),
        dir: "p".into(),
        scip,
        members: vec!["p".into()],
    };
    Graph::load(&dir, &[root]).unwrap()
}

fn sites_of(g: &Graph, name: &str, def_path: &str) -> Vec<(String, u32)> {
    let d = g
        .defs()
        .find(|d| d.name == name && d.loc.path == def_path)
        .unwrap_or_else(|| panic!("{name} defined in {def_path}"));
    callers(g, d, 1)
        .into_iter()
        .map(|h| (h.path, h.line))
        .collect()
}

/// A `p::` path in a test-target module goes to the library def, not the test-target twin.
#[test]
fn lib_path_from_test_module_goes_to_lib() {
    let g = twin_graph(
        "ecc-graph-twin-lib-path",
        vec![
            ("src/lib.rs", LIB_RS, vec![connect_def("src/lib.rs")]),
            ("tests/a.rs", TWIN_RS, vec![connect_def("tests/a.rs")]),
            (
                "tests/common/mod.rs",
                "pub fn setup() {\n    p::connect();\n}\n",
                vec![
                    occ(&sym("p", "common/setup()."), [0, 7, 12], Some([0, 0, 2, 1])),
                    occ(&sym("p", "connect()."), [1, 7, 14], None),
                ],
            ),
        ],
    );
    assert_eq!(
        sites_of(&g, "connect", "p/src/lib.rs"),
        [("p/tests/common/mod.rs".to_string(), 2)]
    );
    assert!(sites_of(&g, "connect", "p/tests/a.rs").is_empty());
}

/// A `crate::` path in a test-target module stays with the test-target twin.
#[test]
fn crate_path_from_test_module_stays_in_test_target() {
    let g = twin_graph(
        "ecc-graph-twin-crate-path",
        vec![
            ("src/lib.rs", LIB_RS, vec![connect_def("src/lib.rs")]),
            ("tests/a.rs", TWIN_RS, vec![connect_def("tests/a.rs")]),
            (
                "tests/a/util.rs",
                "pub fn util() {\n    crate::connect();\n}\n",
                vec![
                    occ(&sym("p", "util/util()."), [0, 7, 11], Some([0, 0, 2, 1])),
                    occ(&sym("p", "connect()."), [1, 11, 18], None),
                ],
            ),
        ],
    );
    assert_eq!(
        sites_of(&g, "connect", "p/tests/a.rs"),
        [("p/tests/a/util.rs".to_string(), 2)]
    );
    assert!(sites_of(&g, "connect", "p/src/lib.rs").is_empty());
}

/// A bare name imported by `use p::name;` goes to the library def.
#[test]
fn imported_lib_name_goes_to_lib() {
    let g = twin_graph(
        "ecc-graph-twin-imported",
        vec![
            ("src/lib.rs", LIB_RS, vec![connect_def("src/lib.rs")]),
            ("tests/a.rs", TWIN_RS, vec![connect_def("tests/a.rs")]),
            (
                "tests/common/mod.rs",
                "use p::connect;\n\npub fn setup() {\n    connect();\n}\n",
                vec![
                    occ(&sym("p", "connect()."), [0, 7, 14], None),
                    occ(&sym("p", "common/setup()."), [2, 7, 12], Some([2, 0, 4, 1])),
                    occ(&sym("p", "connect()."), [3, 4, 11], None),
                ],
            ),
        ],
    );
    assert_eq!(
        sites_of(&g, "connect", "p/src/lib.rs"),
        [("p/tests/common/mod.rs".to_string(), 4)]
    );
    assert!(sites_of(&g, "connect", "p/tests/a.rs").is_empty());
}

/// A `p::` path in the file that holds the twin still goes to the library def.
#[test]
fn def_file_calling_lib_twin_goes_to_lib() {
    let g = twin_graph(
        "ecc-graph-twin-def-file",
        vec![
            ("src/lib.rs", LIB_RS, vec![connect_def("src/lib.rs")]),
            (
                "tests/a.rs",
                "fn connect() {}\n\n#[test]\nfn it() {\n    p::connect();\n}\n",
                vec![
                    connect_def("tests/a.rs"),
                    occ(&sym("p", "it()."), [3, 3, 5], Some([2, 0, 5, 1])),
                    occ(&sym("p", "connect()."), [4, 7, 14], None),
                ],
            ),
        ],
    );
    assert_eq!(
        sites_of(&g, "connect", "p/src/lib.rs"),
        [("p/tests/a.rs".to_string(), 5)]
    );
    assert!(sites_of(&g, "connect", "p/tests/a.rs").is_empty());
}

/// A ref from another package goes to the library def, not a build script nearer on disk.
#[test]
fn other_package_ref_goes_to_lib_not_build_script() {
    let setup = sym("p", "setup().");
    let g = twin_graph(
        "ecc-graph-twin-other-package",
        vec![
            (
                "build.rs",
                "fn setup() {}\n",
                vec![occ(&setup, [0, 3, 8], Some([0, 0, 0, 13]))],
            ),
            (
                "src/lib.rs",
                "pub fn setup() {}\n",
                vec![occ(&setup, [0, 7, 12], Some([0, 0, 0, 17]))],
            ),
            (
                "q/src/lib.rs",
                "use p as base;\n\npub fn go() {\n    base::setup();\n}\n",
                vec![
                    occ(&sym("q", "go()."), [2, 7, 9], Some([2, 0, 4, 1])),
                    occ(&setup, [3, 10, 15], None),
                ],
            ),
        ],
    );
    assert_eq!(
        sites_of(&g, "setup", "p/src/lib.rs"),
        [("p/q/src/lib.rs".to_string(), 4)]
    );
    assert!(sites_of(&g, "setup", "p/build.rs").is_empty());
}
