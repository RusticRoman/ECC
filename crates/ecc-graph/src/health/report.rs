use std::io::ErrorKind;
use std::path::Path;

use serde_json::{json, Value};

use super::collect::{StepRun, AUDIT, CLIPPY, DUPS, TEST_BINS, TIMINGS, UNSAFE, UNSAFE_COUNTS};
use super::parse::{audit, dups, lints, test_bins, timings, total_seconds};
use crate::manifest::INDEX_DIR;
use crate::model::GraphError;
use crate::roots::shown;

const SLOWEST: usize = 10;
const MANY_TEST_BINS: usize = 3;
const NOT_RUN: &str = "Not run.";

pub fn render(dir: &Path, root_dir: &str) -> Result<(String, Value), GraphError> {
    let raw = dir.join("raw");
    let runs = read_runs(&raw)?;
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let read = |file: &str| std::fs::read_to_string(raw.join(file)).unwrap_or_default();
    let ran = |step: &str| runs.iter().any(|r| r.step == step && r.skipped.is_none());
    let units = ran(TIMINGS)
        .then(|| timings(&read("timings.html")))
        .flatten();
    let dups = if ran(DUPS) {
        dups(&read(&format!("{DUPS}.out")))
    } else {
        Vec::new()
    };
    let bins = if ran(TEST_BINS) {
        test_bins(&read(&format!("{TEST_BINS}.out")))
    } else {
        Vec::new()
    };
    let metadata = [UNSAFE, TEST_BINS]
        .into_iter()
        .map(|s| read(&format!("{s}.out")))
        .find(|t| !t.trim().is_empty())
        .unwrap_or_default();
    let lints = if ran(CLIPPY) {
        lints(&read(&format!("{CLIPPY}.out")), &metadata)
    } else {
        Vec::new()
    };
    let vulns = ran(AUDIT)
        .then(|| audit(&read(&format!("{AUDIT}.out"))))
        .flatten();
    let unsafe_counts: Option<Vec<(String, usize)>> =
        std::fs::read_to_string(raw.join(UNSAFE_COUNTS))
            .ok()
            .filter(|_| ran(UNSAFE))
            .map(|text| {
                text.lines()
                    .filter_map(|l| {
                        let (name, n) = l.split_once('\t')?;
                        Some((name.to_string(), n.parse().ok()?))
                    })
                    .collect()
            });
    let usable = |step: &str| match step {
        TIMINGS => units.is_some(),
        DUPS => !dups.is_empty(),
        TEST_BINS => !bins.is_empty(),
        CLIPPY => !lints.is_empty(),
        AUDIT => vulns.is_some(),
        UNSAFE => unsafe_counts.is_some(),
        _ => false,
    };
    let skipped: Vec<&StepRun> = runs.iter().filter(|r| r.skipped.is_some()).collect();
    let failed: Vec<&StepRun> = runs
        .iter()
        .filter(|r| r.skipped.is_none() && r.exit != Some(0) && !usable(&r.step))
        .collect();
    let err_path = |step: &str| format!("{INDEX_DIR}/health/{name}/raw/{step}.err");
    let state = |step: &str, empty: bool| {
        if !ran(step) {
            Some(NOT_RUN)
        } else if failed.iter().any(|r| r.step == step) {
            Some("Failed.")
        } else if empty {
            Some("None.")
        } else {
            None
        }
    };

    let mut md = format!("# Rust health: {}\n\n## Compile time\n\n", shown(root_dir));
    if let Some(units) = &units {
        md.push_str(&format!("total: {:.1} s\n\n", total_seconds(units)));
    }
    md.push_str("### Slowest units\n\n");
    block(
        &mut md,
        state(TIMINGS, units.as_ref().is_none_or(Vec::is_empty)),
        units.iter().flatten().take(SLOWEST).map(|u| {
            let target = if u.target.is_empty() {
                String::new()
            } else {
                format!(" {}", u.target)
            };
            format!("- {} v{}{target}: {:.1} s", u.name, u.version, u.seconds)
        }),
    );
    md.push_str("### Duplicate versions\n\n");
    block(
        &mut md,
        state(DUPS, dups.is_empty()),
        dups.iter()
            .map(|d| format!("- {}: {}", d.name, d.versions.join(", "))),
    );
    md.push_str("### Test binaries\n\n");
    block(
        &mut md,
        state(TEST_BINS, bins.is_empty()),
        bins.iter().map(|(package, count)| {
            let flag = if *count > MANY_TEST_BINS {
                format!(" (more than {MANY_TEST_BINS})")
            } else {
                String::new()
            };
            let noun = if *count == 1 { "target" } else { "targets" };
            format!("- {package}: {count} test {noun}{flag}")
        }),
    );
    md.push_str("## Robustness\n\n### Lints\n\n");
    block(
        &mut md,
        state(CLIPPY, lints.is_empty()),
        lints
            .iter()
            .map(|l| format!("- {}: {} {}", l.package, l.lint, l.count)),
    );
    md.push_str("### Vulnerabilities\n\n");
    let (count, ids) = vulns.unwrap_or_default();
    block(
        &mut md,
        state(AUDIT, count == 0),
        std::iter::once(format!("count: {count}\n")).chain(ids.iter().map(|id| format!("- {id}"))),
    );
    md.push_str("### Unsafe code\n\n");
    block(
        &mut md,
        state(UNSAFE, unsafe_counts.as_ref().is_none_or(Vec::is_empty)),
        unsafe_counts.iter().flatten().map(|(package, n)| {
            let noun = if *n == 1 { "line" } else { "lines" };
            format!("- {package}: {n} {noun}")
        }),
    );
    md.push_str(&format!("## Runtime and size\n\n{NOT_RUN}\n\n"));
    md.push_str("## Skipped\n\n");
    block(
        &mut md,
        skipped.is_empty().then_some("None."),
        skipped
            .iter()
            .map(|r| format!("- {}: {}", r.step, r.skipped.as_deref().unwrap_or_default())),
    );
    md.push_str("## Failed\n\n");
    block(
        &mut md,
        failed.is_empty().then_some("None."),
        failed.iter().map(|r| {
            let exit = r.exit.map_or("none".to_string(), |c| c.to_string());
            format!("- {}: exit {exit}, see {}", r.step, err_path(&r.step))
        }),
    );
    let md = format!("{}\n", md.trim_end());

    let json = json!({
        "root": root_dir,
        "compile": {
            "total_seconds": units.as_deref().map_or(0.0, total_seconds),
            "units": units.iter().flatten().map(|u| json!({
                "name": u.name, "version": u.version, "target": u.target, "seconds": u.seconds,
            })).collect::<Vec<_>>(),
            "dups": dups.iter().map(|d| json!({"name": d.name, "versions": d.versions})).collect::<Vec<_>>(),
            "test_bins": bins.iter().map(|(p, n)| json!({"package": p, "count": n})).collect::<Vec<_>>(),
            "llvm_lines": [],
            "machete": [],
        },
        "robust": {
            "lints": lints.iter().map(|l| json!({"package": l.package, "lint": l.lint, "count": l.count})).collect::<Vec<_>>(),
            "vulnerabilities": {"count": count, "ids": ids},
            "unsafe": unsafe_counts.iter().flatten().map(|(p, n)| json!({"package": p, "lines": n})).collect::<Vec<_>>(),
        },
        "speed": Value::Null,
        "skipped": skipped.iter().map(|r| json!({"step": r.step, "install": r.skipped})).collect::<Vec<_>>(),
        "failed": failed.iter().map(|r| json!({"step": r.step, "exit": r.exit, "err": err_path(&r.step)})).collect::<Vec<_>>(),
    });
    Ok((md, json))
}

fn block(md: &mut String, state: Option<&str>, lines: impl Iterator<Item = String>) {
    match state {
        Some(state) => md.push_str(state),
        None => md.push_str(&lines.collect::<Vec<_>>().join("\n")),
    }
    md.push_str("\n\n");
}

fn read_runs(raw: &Path) -> Result<Vec<StepRun>, GraphError> {
    let entries = match std::fs::read_dir(raw) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut runs = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "json") {
            match serde_json::from_str::<StepRun>(&std::fs::read_to_string(&path)?) {
                Ok(run) => runs.push(run),
                Err(e) => eprintln!("[ecc-graph] cannot read {}: {e}", path.display()),
            }
        }
    }
    runs.sort_by(|a, b| a.step.cmp(&b.step));
    Ok(runs)
}
