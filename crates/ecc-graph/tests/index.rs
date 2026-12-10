use std::path::{Path, PathBuf};
use std::process::Command;

use ecc_graph::{
    check, discover, ensure_rebuild, index, index_dir, status_lines, Manifest, Rebuild,
};

mod common;
use common::{copy_dir, fixtures, git_init, runner, tmp};

fn empty_repo(name: &str) -> PathBuf {
    let root = tmp("ecc-graph-index", name);
    git_init(&root);
    root
}

fn repo(name: &str) -> PathBuf {
    let root = empty_repo(name);
    copy_dir(&fixtures().join("mini"), &root);
    root
}

fn indexed(name: &str) -> PathBuf {
    common::indexed("ecc-graph-index", name)
}

fn manifest(root: &Path) -> Manifest {
    Manifest::read(&index_dir(root))
        .unwrap()
        .expect("manifest written")
}

fn append(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    let mut body = std::fs::read_to_string(&path).unwrap();
    body.push_str(text);
    std::fs::write(path, body).unwrap();
}

fn stale_names(root: &Path) -> Vec<String> {
    let roots = discover(root).unwrap();
    let m = manifest(root);
    check(root, &roots, Some(&m)).changed.into_keys().collect()
}

fn dead_pid_lock(root: &Path) {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    std::fs::write(index_dir(root).join("rebuild.lock"), pid.to_string()).unwrap();
}

/// Every workspace and every package outside a workspace is a root, with members from cargo metadata.
#[test]
fn discover_finds_workspace_and_standalone() {
    let root = repo("discover");
    let roots = discover(&root).unwrap();
    let names: Vec<&str> = roots.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["solo", "ws"]);
    let ws = roots.iter().find(|r| r.name == "ws").unwrap();
    assert_eq!(ws.members, ["ws/alpha", "ws/beta", "ws/gamma-tools"]);
}

/// Indexing writes per-root file hashes and adds .ecc-graph/ to .git/info/exclude once.
#[test]
fn index_writes_manifest_and_exclude() {
    let root = indexed("manifest");
    index(&root, false, &runner(&[])).unwrap();
    let m = manifest(&root);
    for name in ["solo", "ws"] {
        assert!(!m.roots[name].files.is_empty(), "{name} has file hashes");
    }
    let exclude = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
    assert_eq!(exclude.lines().filter(|l| *l == ".ecc-graph/").count(), 1);
}

/// An edit to a crate that several roots index makes every one of those roots stale.
#[test]
fn shared_file_edit_makes_every_indexing_root_stale() {
    let root = indexed("shared");
    assert!(stale_names(&root).is_empty());
    append(&root, "ws/alpha/src/lib.rs", "\npub fn added() {}\n");
    assert_eq!(stale_names(&root), ["solo", "ws"]);
}

/// A new .rs file under a root, or a deleted indexed file, makes that root stale without an error.
#[test]
fn new_and_deleted_files_make_root_stale() {
    let root = indexed("new-deleted");
    std::fs::write(root.join("ws/beta/src/extra.rs"), "pub fn extra() {}\n").unwrap();
    assert_eq!(stale_names(&root), ["ws"]);
    std::fs::remove_file(root.join("ws/beta/src/extra.rs")).unwrap();
    assert!(stale_names(&root).is_empty());
    std::fs::remove_file(root.join("ws/beta/src/lib.rs")).unwrap();
    assert_eq!(stale_names(&root), ["ws"]);
}

/// A stale query starts one detached rebuild; the next query sees it running.
#[test]
fn stale_query_starts_one_rebuild() {
    let root = indexed("one-rebuild");
    append(&root, "ws/beta/src/lib.rs", "\npub fn added() {}\n");
    let slow = runner(&[("FAKE_SLEEP", "3")]);
    let roots = discover(&root).unwrap();
    let m = manifest(&root);
    let f = check(&root, &roots, Some(&m));
    let first = ensure_rebuild(&root, &f, Some(&m), &slow);
    assert_eq!(first, Rebuild::Started);
    let started = status_lines(&f, &first, Some(&m));
    assert_eq!(
        started,
        ["[ecc-graph] stale: 1 files changed; rebuild started (last took 0 s), answering from old index"]
    );
    let second = ensure_rebuild(&root, &f, Some(&m), &slow);
    assert!(matches!(second, Rebuild::Running { .. }), "{second:?}");
    let running = status_lines(&f, &second, Some(&m));
    assert_eq!(running.len(), 1);
    assert!(running[0].starts_with("[ecc-graph] stale: rebuild running for "));
    assert!(running[0].ends_with(" s, answering from old index"));
}

/// A lock left by a dead rebuilder is taken over.
#[test]
fn dead_pid_lock_taken_over() {
    let root = indexed("dead-lock");
    append(&root, "ws/beta/src/lib.rs", "\npub fn added() {}\n");
    dead_pid_lock(&root);
    let roots = discover(&root).unwrap();
    let m = manifest(&root);
    let f = check(&root, &roots, Some(&m));
    assert_eq!(
        ensure_rebuild(&root, &f, Some(&m), &runner(&[])),
        Rebuild::Started
    );
}

/// Two queries racing for a lock left by a dead rebuilder start exactly one rebuild.
#[test]
fn racing_takeover_of_dead_lock_starts_one_rebuild() {
    let root = indexed("dead-lock-race");
    append(&root, "ws/beta/src/lib.rs", "\npub fn added() {}\n");
    let slow = runner(&[("FAKE_SLEEP", "3")]);
    dead_pid_lock(&root);
    let roots = discover(&root).unwrap();
    let m = manifest(&root);
    let f = check(&root, &roots, Some(&m));
    let barrier = std::sync::Barrier::new(2);
    let results: Vec<Rebuild> = std::thread::scope(|s| {
        let racers: Vec<_> = (0..2)
            .map(|_| {
                s.spawn(|| {
                    barrier.wait();
                    ensure_rebuild(&root, &f, Some(&m), &slow)
                })
            })
            .collect();
        racers.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let started = results.iter().filter(|r| **r == Rebuild::Started).count();
    let running = results
        .iter()
        .filter(|r| matches!(r, Rebuild::Running { .. }))
        .count();
    assert_eq!((started, running), (1, 1), "{results:?}");
}

/// A failed rebuild keeps the old index, says so, and starts no new rebuild until a file changes.
#[test]
fn failed_rebuild_keeps_old_index_and_backs_off() {
    let root = indexed("failed");
    let scip = index_dir(&root).join("ws.scip");
    std::fs::write(&scip, b"old index bytes").unwrap();
    append(&root, "ws/beta/src/lib.rs", "\npub fn added() {}\n");
    let report = index(&root, true, &runner(&[("FAKE_EXIT", "1")])).unwrap();
    assert_eq!(report.failed, ["ws"]);
    assert_eq!(std::fs::read(&scip).unwrap(), b"old index bytes");
    let roots = discover(&root).unwrap();
    let m = manifest(&root);
    assert!(m.last_failure.is_some());
    let f = check(&root, &roots, Some(&m));
    let r = ensure_rebuild(&root, &f, Some(&m), &runner(&[]));
    assert_eq!(r, Rebuild::Backoff);
    assert!(status_lines(&f, &r, Some(&m))
        .contains(&"[ecc-graph] last rebuild failed, see .ecc-graph/rebuild.log".to_string()));
    append(&root, "ws/alpha/src/lib.rs", "\npub fn added() {}\n");
    let f = check(&root, &roots, Some(&m));
    assert_eq!(
        ensure_rebuild(&root, &f, Some(&m), &runner(&[])),
        Rebuild::Started
    );
}

/// A root with no manifest entry is reported as not indexed.
#[test]
fn missing_root_reported() {
    let root = indexed("missing");
    let mut m = manifest(&root);
    m.roots.remove("solo");
    m.write_atomic(&index_dir(&root)).unwrap();
    let roots = discover(&root).unwrap();
    let m = manifest(&root);
    let f = check(&root, &roots, Some(&m));
    assert_eq!(f.missing, ["solo"]);
    assert!(status_lines(&f, &Rebuild::None, Some(&m))
        .contains(&"[ecc-graph] not indexed: solo".to_string()));
}

/// Roots whose dirs map to the same name (a/b and a-b) get distinct names, and adding a-b leaves a/b's name unchanged.
#[test]
fn colliding_root_names_stay_distinct() {
    let root = empty_repo("name-collision");
    let add = |dir: &str| {
        std::fs::create_dir_all(root.join(dir)).unwrap();
        std::fs::write(
            root.join(dir).join("Cargo.toml"),
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
    };
    add("a/b");
    let before = discover(&root).unwrap();
    add("a-b");
    let roots = discover(&root).unwrap();
    assert_eq!(roots.len(), 2);
    assert_ne!(roots[0].name, roots[1].name);
    assert_ne!(roots[0].scip, roots[1].scip);
    let ab = roots.iter().find(|r| r.dir == "a/b").unwrap();
    assert_eq!((&ab.name, &ab.scip), (&before[0].name, &before[0].scip));
}

fn defs_total(root: &Path) -> String {
    common::stdout(&common::run(root, &["defs", "total"]))
}

fn rewrite_ws_entry(root: &Path, edit: impl FnOnce(&mut Manifest)) {
    let mut m = manifest(root);
    edit(&mut m);
    m.write_atomic(&index_dir(root)).unwrap();
    assert!(index_dir(root).join("ws.scip").is_file());
}

/// A .scip file whose name has no manifest entry is not loaded.
#[test]
fn scip_without_manifest_entry_is_not_loaded() {
    let root = indexed("no-entry-not-loaded");
    rewrite_ws_entry(&root, |m| {
        m.roots.remove("ws");
    });
    let text = defs_total(&root);
    assert!(!text.lines().any(|l| l.starts_with("ws/")), "{text}");
}

/// A .scip file whose manifest entry names another dir is not loaded.
#[test]
fn manifest_entry_for_other_dir_is_not_loaded() {
    let root = indexed("other-dir-not-loaded");
    rewrite_ws_entry(&root, |m| {
        m.roots.get_mut("ws").expect("ws entry").dir = "elsewhere".into();
    });
    let text = defs_total(&root);
    assert!(!text.lines().any(|l| l.starts_with("ws/")), "{text}");
}

fn symbols(root: &Path) -> Vec<String> {
    std::fs::read_to_string(index_dir(root).join("symbols.txt"))
        .expect("symbols.txt written")
        .lines()
        .map(str::to_string)
        .collect()
}

/// Index writes symbols.txt: sorted, unique, non-test definition names only.
#[test]
fn symbols_file_written() {
    let root = indexed("symbols-written");
    let names = symbols(&root);
    let mut sorted = names.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(names, sorted);
    assert!(names.iter().any(|n| n == "never_called"), "{names:?}");
    assert!(
        !names.iter().any(|n| n == "only_tested_is_six"),
        "{names:?}"
    );
    assert!(
        !names.iter().any(|n| n == "integration_calls_it"),
        "{names:?}"
    );
}

/// A fresh index run rewrites a deleted symbols.txt with the same content.
#[test]
fn symbols_file_written_when_fresh() {
    let root = indexed("symbols-fresh");
    let before = symbols(&root);
    std::fs::remove_file(index_dir(&root).join("symbols.txt")).unwrap();
    let report = index(&root, true, &runner(&[])).unwrap();
    assert!(report.built.is_empty(), "{report:?}");
    assert_eq!(symbols(&root), before);
}

/// symbols.txt holds no struct field names.
#[test]
fn symbols_file_has_no_fields() {
    let root = indexed("symbols-no-fields");
    let names = symbols(&root);
    assert!(names.iter().any(|n| n == "Config"), "{names:?}");
    assert!(!names.iter().any(|n| n == "a"), "{names:?}");
}
