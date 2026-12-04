use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::manifest::{hash_file, sha256_hex, Manifest};
use crate::model::{fn_around, fn_at_line, Graph, GraphError};
use crate::roots::{git, run_bytes};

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

    let mut by_file = hunks(&diff);
    for path in untracked.split('\0').filter(|p| !p.is_empty()) {
        let lines =
            std::fs::read_to_string(git_root.join(path)).map_or(0, |text| text.lines().count());
        let lines = u32::try_from(lines).unwrap_or(u32::MAX);
        if lines > 0 {
            by_file.entry(path.to_string()).or_default().push(Hunk {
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
            run_bytes(
                "git",
                git_root,
                &["cat-file", "--filters", &format!("{merge_base}:{path}")],
            )
            .map(|blob| sha256_hex(&blob)),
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
            let (start, count) = if new_side { h.new } else { h.old };
            let hits: Vec<_> = if count == 0 {
                vec![fn_around(&fns, start, start.saturating_add(1))]
            } else {
                (start.max(1)..start.saturating_add(count))
                    .map(|line| fn_at_line(&fns, line))
                    .collect()
            };
            for hit in hits {
                match hit {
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

pub(crate) fn hunks(diff: &str) -> BTreeMap<String, Vec<Hunk>> {
    let mut out: BTreeMap<String, Vec<Hunk>> = BTreeMap::new();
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
                out.entry(path.clone()).or_default().push(Hunk { old, new });
            }
        } else if header {
            if let Some(p) = line
                .strip_prefix("--- a/")
                .or_else(|| line.strip_prefix("+++ b/"))
            {
                path = p.trim_end_matches('\t').to_string();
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
    Some((start, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(diff: &str) -> (String, Hunk) {
        let all: Vec<(String, Hunk)> = hunks(diff)
            .into_iter()
            .flat_map(|(p, hs)| hs.into_iter().map(move |h| (p.clone(), h)))
            .collect();
        assert_eq!(all.len(), 1, "{all:?}");
        all.into_iter().next().expect("one hunk")
    }

    fn file(header: &str) -> String {
        format!("diff --git a/src/x.rs b/src/x.rs\n--- a/src/x.rs\n+++ b/src/x.rs\n{header}\n")
    }

    /// A hunk keeps the start and line count of each side under its file path.
    #[test]
    fn counted_ranges() {
        let (path, h) = one(&file("@@ -10,2 +10,3 @@ fn f() {"));
        assert_eq!((h.old, h.new), ((10, 2), (10, 3)));
        assert_eq!(path, "src/x.rs");
    }

    /// A side with no lines keeps its anchor line and a zero count.
    #[test]
    fn empty_side_is_its_anchor() {
        let (_, h) = one(&file("@@ -5,0 +6,2 @@"));
        assert_eq!((h.old, h.new), ((5, 0), (6, 2)));
    }

    /// A side with no count is one line.
    #[test]
    fn missing_count_is_one_line() {
        let (_, h) = one(&file("@@ -7 +7 @@"));
        assert_eq!((h.old, h.new), ((7, 1), (7, 1)));
    }

    /// A path with a space loses the tab git appends to its header.
    #[test]
    fn path_with_space_drops_tab() {
        let diff = "diff --git a/src/a b.rs b/src/a b.rs\n--- a/src/a b.rs\t\n+++ b/src/a b.rs\t\n@@ -1 +1 @@\n";
        assert_eq!(one(diff).0, "src/a b.rs");
    }
}
