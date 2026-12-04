use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use crate::load::normalize;
use crate::manifest::{sha256_hex, INDEX_DIR};
use crate::model::{under, GraphError, RootIndex};

pub fn git_root(cwd: &Path) -> Result<PathBuf, GraphError> {
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .output()?;
    if !out.status.success() {
        return Err(GraphError::NotGitRepo);
    }
    Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

pub(crate) fn run_bytes(program: &str, dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

pub(crate) fn run_text(program: &str, dir: &Path, args: &[&str]) -> Option<String> {
    run_bytes(program, dir, args).map(|b| String::from_utf8_lossy(&b).into_owned())
}

pub(crate) fn git(git_root: &Path, args: &[&str]) -> Option<String> {
    run_text("git", git_root, args)
}

pub(crate) fn git_files(git_root: &Path) -> Vec<String> {
    let listing = git(
        git_root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )
    .unwrap_or_default();
    let all: BTreeSet<&str> = listing.split('\0').filter(|f| !f.is_empty()).collect();
    let targets: Vec<String> = all
        .iter()
        .filter_map(|f| f.strip_suffix("Cargo.toml"))
        .filter(|d| d.is_empty() || d.ends_with('/'))
        .map(|d| format!("{d}target/"))
        .collect();
    all.iter()
        .filter(|f| !targets.iter().any(|t| f.starts_with(t.as_str())))
        .map(|f| f.to_string())
        .collect()
}

fn in_fixtures(path: &str) -> bool {
    let mut prev = "";
    path.split('/').any(|p| {
        let hit = prev == "tests" && p == "fixtures";
        prev = p;
        hit
    })
}

pub(crate) fn own_files<'a>(
    files: &'a [String],
    root: &'a RootIndex,
    roots: &'a [RootIndex],
) -> impl Iterator<Item = &'a String> {
    let nested: Vec<&str> = roots
        .iter()
        .filter(|r| r.dir != root.dir && under(&r.dir, &root.dir))
        .map(|r| r.dir.as_str())
        .collect();
    rust_files_under(files, &root.dir)
        .filter(move |f| !in_fixtures(f) && !nested.iter().any(|d| under(f, d)))
}

pub(crate) fn rust_files_under<'a>(
    files: &'a [String],
    dir: &'a str,
) -> impl Iterator<Item = &'a String> {
    files
        .iter()
        .filter(move |f| f.ends_with(".rs") && under(f, dir))
}

pub fn discover(git_root: &Path) -> Result<Vec<RootIndex>, GraphError> {
    let mut workspaces = Vec::new();
    let mut packages = Vec::new();
    for file in git_files(git_root) {
        let Some(dir) = file
            .strip_suffix("Cargo.toml")
            .filter(|d| d.is_empty() || d.ends_with('/'))
        else {
            continue;
        };
        if in_fixtures(dir) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(git_root.join(&file)) else {
            continue;
        };
        let dir = dir.trim_end_matches('/').to_string();
        if has_table(&text, "package") {
            packages.push(dir.clone());
        }
        if has_table(&text, "workspace") {
            workspaces.push(dir);
        }
    }
    let mut roots = Vec::new();
    let mut claimed: BTreeSet<String> = workspaces.iter().cloned().collect();
    for dir in &workspaces {
        let members = match crates(git_root, dir) {
            Ok(c) => c.members,
            Err(GraphError::Metadata { .. }) => {
                eprintln!(
                    "[ecc-graph] cargo metadata failed for {}; using package dirs",
                    shown(dir)
                );
                packages
                    .iter()
                    .filter(|p| {
                        under(p, dir)
                            && !workspaces
                                .iter()
                                .any(|w| w != dir && under(w, dir) && under(p, w))
                    })
                    .cloned()
                    .collect()
            }
            Err(e) => return Err(e),
        };
        claimed.extend(members.iter().cloned());
        roots.push(root_index(dir.clone(), members));
    }
    for dir in packages {
        if !claimed.contains(&dir) {
            roots.push(root_index(dir.clone(), vec![dir]));
        }
    }
    if roots.is_empty() {
        return Err(GraphError::NoRoots {
            git_root: git_root.to_path_buf(),
        });
    }
    roots.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(roots)
}

fn scip_path(name: &str) -> PathBuf {
    PathBuf::from(INDEX_DIR).join(format!("{name}.scip"))
}

pub(crate) fn shown(dir: &str) -> String {
    if dir.is_empty() { "." } else { dir }.to_string()
}

fn has_table(text: &str, table: &str) -> bool {
    text.lines().map(str::trim).any(|l| {
        l.strip_prefix('[')
            .and_then(|l| l.strip_prefix(table))
            .is_some_and(|rest| rest.starts_with(']') || rest.starts_with('.'))
    })
}

fn root_name(dir: &str) -> String {
    if dir.is_empty() {
        "root".to_string()
    } else if dir == "root" || dir.split('/').any(|p| p.contains('-')) {
        format!(
            "{}--{}",
            dir.replace('/', "-"),
            &sha256_hex(dir.as_bytes())[..8]
        )
    } else {
        dir.replace('/', "-")
    }
}

pub(crate) fn root_index(dir: String, members: Vec<String>) -> RootIndex {
    let name = root_name(&dir);
    RootIndex {
        scip: scip_path(&name),
        name,
        dir,
        members,
    }
}

pub(crate) struct Crates {
    pub members: Vec<String>,
    pub path_deps: Vec<String>,
}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_members: Vec<String>,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    path: Option<PathBuf>,
}

pub(crate) struct Pkg {
    pub name: String,
    pub dir: String,
    pub deps: Vec<String>,
}

fn metadata(git_root: &Path, dir: &str) -> Result<(Metadata, PathBuf), GraphError> {
    let fail = |message: String| GraphError::Metadata {
        dir: dir.to_string(),
        message,
    };
    let out = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(git_root.join(dir))
        .output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(fail(stderr.trim().lines().last().unwrap_or("").to_string()));
    }
    let meta: Metadata = serde_json::from_slice(&out.stdout).map_err(|e| fail(e.to_string()))?;
    Ok((meta, git_root.canonicalize()?))
}

pub(crate) fn rel(base: &Path, p: &Path) -> Option<String> {
    p.strip_prefix(base)
        .ok()
        .map(|p| normalize("", &p.to_string_lossy()))
}

pub(crate) fn packages(git_root: &Path, dir: &str) -> Result<Vec<Pkg>, GraphError> {
    let (meta, base) = metadata(git_root, dir)?;
    Ok(meta
        .packages
        .iter()
        .filter(|p| meta.workspace_members.contains(&p.id))
        .filter_map(|p| {
            Some(Pkg {
                name: p.name.clone(),
                dir: p.manifest_path.parent().and_then(|d| rel(&base, d))?,
                deps: p
                    .dependencies
                    .iter()
                    .filter_map(|d| d.path.as_deref().and_then(|d| rel(&base, d)))
                    .collect(),
            })
        })
        .collect())
}

pub(crate) fn crates(git_root: &Path, dir: &str) -> Result<Crates, GraphError> {
    let mut members = BTreeSet::new();
    let mut path_deps = BTreeSet::new();
    for p in packages(git_root, dir)? {
        members.insert(p.dir);
        path_deps.extend(p.deps.into_iter().filter(|d| !under(d, dir)));
    }
    Ok(Crates {
        members: members.into_iter().collect(),
        path_deps: path_deps.into_iter().collect(),
    })
}
