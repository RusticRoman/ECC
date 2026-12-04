use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

use super::parse::{package_dirs, unsafe_lines};
use super::Section;
use crate::load::is_test_path;
use crate::model::under;
use crate::roots::{git_files, rust_files_under};

pub(crate) const TIMINGS: &str = "timings";
pub(crate) const DUPS: &str = "dups";
pub(crate) const TEST_BINS: &str = "test-bins";
pub(crate) const CLIPPY: &str = "clippy";
pub(crate) const AUDIT: &str = "audit";
pub(crate) const UNSAFE: &str = "unsafe";
pub(crate) const UNSAFE_COUNTS: &str = "unsafe.tsv";

pub const ROBUST_LINTS: &[&str] = &[
    "clippy::unwrap_used",
    "clippy::expect_used",
    "clippy::indexing_slicing",
    "clippy::panic",
    "clippy::await_holding_lock",
    "clippy::await_holding_refcell_ref",
];

const COMPILE: &[Section] = &[Section::Compile];
const ROBUST: &[Section] = &[Section::Robust];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRun {
    pub step: String,
    pub argv: Vec<String>,
    pub exit: Option<i32>,
    pub seconds: f64,
    pub skipped: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StepSpec {
    pub name: &'static str,
    pub sections: &'static [Section],
    pub needs: Option<&'static str>,
    pub compiles: bool,
    pub argv: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Ctx {
    pub root_dir: PathBuf,
    pub raw: PathBuf,
    pub raw_rel: String,
    pub out: String,
    pub cargo: String,
    pub runner: Option<String>,
    pub list: Vec<String>,
}

pub fn tool_names(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

pub(crate) fn cargo_list(cargo: &str, dir: &Path) -> Vec<String> {
    Command::new(cargo)
        .arg("--list")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| tool_names(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

pub(crate) fn steps(ctx: &Ctx) -> Vec<StepSpec> {
    let cargo = |args: &[&str]| {
        std::iter::once(ctx.cargo.clone())
            .chain(args.iter().map(|a| a.to_string()))
            .collect()
    };
    vec![
        StepSpec {
            name: TIMINGS,
            sections: COMPILE,
            needs: None,
            compiles: true,
            argv: vec!["sh".into(), "-c".into(), timings_line(ctx)],
        },
        StepSpec {
            name: DUPS,
            sections: COMPILE,
            needs: None,
            compiles: false,
            argv: cargo(&["tree", "-d", "--prefix", "depth", "--format", "{p}"]),
        },
        StepSpec {
            name: TEST_BINS,
            sections: COMPILE,
            needs: None,
            compiles: false,
            argv: cargo(&["metadata", "--no-deps", "--format-version", "1"]),
        },
        StepSpec {
            name: CLIPPY,
            sections: ROBUST,
            needs: None,
            compiles: true,
            argv: cargo(&["clippy", "--workspace", "--message-format=json", "--"])
                .into_iter()
                .chain(
                    ROBUST_LINTS
                        .iter()
                        .flat_map(|l| ["-W".to_string(), l.to_string()]),
                )
                .collect(),
        },
        StepSpec {
            name: AUDIT,
            sections: ROBUST,
            needs: Some("audit"),
            compiles: false,
            argv: cargo(&["audit", "--json"]),
        },
        StepSpec {
            name: UNSAFE,
            sections: ROBUST,
            needs: None,
            compiles: false,
            argv: cargo(&["metadata", "--no-deps", "--format-version", "1"]),
        },
    ]
}

pub(crate) fn scan_unsafe(git_root: &Path, raw: &Path) -> io::Result<()> {
    let metadata = std::fs::read_to_string(raw.join(format!("{UNSAFE}.out")))?;
    let base = git_root.canonicalize()?;
    let mut dirs: Vec<(String, String)> = package_dirs(&metadata)
        .into_iter()
        .filter_map(|(name, dir)| {
            let dir = Path::new(&dir).canonicalize().ok()?;
            let rel = dir.strip_prefix(&base).ok()?.to_string_lossy().into_owned();
            Some((name, rel))
        })
        .collect();
    dirs.sort_by_key(|(_, d)| std::cmp::Reverse(d.len()));
    let files = git_files(git_root);
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for file in rust_files_under(&files, "").filter(|f| !is_test_path(f)) {
        let Some((name, _)) = dirs.iter().find(|(_, d)| under(file, d)) else {
            continue;
        };
        let text = std::fs::read_to_string(git_root.join(file)).unwrap_or_default();
        *counts.entry(name.as_str()).or_default() += unsafe_lines(&text);
    }
    let text: String = counts
        .iter()
        .filter(|(_, n)| **n > 0)
        .map(|(name, n)| format!("{name}\t{n}\n"))
        .collect();
    std::fs::write(raw.join(UNSAFE_COUNTS), text)
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn timings_line(ctx: &Ctx) -> String {
    format!(
        "{} build --timings --target-dir target/health; code=$?; cp target/health/cargo-timings/cargo-timing.html {}/timings.html; rm -rf target/health; exit $code",
        quote(&ctx.cargo),
        quote(&ctx.raw_rel)
    )
}

pub fn run_step(spec: &StepSpec, ctx: &Ctx) -> StepRun {
    clear(&ctx.raw, spec.name);
    let mut run = StepRun {
        step: spec.name.to_string(),
        argv: spec.argv.clone(),
        exit: None,
        seconds: 0.0,
        skipped: None,
    };
    if let Some(tool) = spec.needs.filter(|t| !ctx.list.iter().any(|n| n == t)) {
        run.skipped = Some(format!("cargo install --locked cargo-{tool}"));
    } else {
        if let Some(runner) = ctx.runner.as_deref().filter(|_| spec.compiles) {
            run.argv = runner
                .split_whitespace()
                .map(|w| w.replace("{out}", &ctx.out))
                .chain(spec.argv.iter().cloned())
                .collect();
        }
        let err = ctx.raw.join(format!("{}.err", spec.name));
        let started = Instant::now();
        run.exit = match exec(&run.argv, ctx, spec.name) {
            Ok(code) => code,
            Err(e) => {
                if let Err(w) = std::fs::write(&err, format!("{e}\n")) {
                    eprintln!("[ecc-graph] cannot write {}: {w}", err.display());
                }
                None
            }
        };
        run.seconds = started.elapsed().as_secs_f64();
    }
    let json = ctx.raw.join(format!("{}.json", spec.name));
    let written = serde_json::to_string(&run)
        .map_err(io::Error::from)
        .and_then(|text| std::fs::write(&json, text));
    if let Err(e) = written {
        eprintln!("[ecc-graph] cannot write {}: {e}", json.display());
    }
    run
}

fn exec(argv: &[String], ctx: &Ctx, name: &str) -> io::Result<Option<i32>> {
    let (program, rest) = argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
    let status = Command::new(program)
        .args(rest)
        .current_dir(&ctx.root_dir)
        .stdin(Stdio::null())
        .stdout(File::create(ctx.raw.join(format!("{name}.out")))?)
        .stderr(File::create(ctx.raw.join(format!("{name}.err")))?)
        .status()?;
    Ok(status.code())
}

fn clear(raw: &Path, step: &str) {
    let prefix = format!("{step}.");
    let Ok(entries) = std::fs::read_dir(raw) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            if let Err(e) = std::fs::remove_file(entry.path()) {
                eprintln!("[ecc-graph] cannot remove {}: {e}", entry.path().display());
            }
        }
    }
}
