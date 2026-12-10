#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ecc_graph::{index, resolve, Def, Graph, Resolved, RootIndex, Runner};

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn ws_root() -> RootIndex {
    RootIndex {
        name: "ws".into(),
        dir: "ws".into(),
        scip: fixtures().join("mini-ws.scip"),
        members: vec!["ws/alpha".into(), "ws/beta".into(), "ws/gamma-tools".into()],
    }
}

pub fn solo_root() -> RootIndex {
    RootIndex {
        name: "solo".into(),
        dir: "solo".into(),
        scip: fixtures().join("mini-solo.scip"),
        members: vec!["solo".into()],
    }
}

pub fn line_of(file: &str, needle: &str) -> u32 {
    let text = std::fs::read_to_string(fixtures().join("mini").join(file)).unwrap();
    text.lines().position(|l| l.contains(needle)).unwrap() as u32 + 1
}

pub fn copy_dir(from: &Path, to: &Path) {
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

pub fn tmp(group: &str, name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(group)
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

pub fn git_init(dir: &Path) {
    let ok = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git init");
}

pub fn runner(extra: &[(&str, &str)]) -> Runner {
    let mut env = vec![(
        "FAKE_SCIP_DIR".to_string(),
        fixtures().to_string_lossy().into_owned(),
    )];
    env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    Runner {
        indexer: Some(fixtures().join("fake-ra.sh").into()),
        bin: Some(env!("CARGO_BIN_EXE_ecc-graph").into()),
        env,
    }
}

pub fn load() -> Graph {
    Graph::load(&fixtures().join("mini"), &[ws_root(), solo_root()]).expect("fixtures load")
}

pub fn one<'a>(g: &'a Graph, input: &str) -> &'a Def {
    match resolve(g, input) {
        Resolved::One(d) => d,
        Resolved::Many(v) => panic!("{input} is ambiguous: {v:?}"),
        Resolved::None => panic!("{input} matches nothing"),
    }
}

pub fn indexed(group: &str, name: &str) -> PathBuf {
    let root = tmp(group, name);
    copy_dir(&fixtures().join("mini"), &root);
    git_init(&root);
    index(&root, false, &runner(&[])).expect("index fixture repo");
    root
}

pub fn run(dir: &Path, args: &[&str]) -> Output {
    runner(&[])
        .apply(&mut Command::new(env!("CARGO_BIN_EXE_ecc-graph")))
        .args(args)
        .current_dir(dir)
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap())
        .env("ECC_GAIN", "0")
        .output()
        .unwrap()
}

pub fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}
