use std::process::Command;

use ecc_graph::{index, reaches, resolve, sources, target, Def, Graph, Hit, Resolved};

mod common;
use common::{copy_dir, fixtures, git_init, line_of, runner, solo_root, tmp, ws_root};

const BETA: &str = "ws/beta/src/lib.rs";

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

fn path(g: &Graph, from: &str, to: &str) -> Option<Vec<Hit>> {
    let t = target(g, to).unwrap_or_else(|| panic!("{to} matches nothing"));
    reaches(g, &[one(g, from)], &t)
}

fn sites(hits: &[Hit]) -> Vec<(&str, u32)> {
    hits.iter().map(|h| (h.path.as_str(), h.line)).collect()
}

/// reaches follows a trait method call to its impl and marks that hit via impl.
#[test]
fn path_through_trait_method_to_impl() {
    let g = load();
    let hits = path(&g, "alpha::dyn_total", "alpha::B::cost").expect("a path");
    let call = line_of("ws/alpha/src/lib.rs", "pub fn dyn_total") + 1;
    assert_eq!(sites(&hits), vec![("ws/alpha/src/lib.rs", call)]);
    assert_eq!(hits.last().unwrap().via.as_deref(), Some("impl"));
}

/// reaches finds std::thread::sleep two calls away, one hit per call site in order.
#[test]
fn path_to_external_sleep() {
    let g = load();
    let hits = path(&g, "beta::waits", "std::thread::sleep").expect("a path");
    assert_eq!(
        sites(&hits),
        vec![
            (BETA, line_of(BETA, "    naps();")),
            (BETA, line_of(BETA, "std::thread::sleep(")),
        ]
    );
}

/// reaches finds Option::unwrap called directly.
#[test]
fn path_to_option_unwrap() {
    let g = load();
    let hits = path(&g, "beta::opens", "Option::unwrap").expect("a path");
    assert_eq!(sites(&hits), vec![(BETA, line_of(BETA, "x.unwrap()"))]);
}

/// reaches gives no path when the target is not called.
#[test]
fn no_path() {
    let g = load();
    assert!(path(&g, "beta::never_called", "std::thread::sleep").is_none());
}

/// a cycle in the call graph ends the search with no path.
#[test]
fn cycle_ends() {
    let g = load();
    assert!(path(&g, "beta::ping", "std::thread::sleep").is_none());
}

/// a to that matches nothing exits 2 with no symbol matches.
#[test]
fn unknown_target_exits_two() {
    let root = tmp("ecc-graph-reach", "unknown_target");
    copy_dir(&fixtures().join("mini"), &root);
    git_init(&root);
    index(&root, false, &runner(&[])).expect("index fixture repo");
    let out = runner(&[])
        .apply(&mut Command::new(env!("CARGO_BIN_EXE_ecc-graph")))
        .args(["reaches", "beta::waits", "no::such"])
        .current_dir(&root)
        .env("GIT_CEILING_DIRECTORIES", root.parent().unwrap())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| l == "[ecc-graph] no symbol matches no::such"));
}

/// a module path as source covers every function in it.
#[test]
fn module_as_source() {
    let g = load();
    let names: Vec<&str> = sources(&g, "beta::tally")
        .iter()
        .map(|d| d.display.as_str())
        .collect();
    assert!(names.contains(&"beta::tally::sum"), "{names:?}");
}
