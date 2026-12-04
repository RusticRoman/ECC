use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ecc_graph::discover;
use ecc_graph::health::parse::{
    audit, bloat, dups, lints, test_bins, timings, total_seconds, unsafe_lines, Lint,
};
use ecc_graph::health::{
    health, render, run_step, tool_names, Ctx, HealthArgs, Section, StepSpec, CARGO_ENV,
};
use ecc_graph::GraphError;

mod common;
use common::{copy_dir, fixtures, git_init, tmp};

fn health_fixture(file: &str) -> PathBuf {
    fixtures().join("health").join(file)
}

fn fake_cargo() -> String {
    health_fixture("fake-cargo.sh")
        .to_string_lossy()
        .into_owned()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn repo(name: &str) -> PathBuf {
    let root = tmp("ecc-graph-health", name);
    git_init(&root);
    copy_dir(&fixtures().join("mini"), &root);
    root
}

fn fake_dir(root: &Path, with_tree: bool) -> PathBuf {
    let dir = root.join("fake-cargo");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(health_fixture("timings.html"), dir.join("timings.html")).unwrap();
    std::fs::copy(health_fixture("metadata.json"), dir.join("metadata.out")).unwrap();
    if with_tree {
        std::fs::copy(health_fixture("tree-d.txt"), dir.join("tree.out")).unwrap();
    }
    dir
}

fn run_health(root: &Path, cargo: &str, extra: &[&str], env: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ecc-graph"))
        .args(["health", "--root", "ws"])
        .args(extra)
        .env(CARGO_ENV, cargo)
        .env("FAKE_CARGO_LIST", "build tree metadata")
        .envs(env.iter().copied())
        .current_dir(root)
        .output()
        .unwrap()
}

fn report_path(out: &Output) -> PathBuf {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let path = stdout
        .trim()
        .strip_prefix("[ecc-graph] health report: ")
        .unwrap_or_else(|| panic!("status line: {stdout}"));
    PathBuf::from(path)
}

/// B1: cargo-timing.html UNIT_DATA gives the total and the units slowest first.
#[test]
fn timings_parse() {
    let units = timings(&read(&health_fixture("timings.html"))).unwrap();
    assert_eq!(total_seconds(&units), 6.5);
    assert_eq!(units[0].name, "beta");
    assert_eq!(units[0].seconds, 4.0);
    let names: Vec<&str> = units.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["beta", "alpha", "serde"]);
}

/// B1: cargo tree -d output gives each package built in two or more versions.
#[test]
fn dups_parse() {
    let found = dups(&read(&health_fixture("tree-d.txt")));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "syn");
    assert_eq!(found[0].versions, ["1.0.109", "2.0.90"]);
}

/// B1: cargo metadata gives the count of test targets per package.
#[test]
fn test_bins_parse() {
    let bins = test_bins(&read(&health_fixture("metadata.json")));
    assert_eq!(bins[0], ("gamma-tools".to_string(), 4));
    assert!(bins.contains(&("alpha".to_string(), 1)));
}

/// B2: a tool missing from cargo --list is a skipped step with its install command.
#[test]
fn missing_tool_is_skipped() {
    let base = tmp("ecc-graph-health", "missing-tool");
    let dir = base.join("ws");
    let raw = dir.join("raw");
    std::fs::create_dir_all(&raw).unwrap();
    let listed = Command::new(fake_cargo())
        .arg("--list")
        .env("FAKE_CARGO_LIST", "build tree metadata clippy")
        .output()
        .unwrap();
    let ctx = Ctx {
        root_dir: base.clone(),
        raw: raw.clone(),
        raw_rel: "ws/raw".into(),
        out: "ws".into(),
        cargo: fake_cargo(),
        runner: None,
        list: tool_names(&String::from_utf8_lossy(&listed.stdout)),
    };
    let spec = StepSpec {
        name: "machete",
        sections: &[Section::Compile],
        needs: Some("machete"),
        compiles: false,
        argv: vec![fake_cargo(), "machete".into()],
    };
    let run = run_step(&spec, &ctx);
    assert_eq!(
        run.skipped.as_deref(),
        Some("cargo install --locked cargo-machete")
    );
    assert_eq!(run.exit, None);
    assert!(raw.join("machete.json").is_file());
    let (md, json) = render(&dir, "ws").unwrap();
    assert!(
        md.contains("## Skipped\n\n- machete: cargo install --locked cargo-machete\n"),
        "{md}"
    );
    assert_eq!(json["skipped"][0]["step"], "machete");
    assert_eq!(
        json["skipped"][0]["install"],
        "cargo install --locked cargo-machete"
    );
}

/// Review Focus 4: a step exiting non-zero with no output is under Failed, report written, exit 0.
#[test]
fn failing_step_is_listed() {
    let root = repo("failing-step");
    let fake = fake_dir(&root, false);
    let out = run_health(
        &root,
        &fake_cargo(),
        &[],
        &[
            ("FAKE_CARGO_DIR", fake.to_str().unwrap()),
            ("FAKE_CARGO_EXIT_tree", "101"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report = report_path(&out);
    assert_eq!(report, root.join(".ecc-graph/health/ws/report.md"));
    let md = read(&report);
    assert!(
        md.contains("## Failed\n\n- dups: exit 101, see .ecc-graph/health/ws/raw/dups.err\n"),
        "{md}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&read(&root.join(".ecc-graph/health/ws/health.json"))).unwrap();
    assert_eq!(json["failed"][0]["step"], "dups");
    assert_eq!(json["failed"][0]["exit"], 101);
    assert_eq!(
        json["failed"][0]["err"],
        ".ecc-graph/health/ws/raw/dups.err"
    );
}

/// B: --report-only renders from the saved raw files without running a tool.
#[test]
fn report_only_runs_nothing() {
    let root = repo("report-only");
    let fake = fake_dir(&root, true);
    let first = run_health(
        &root,
        &fake_cargo(),
        &[],
        &[("FAKE_CARGO_DIR", fake.to_str().unwrap())],
    );
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let report = report_path(&first);
    let before = read(&report);
    assert!(before.contains("total: 6.5 s\n"), "{before}");
    assert!(before.contains("- beta v0.1.0: 4.0 s\n"), "{before}");
    assert!(!root.join("ws/target/health").exists());
    let missing = root.join("no-such-cargo");
    let second = run_health(&root, missing.to_str().unwrap(), &["--report-only"], &[]);
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    assert_eq!(read(&report_path(&second)), before);
}

/// B: with several Cargo roots, no --root and a cwd in none of them, health asks for one.
#[test]
fn several_roots_need_a_choice() {
    let root = repo("several-roots");
    let roots = discover(&root).unwrap();
    let err = health(&root, &root, &roots, &HealthArgs::default()).unwrap_err();
    assert!(matches!(err, GraphError::NeedsRoot { .. }), "{err:?}");
    assert_eq!(
        err.to_string(),
        "health needs a Cargo root: cd into one or pass --root (roots: solo, ws)"
    );
}

/// B1: clippy JSON lines give a count per package and clippy lint; other diagnostics are ignored.
#[test]
fn robust_lints_count() {
    let found = lints(
        &read(&health_fixture("clippy.out")),
        &read(&health_fixture("metadata.json")),
    );
    let lint = |lint: &str, count| Lint {
        package: "alpha".into(),
        lint: lint.into(),
        count,
    };
    assert_eq!(
        found,
        [
            lint("clippy::unwrap_used", 2),
            lint("clippy::expect_used", 1)
        ]
    );
}

/// B1: cargo audit --json gives the count and ids, and its exit 1 is not a failed step.
#[test]
fn robust_audit_parse() {
    assert_eq!(
        audit(&read(&health_fixture("audit.out"))),
        Some((1, vec!["RUSTSEC-2099-0001".to_string()]))
    );
    let root = repo("robust-audit");
    let fake = fake_dir(&root, false);
    std::fs::copy(health_fixture("audit.out"), fake.join("audit.out")).unwrap();
    std::fs::copy(health_fixture("clippy.out"), fake.join("clippy.out")).unwrap();
    let out = run_health(
        &root,
        &fake_cargo(),
        &["--only", "robust"],
        &[
            ("FAKE_CARGO_DIR", fake.to_str().unwrap()),
            ("FAKE_CARGO_LIST", "build tree metadata clippy audit"),
            ("FAKE_CARGO_EXIT_audit", "1"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let md = read(&report_path(&out));
    assert!(
        md.contains("### Vulnerabilities\n\ncount: 1\n\n- RUSTSEC-2099-0001\n"),
        "{md}"
    );
    assert!(md.contains("## Failed\n\nNone.\n"), "{md}");
    let json: serde_json::Value =
        serde_json::from_str(&read(&root.join(".ecc-graph/health/ws/health.json"))).unwrap();
    assert_eq!(json["robust"]["vulnerabilities"]["count"], 1);
    assert_eq!(
        json["robust"]["vulnerabilities"]["ids"][0],
        "RUSTSEC-2099-0001"
    );
    assert_eq!(json["robust"]["lints"][0]["lint"], "clippy::unwrap_used");
    assert_eq!(json["failed"], serde_json::json!([]));
}

/// B: lines holding the unsafe keyword are counted; comments and longer words are not.
#[test]
fn robust_unsafe_lines() {
    let text = "unsafe {\n    x\n}\nunsafe fn f() {}\n// unsafe\nlet s = \"unsafely\";\n";
    assert_eq!(unsafe_lines(text), 2);
}

/// B1: cargo bloat JSON gives each crate and its size in the order cargo bloat lists them.
#[test]
fn speed_bloat_parse() {
    assert_eq!(
        bloat(&read(&health_fixture("bloat.out"))),
        Some(vec![
            ("std".to_string(), 300000),
            ("alpha".to_string(), 1200)
        ])
    );
}

/// B: one clippy run fills both lint lists; a speed lint lands in speed.lints only.
#[test]
fn speed_lints_split() {
    let root = repo("speed-lints");
    let fake = fake_dir(&root, false);
    let clone_line = r#"{"reason":"compiler-message","package_id":"path+file:///ws/alpha#0.1.0","message":{"level":"warning","message":"redundant clone","code":{"code":"clippy::redundant_clone","explanation":null}}}"#;
    let clippy = format!("{}{clone_line}\n", read(&health_fixture("clippy.out")));
    std::fs::write(fake.join("clippy.out"), clippy).unwrap();
    let out = run_health(
        &root,
        &fake_cargo(),
        &[],
        &[
            ("FAKE_CARGO_DIR", fake.to_str().unwrap()),
            ("FAKE_CARGO_LIST", "build tree metadata clippy"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let ws = root.join(".ecc-graph/health/ws");
    let argv = read(&ws.join("raw/clippy.json"));
    assert!(
        argv.contains("clippy::unwrap_used") && argv.contains("clippy::redundant_clone"),
        "{argv}"
    );
    let json: serde_json::Value = serde_json::from_str(&read(&ws.join("health.json"))).unwrap();
    assert_eq!(
        json["speed"]["lints"],
        serde_json::json!([{"package": "alpha", "lint": "clippy::redundant_clone", "count": 1}])
    );
    let robust: Vec<&str> = json["robust"]["lints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["lint"].as_str().unwrap())
        .collect();
    assert_eq!(robust, ["clippy::unwrap_used", "clippy::expect_used"]);
    let md = read(&report_path(&out));
    assert!(
        md.contains("## Runtime and size\n\n### Lints\n\n- alpha: clippy::redundant_clone 1\n"),
        "{md}"
    );
}

/// B: llvm-lines keeps the first 15 lines of each package's output in the report.
#[test]
fn speed_llvm_lines_head() {
    let root = repo("speed-llvm-lines");
    let fake = fake_dir(&root, false);
    let lines: String = (1..=40).map(|i| format!("llvm {i:02}\n")).collect();
    std::fs::write(fake.join("llvm-lines.out"), lines).unwrap();
    let out = run_health(
        &root,
        &fake_cargo(),
        &["--only", "compile"],
        &[
            ("FAKE_CARGO_DIR", fake.to_str().unwrap()),
            ("FAKE_CARGO_LIST", "build tree metadata llvm-lines"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let md = read(&report_path(&out));
    assert!(md.contains("#### alpha\n\n```text\nllvm 01\n"), "{md}");
    assert!(md.contains("llvm 15\n```"), "{md}");
    assert!(!md.contains("llvm 16"), "{md}");
    assert_eq!(
        md.lines().filter(|l| l.starts_with("llvm ")).count(),
        30,
        "{md}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&read(&root.join(".ecc-graph/health/ws/health.json"))).unwrap();
    assert_eq!(json["compile"]["llvm_lines"][0]["package"], "alpha");
    assert_eq!(json["compile"]["llvm_lines"][1]["package"], "gamma-tools");
    assert_eq!(
        json["compile"]["llvm_lines"][0]["head"]
            .as_array()
            .unwrap()
            .len(),
        15
    );
}

/// B: --only speed runs neither timings nor dups.
#[test]
fn speed_only_skips_compile() {
    let root = repo("speed-only");
    let fake = fake_dir(&root, true);
    let out = run_health(
        &root,
        &fake_cargo(),
        &["--only", "speed"],
        &[("FAKE_CARGO_DIR", fake.to_str().unwrap())],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let raw = root.join(".ecc-graph/health/ws/raw");
    for file in ["timings.json", "timings.html", "dups.json", "dups.out"] {
        assert!(!raw.join(file).exists(), "{file}");
    }
    assert!(raw.join("clippy.json").is_file());
    assert!(raw.join("bloat.json").is_file());
}
