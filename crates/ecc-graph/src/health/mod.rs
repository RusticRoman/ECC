pub mod collect;
pub mod parse;
pub mod report;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::index::add_exclude;
use crate::manifest::INDEX_DIR;
use crate::model::{under, GraphError, RootIndex};
use crate::query::repo_path;
use crate::roots::{root_index, shown};

pub use collect::{run_step, tool_names, Ctx, StepRun, StepSpec, ROBUST_LINTS, SPEED_LINTS};
pub use report::render;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Compile,
    Robust,
    Speed,
}

#[derive(Debug, Default, Clone)]
pub struct HealthArgs {
    pub root: Option<String>,
    pub only: Vec<Section>,
    pub report_only: bool,
    pub runner: Option<String>,
}

pub const CARGO_ENV: &str = "ECC_HEALTH_CARGO";
pub const RUNNER_ENV: &str = "ECC_HEALTH_RUNNER";

pub fn health(
    git_root: &Path,
    cwd: &Path,
    roots: &[RootIndex],
    args: &HealthArgs,
) -> Result<PathBuf, GraphError> {
    let root = pick(git_root, cwd, roots, args.root.as_deref())?;
    let out = format!("{INDEX_DIR}/health/{}", root.name);
    let dir = git_root.join(&out);
    let raw = dir.join("raw");
    std::fs::create_dir_all(&raw)?;
    add_exclude(git_root)?;
    if !args.report_only {
        let cargo = std::env::var(CARGO_ENV).unwrap_or_else(|_| "cargo".to_string());
        let root_dir = git_root.join(&root.dir);
        let depth = root.dir.split('/').filter(|p| !p.is_empty()).count();
        let ctx = Ctx {
            list: collect::cargo_list(&cargo, &root_dir),
            raw_rel: format!("{}{out}/raw", "../".repeat(depth)),
            root_dir,
            raw,
            out,
            cargo,
            runner: args
                .runner
                .clone()
                .or_else(|| std::env::var(RUNNER_ENV).ok()),
        };
        for spec in collect::steps(&ctx)
            .iter()
            .filter(|s| args.only.is_empty() || s.sections.iter().any(|x| args.only.contains(x)))
        {
            let mut run = run_step(&collect::with_packages(spec, &ctx), &ctx);
            if spec.name == collect::UNSAFE && run.exit == Some(0) {
                if let Err(e) = collect::scan_unsafe(git_root, &ctx.raw) {
                    collect::fail(&ctx.raw, &mut run, &e);
                    collect::save(&ctx.raw, &run);
                }
            }
        }
    }
    let (text, json) = render(&dir, &root.dir)?;
    std::fs::write(dir.join("health.json"), format!("{json:#}\n"))?;
    let report = dir.join("report.md");
    std::fs::write(&report, text)?;
    Ok(report)
}

fn pick(
    git_root: &Path,
    cwd: &Path,
    roots: &[RootIndex],
    chosen: Option<&str>,
) -> Result<RootIndex, GraphError> {
    let needs = || GraphError::NeedsRoot {
        dirs: roots
            .iter()
            .map(|r| shown(&r.dir))
            .collect::<Vec<_>>()
            .join(", "),
    };
    if let Some(chosen) = chosen {
        let dir = repo_path(chosen, cwd, git_root);
        let dir = dir.trim_end_matches('/');
        let dir = if dir == "." { "" } else { dir };
        return match roots.iter().find(|r| r.dir == dir) {
            Some(r) => Ok(r.clone()),
            None if git_root.join(dir).join("Cargo.toml").is_file() => {
                Ok(root_index(dir.to_string(), Vec::new()))
            }
            None => Err(needs()),
        };
    }
    let here = repo_path(".", cwd, git_root);
    let holding = roots
        .iter()
        .filter(|r| under(&here, &r.dir))
        .max_by_key(|r| r.dir.len());
    match (holding, roots) {
        (Some(r), _) => Ok(r.clone()),
        (None, [only]) => Ok(only.clone()),
        _ => Err(needs()),
    }
}
