use std::io::ErrorKind;
use std::path::Path;

use serde_json::{json, Value};

use super::collect::{
    StepRun, AUDIT, BLOAT, CLIPPY, DUPS, LLVM_LINES, MACHETE, ROBUST_LINTS, TEST_BINS, TIMINGS,
    UNSAFE, UNSAFE_COUNTS,
};
use super::parse::{
    audit, bloat, dups, lints, per_package, test_bins, timings, total_seconds, Lint,
};
use crate::manifest::INDEX_DIR;
use crate::model::GraphError;
use crate::roots::shown;

const SLOWEST: usize = 10;
const MANY_TEST_BINS: usize = 3;
const NOT_RUN: &str = "Not run.";
const HEAD_LINES: usize = 15;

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
    let (robust_lints, speed_lints): (Vec<&Lint>, Vec<&Lint>) = lints
        .iter()
        .partition(|l| ROBUST_LINTS.contains(&l.lint.as_str()));
    let llvm: Vec<(String, Vec<String>)> = if ran(LLVM_LINES) {
        per_package(&read(&format!("{LLVM_LINES}.out")))
            .into_iter()
            .map(|(p, lines)| (p, lines.into_iter().take(HEAD_LINES).collect()))
            .collect()
    } else {
        Vec::new()
    };
    let machete: Vec<String> = if ran(MACHETE) {
        read(&format!("{MACHETE}.out"))
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect()
    } else {
        Vec::new()
    };
    let sizes: Vec<(String, Vec<(String, u64)>)> = if ran(BLOAT) {
        per_package(&read(&format!("{BLOAT}.out")))
            .into_iter()
            .filter_map(|(p, lines)| Some((p, bloat(&lines.join("\n"))?)))
            .collect()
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
    let usable = |r: &StepRun| match r.step.as_str() {
        TIMINGS => units.is_some(),
        AUDIT => vulns.is_some(),
        UNSAFE => unsafe_counts.is_some(),
        step => {
            r.exit == Some(0)
                || match step {
                    DUPS => !dups.is_empty(),
                    TEST_BINS => !bins.is_empty(),
                    CLIPPY => !lints.is_empty(),
                    LLVM_LINES => llvm.iter().any(|(_, l)| !l.is_empty()),
                    MACHETE => !machete.is_empty(),
                    BLOAT => !sizes.is_empty(),
                    _ => false,
                }
        }
    };
    let skipped: Vec<&StepRun> = runs.iter().filter(|r| r.skipped.is_some()).collect();
    let failed: Vec<&StepRun> = runs
        .iter()
        .filter(|r| r.skipped.is_none() && !usable(r))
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
    md.push_str("### LLVM lines\n\n");
    block(
        &mut md,
        state(LLVM_LINES, llvm.is_empty()),
        llvm.iter()
            .map(|(p, lines)| format!("#### {p}\n\n```text\n{}\n```\n", lines.join("\n"))),
    );
    md.push_str("### Unused dependencies\n\n");
    block(
        &mut md,
        state(MACHETE, machete.is_empty()),
        std::iter::once(format!("```text\n{}\n```", machete.join("\n"))),
    );
    md.push_str("## Robustness\n\n### Lints\n\n");
    block(
        &mut md,
        state(CLIPPY, robust_lints.is_empty()),
        robust_lints.iter().map(|l| lint_line(l)),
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
    md.push_str("## Runtime and size\n\n### Lints\n\n");
    block(
        &mut md,
        state(CLIPPY, speed_lints.is_empty()),
        speed_lints.iter().map(|l| lint_line(l)),
    );
    md.push_str("### Binary size\n\n");
    block(
        &mut md,
        state(BLOAT, sizes.is_empty()),
        sizes.iter().map(|(p, crates)| {
            let lines: Vec<String> = crates
                .iter()
                .map(|(name, size)| format!("- {name}: {size} bytes"))
                .collect();
            format!("#### {p}\n\n{}\n", lines.join("\n"))
        }),
    );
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
            "llvm_lines": llvm.iter().map(|(p, head)| json!({"package": p, "head": head})).collect::<Vec<_>>(),
            "machete": machete,
        },
        "robust": {
            "lints": robust_lints.iter().map(|l| lint_json(l)).collect::<Vec<_>>(),
            "vulnerabilities": {"count": count, "ids": ids},
            "unsafe": unsafe_counts.iter().flatten().map(|(p, n)| json!({"package": p, "lines": n})).collect::<Vec<_>>(),
        },
        "speed": {
            "lints": speed_lints.iter().map(|l| lint_json(l)).collect::<Vec<_>>(),
            "bloat": sizes.iter().map(|(p, crates)| json!({
                "package": p,
                "crates": crates.iter().map(|(name, size)| json!({"name": name, "size": size})).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        },
        "skipped": skipped.iter().map(|r| json!({"step": r.step, "install": r.skipped})).collect::<Vec<_>>(),
        "failed": failed.iter().map(|r| json!({"step": r.step, "exit": r.exit, "err": err_path(&r.step)})).collect::<Vec<_>>(),
    });
    Ok((md, json))
}

fn lint_line(l: &Lint) -> String {
    format!("- {}: {} {}", l.package, l.lint, l.count)
}

fn lint_json(l: &Lint) -> Value {
    json!({"package": l.package, "lint": l.lint, "count": l.count})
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
