use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ecc_graph::{callers, impact, index, render, resolve, Def, Graph, Hit, Resolved, RootIndex};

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
