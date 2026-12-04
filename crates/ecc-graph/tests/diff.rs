use std::path::{Path, PathBuf};
use std::process::Command;

use ecc_graph::{
    changed, changed_status_lines, discover, index, index_dir, resolve, Changed, Graph, GraphError,
    Kind, Manifest, Resolved,
};

mod common;
use common::{copy_dir, fixtures, git_init, runner, tmp};

const ALPHA: &str = "ws/alpha/src/lib.rs";
const BETA: &str = "ws/beta/src/lib.rs";
const GAMMA: &str = "ws/gamma-tools/src/lib.rs";

fn git(root: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(root)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

fn repo_without(name: &str, left_out: &[&str]) -> PathBuf {
    let root = tmp("ecc-graph-diff", name);
    git_init(&root);
    copy_dir(&fixtures().join("mini"), &root);
    git(&root, &["add", "-A"]);
    for path in left_out {
        git(&root, &["rm", "-q", "--cached", path]);
    }
    git(&root, &["commit", "-q", "-m", "fixture"]);
    root
}

fn repo(name: &str) -> PathBuf {
    repo_without(name, &[])
}

fn reindex(root: &Path) {
    index(root, false, &runner(&[])).expect("index succeeds");
}

fn graph(root: &Path) -> Graph {
    Graph::load(root, &discover(root).unwrap()).expect("index loads")
}

fn run(root: &Path, base: Option<&str>) -> Result<Changed, GraphError> {
    let m = Manifest::read(&index_dir(root))
        .unwrap()
        .expect("manifest written");
    changed(&graph(root), root, &m, base)
}

fn symbol(g: &Graph, name: &str) -> String {
    match resolve(g, name) {
        Resolved::One(d) => d.symbol.clone(),
        _ => panic!("{name} does not resolve to one definition"),
    }
}

fn edit(root: &Path, file: &str, from: &str, to: &str) {
    let path = root.join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "{from} in {file}");
    std::fs::write(path, text.replacen(from, to, 1)).unwrap();
}

fn displays(g: &Graph, c: &Changed) -> Vec<String> {
    c.defs
        .iter()
        .map(|s| g.def(s).unwrap().display.clone())
        .collect()
}

fn fns_in(g: &Graph, path: &str) -> Vec<String> {
    let mut all: Vec<String> = g
        .defs()
        .filter(|d| d.loc.path == path && matches!(d.kind, Kind::Function | Kind::Method))
        .map(|d| d.symbol.clone())
        .collect();
    all.sort();
    all.dedup();
    all
}

/// A1: when the working file matches the index, changed lines map through the new side.
#[test]
fn new_side_when_index_is_current() {
    let root = repo("new-side");
    edit(
        &root,
        ALPHA,
        "    p.cost()\n}\n\npub fn dyn_total",
        "    p.cost() + 0\n}\n\npub fn dyn_total",
    );
    reindex(&root);
    let c = run(&root, None).unwrap();
    assert_eq!(c.defs, [symbol(&graph(&root), "alpha::total")]);
    assert_eq!(c.files, 1);
    assert!(c.unmapped.is_empty(), "{:?}", c.unmapped);
}

/// A1 and Review Focus 1: an index older than the edit maps through the old side, never onto a neighbour.
#[test]
fn old_side_when_index_predates_edit() {
    let root = repo("old-side");
    reindex(&root);
    let path = root.join(ALPHA);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        format!("pub const X1: u32 = 1;\npub const X2: u32 = 2;\npub const X3: u32 = 3;\n{text}"),
    )
    .unwrap();
    edit(
        &root,
        ALPHA,
        "    p.cost()\n}\n\npub fn dyn_total",
        "    p.cost() + 0\n}\n\npub fn dyn_total",
    );
    let c = run(&root, None).unwrap();
    assert_eq!(c.defs, [symbol(&graph(&root), "alpha::total")]);
    assert!(c.unmapped.is_empty(), "{:?}", c.unmapped);
}

/// A1: an index that matches neither the working file nor the base leaves the file unmapped.
#[test]
fn unmapped_when_index_matches_neither() {
    let root = repo("unmapped");
    edit(
        &root,
        ALPHA,
        "    p.cost()\n}\n\npub fn dyn_total",
        "    p.cost() + 0\n}\n\npub fn dyn_total",
    );
    reindex(&root);
    edit(
        &root,
        ALPHA,
        "    3\n}\n\npub struct Config",
        "    4\n}\n\npub struct Config",
    );
    let c = run(&root, None).unwrap();
    assert_eq!(c.unmapped, [ALPHA]);
    assert!(c.defs.is_empty(), "{:?}", c.defs);
    assert_eq!(
        changed_status_lines(&c)[1],
        format!("[ecc-graph] unmapped: {ALPHA}")
    );
}

/// A1 and Review Focus 2: an untracked file alone counts as a whole-file change, without an error.
#[test]
fn untracked_file_counts_whole() {
    let root = repo_without("untracked", &[BETA]);
    reindex(&root);
    let c = run(&root, None).unwrap();
    let g = graph(&root);
    assert_eq!(c.defs, fns_in(&g, BETA));
    let names = displays(&g, &c);
    for name in ["beta::never_called", "beta::only_tested"] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }
    assert_eq!(c.files, 1);
    assert!(c.unmapped.is_empty(), "{:?}", c.unmapped);
}

/// A1 and Review Focus 2: a deleted file alone counts every function the index holds for it.
#[test]
fn deleted_file_counts_its_functions() {
    let root = repo("deleted");
    reindex(&root);
    std::fs::remove_file(root.join(GAMMA)).unwrap();
    let c = run(&root, None).unwrap();
    let g = graph(&root);
    let mut want = vec![
        symbol(&g, "gamma_tools::gamma_dead"),
        symbol(&g, "gamma_tools::used_by_integration"),
    ];
    want.sort();
    assert_eq!(c.defs, want);
    assert_eq!(c.files, 1);
}

/// A changed line in no function body counts as outside, not as a definition.
#[test]
fn lines_outside_functions_are_counted() {
    let root = repo("outside");
    reindex(&root);
    edit(&root, ALPHA, "pub struct A;\n", "pub struct A ;\n");
    let c = run(&root, None).unwrap();
    assert!(c.defs.is_empty(), "{:?}", c.defs);
    assert_eq!(c.outside, 1);
    assert_eq!(
        changed_status_lines(&c),
        [
            format!("[ecc-graph] changed: 0 defs in 0 files against {}", c.base),
            format!(
                "[ecc-graph] 1 changed lines outside any function (types, consts, impl headers, macros): {ALPHA}"
            ),
        ]
    );
}

/// An unknown --base is a git error.
#[test]
fn unknown_base_is_an_error() {
    let root = repo("unknown-base");
    reindex(&root);
    let e = run(&root, Some("no-such-rev")).unwrap_err();
    assert!(matches!(e, GraphError::Git { .. }), "{e:?}");
    assert!(e.to_string().starts_with("git: "), "{e}");
}
