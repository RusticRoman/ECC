use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::manifest::{hash_file, sha256_hex, Manifest};
use crate::model::{fn_at_line, Graph, GraphError};
use crate::roots::git;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changed {
    pub defs: Vec<String>,
    pub files: usize,
    pub unmapped: Vec<String>,
    pub outside: usize,
    pub outside_files: Vec<String>,
    pub base: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hunk {
    pub path: String,
    pub old: (u32, u32),
    pub new: (u32, u32),
}

pub fn changed(
    g: &Graph,
    git_root: &Path,
    manifest: &Manifest,
    base: Option<&str>,
) -> Result<Changed, GraphError> {
    let rev = base.unwrap_or("HEAD");
    let git_err = |message: String| GraphError::Git { message };
    let commit = git(
        git_root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .ok_or_else(|| git_err(format!("unknown revision {rev}")))?;
    let merge_base = git(git_root, &["merge-base", commit.trim(), "HEAD"])
        .ok_or_else(|| git_err(format!("no merge base of {rev} and HEAD")))?;
    let merge_base = merge_base.trim();
    let short = git(git_root, &["rev-parse", "--short", merge_base])
        .ok_or_else(|| git_err(format!("cannot name commit {merge_base}")))?;
    let diff = git(
        git_root,
        &[
            "-c",
            "core.quotePath=false",
            "diff",
            "-U0",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            merge_base,
            "--",
            "*.rs",
        ],
    )
    .ok_or_else(|| git_err(format!("diff against {merge_base} failed")))?;
    let untracked = git(
        git_root,
        &[
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
            "--",
            "*.rs",
        ],
    )
    .ok_or_else(|| git_err("cannot list untracked files".to_string()))?;

    let mut by_file: BTreeMap<String, Vec<Hunk>> = BTreeMap::new();
    for h in hunks(&diff) {
        by_file.entry(h.path.clone()).or_default().push(h);
    }
    for path in untracked.split('\0').filter(|p| !p.is_empty()) {
        let lines =
            std::fs::read_to_string(git_root.join(path)).map_or(0, |text| text.lines().count());
        let lines = u32::try_from(lines).unwrap_or(u32::MAX);
        if lines > 0 {
            by_file.entry(path.to_string()).or_default().push(Hunk {
                path: path.to_string(),
                old: (0, 0),
                new: (1, lines),
            });
        }
    }

    let mut defs = BTreeSet::new();
    let mut unmapped = Vec::new();
    let mut outside = 0;
    let mut outside_files = BTreeSet::new();
    for (path, file_hunks) in &by_file {
        let work = git_root.join(path);
        let fns = g.fns_in(path);
        if !work.exists() {
            defs.extend(fns.iter().map(|d| d.symbol.clone()));
            continue;
        }
        let listed: Vec<&String> = manifest
            .roots
            .values()
            .filter_map(|e| e.files.get(path))
            .collect();
        let matches = |hash: Option<String>| hash.is_some_and(|h| listed.contains(&&h));
        let new_side = if listed.is_empty() {
            None
        } else if matches(hash_file(&work)) {
            Some(true)
        } else if matches(
            git(
                git_root,
                &["cat-file", "blob", &format!("{merge_base}:{path}")],
            )
            .map(|blob| sha256_hex(blob.as_bytes())),
        ) {
            Some(false)
        } else {
            None
        };
        let Some(new_side) = new_side else {
            unmapped.push(path.clone());
            continue;
        };
        for h in file_hunks {
            let (start, end) = if new_side { h.new } else { h.old };
            for line in start.max(1)..=end {
                match fn_at_line(&fns, line) {
                    Some(d) => {
                        defs.insert(d.symbol.clone());
                    }
                    None => {
                        outside += 1;
                        outside_files.insert(path.clone());
                    }
                }
            }
        }
    }
    let files = defs
        .iter()
        .filter_map(|s| g.def(s))
        .map(|d| d.loc.path.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    Ok(Changed {
        defs: defs.into_iter().collect(),
        files,
        unmapped,
        outside,
        outside_files: outside_files.into_iter().collect(),
        base: short.trim().to_string(),
    })
}

pub fn status_lines(c: &Changed) -> Vec<String> {
    let mut lines = vec![format!(
        "[ecc-graph] changed: {} defs in {} files against {}",
        c.defs.len(),
        c.files,
        c.base
    )];
    lines.extend(
        c.unmapped
            .iter()
            .map(|p| format!("[ecc-graph] unmapped: {p}")),
    );
    if c.outside > 0 {
        lines.push(format!(
            "[ecc-graph] {} changed lines outside any function (types, consts, impl headers, macros): {}",
            c.outside,
            c.outside_files.join(", ")
        ));
    }
    lines
}

pub(crate) fn hunks(diff: &str) -> Vec<Hunk> {
    let mut out = Vec::new();
    let mut path = String::new();
    let mut header = true;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            header = true;
        } else if let Some(spec) = line.strip_prefix("@@ ") {
            header = false;
            let mut sides = spec.split_whitespace();
            let old = sides.next().and_then(|s| range(s, '-'));
            let new = sides.next().and_then(|s| range(s, '+'));
            if let (Some(old), Some(new)) = (old, new) {
                out.push(Hunk {
                    path: path.clone(),
                    old,
                    new,
                });
            }
        } else if header {
            if let Some(p) = line
                .strip_prefix("--- a/")
                .or_else(|| line.strip_prefix("+++ b/"))
                .or_else(|| line.strip_prefix("rename to "))
            {
                path = p.to_string();
            }
        }
    }
    out
}

fn range(text: &str, sign: char) -> Option<(u32, u32)> {
    let text = text.strip_prefix(sign)?;
    let (start, count) = match text.split_once(',') {
        Some((s, c)) => (s.parse::<u32>().ok()?, c.parse::<u32>().ok()?),
        None => (text.parse::<u32>().ok()?, 1),
    };
    Some((start, start + count.max(1) - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(diff: &str) -> Hunk {
        let mut all = hunks(diff);
        assert_eq!(all.len(), 1, "{all:?}");
        all.remove(0)
    }

    fn file(header: &str) -> String {
        format!("diff --git a/src/x.rs b/src/x.rs\n--- a/src/x.rs\n+++ b/src/x.rs\n{header}\n")
    }

    /// A hunk with counts covers start through start + count - 1 on each side.
    #[test]
    fn counted_ranges() {
        let h = one(&file("@@ -10,2 +10,3 @@ fn f() {"));
        assert_eq!((h.old, h.new), ((10, 11), (10, 12)));
        assert_eq!(h.path, "src/x.rs");
    }

    /// A side with no lines counts as its anchor line.
    #[test]
    fn empty_side_is_its_anchor() {
        let h = one(&file("@@ -5,0 +6,2 @@"));
        assert_eq!((h.old, h.new), ((5, 5), (6, 7)));
    }

    /// A side with no count is one line.
    #[test]
    fn missing_count_is_one_line() {
        let h = one(&file("@@ -7 +7 @@"));
        assert_eq!((h.old, h.new), ((7, 7), (7, 7)));
    }

    /// A rename header files the hunk under the new path.
    #[test]
    fn rename_takes_new_path() {
        let diff = "diff --git a/src/old.rs b/src/new.rs\nsimilarity index 90%\nrename from src/old.rs\nrename to src/new.rs\n--- a/src/old.rs\n+++ b/src/new.rs\n@@ -3 +3 @@\n-a\n+b\n";
        assert_eq!(one(diff).path, "src/new.rs");
    }
}
