use std::path::{Path, PathBuf};
use std::process::Command;

use ecc_graph::{
    changed, changed_status_lines, diff_impact, discover, index, index_dir, resolve, Changed,
    DiffImpact, Graph, GraphError, Group, Manifest, Resolved,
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
        .filter(|d| d.loc.path == path && d.is_fn())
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

/// A1: a fn appended after the last fn of a file, mapped through the old side, does not count that fn.
#[test]
fn appended_fn_is_not_its_neighbour() {
    let root = repo("appended");
    reindex(&root);
    let path = root.join(BETA);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}\npub fn appended() -> u32 {{ 0 }}\n")).unwrap();
    let c = run(&root, None).unwrap();
    assert!(c.unmapped.is_empty(), "{:?}", c.unmapped);
    assert!(
        !c.defs.contains(&symbol(&graph(&root), "beta::halts")),
        "{:?}",
        c.defs
    );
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

fn impact_of(root: &Path) -> (Graph, DiffImpact) {
    let g = graph(root);
    let c = run(root, None).unwrap();
    let d = diff_impact(&g, &c.defs, 1);
    (g, d)
}

/// A diff-impact: callers of a changed definition are grouped under it.
#[test]
fn diff_impact_lists_untouched_callers() {
    let root = repo("impact-callers");
    reindex(&root);
    edit(
        &root,
        ALPHA,
        "    p.cost()\n}\n\npub fn dyn_total",
        "    p.cost() + 0\n}\n\npub fn dyn_total",
    );
    let (g, d) = impact_of(&root);
    let total = g.def(&symbol(&g, "alpha::total")).unwrap();
    let group = Group::Changed(format!(
        "{} ({}:{})",
        total.display, total.loc.path, total.loc.line
    ));
    let line = common::line_of("solo/src/lib.rs", "alpha::total(&alpha::A)");
    assert!(
        d.hits.iter().any(|h| h.path == "solo/src/lib.rs"
            && h.line == line
            && h.group.as_ref() == Some(&group)),
        "{:?}",
        d.hits
    );
    assert!(d.lone.is_empty(), "{:?}", d.lone);
}

/// A diff-impact and Review Focus: a caller whose enclosing definition is itself changed is dropped.
#[test]
fn diff_impact_drops_changed_callers() {
    let root = repo("impact-drops");
    reindex(&root);
    edit(
        &root,
        BETA,
        "        alpha::rate() + super::base()\n",
        "        alpha::rate() + super::base() + 0\n",
    );
    edit(
        &root,
        BETA,
        "    split::helper()\n",
        "    split::helper() + 0\n",
    );
    let (g, d) = impact_of(&root);
    let uses = symbol(&g, "beta::uses_split");
    let c = run(&root, None).unwrap();
    assert!(c.defs.contains(&uses), "{:?}", c.defs);
    assert!(
        d.hits
            .iter()
            .all(|h| g.fn_at(&h.path, h.line).is_none_or(|e| e.symbol != uses)),
        "{:?}",
        d.hits
    );
}

/// A diff-impact: a changed definition with no caller outside the change is listed as lone.
#[test]
fn diff_impact_lone() {
    let root = repo("impact-lone");
    reindex(&root);
    edit(
        &root,
        BETA,
        "    never_called_private()\n",
        "    never_called_private() + 0\n",
    );
    let (g, d) = impact_of(&root);
    let name = g
        .def(&symbol(&g, "beta::never_called"))
        .unwrap()
        .display
        .clone();
    assert!(d.lone.contains(&name), "{:?}", d.lone);
}

/// A diff-impact: a clean tree prints zero changed definitions and exits 0.
#[test]
fn diff_impact_no_change_prints_zero() {
    let root = repo("impact-clean");
    reindex(&root);
    let o = common::run(&root, &["diff-impact"]);
    let out = common::stdout(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(
        out.contains("[ecc-graph] changed: 0 defs in 0 files"),
        "{out}"
    );
}
