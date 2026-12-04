use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

const UNIT_DATA: &str = "const UNIT_DATA =";

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Unit {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub target: String,
    pub start: f64,
    #[serde(rename = "duration")]
    pub seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dup {
    pub name: String,
    pub versions: Vec<String>,
}

pub fn timings(html: &str) -> Option<Vec<Unit>> {
    let rest = &html[html.find(UNIT_DATA)? + UNIT_DATA.len()..];
    let mut units = serde_json::Deserializer::from_str(rest)
        .into_iter::<Vec<Unit>>()
        .next()?
        .ok()?;
    for u in &mut units {
        u.target = u.target.trim().to_string();
    }
    units.sort_by(|a, b| {
        b.seconds
            .total_cmp(&a.seconds)
            .then_with(|| a.name.cmp(&b.name))
    });
    Some(units)
}

pub fn total_seconds(units: &[Unit]) -> f64 {
    units
        .iter()
        .map(|u| u.start + u.seconds)
        .fold(0.0, f64::max)
}

pub fn dups(text: &str) -> Vec<Dup> {
    let mut seen: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for line in text.lines() {
        let Some(p) = line
            .strip_prefix('0')
            .filter(|p| !p.starts_with(|c: char| c.is_ascii_digit()))
        else {
            continue;
        };
        let mut words = p.split_whitespace();
        if let (Some(name), Some(version)) =
            (words.next(), words.next().and_then(|v| v.strip_prefix('v')))
        {
            seen.entry(name).or_default().insert(version);
        }
    }
    seen.into_iter()
        .filter(|(_, v)| v.len() > 1)
        .map(|(name, versions)| Dup {
            name: name.to_string(),
            versions: versions.into_iter().map(str::to_string).collect(),
        })
        .collect()
}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    manifest_path: String,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    kind: Vec<String>,
}

pub fn test_bins(metadata: &str) -> Vec<(String, usize)> {
    let Ok(meta) = serde_json::from_str::<Metadata>(metadata) else {
        return Vec::new();
    };
    let mut bins: Vec<(String, usize)> = meta
        .packages
        .into_iter()
        .map(|p| {
            let count = p
                .targets
                .iter()
                .filter(|t| t.kind.iter().any(|k| k == "test"))
                .count();
            (p.name, count)
        })
        .filter(|(_, n)| *n > 0)
        .collect();
    bins.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    bins
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lint {
    pub package: String,
    pub lint: String,
    pub count: usize,
}

pub(crate) fn package_dirs(metadata: &str) -> Vec<(String, String)> {
    serde_json::from_str::<Metadata>(metadata)
        .map(|m| {
            m.packages
                .into_iter()
                .filter_map(|p| {
                    let dir = p.manifest_path.strip_suffix("Cargo.toml")?.to_string();
                    Some((p.name, dir))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn lints(lines: &str, metadata: &str) -> Vec<Lint> {
    let names: BTreeMap<String, String> = serde_json::from_str::<Metadata>(metadata)
        .map(|m| m.packages.into_iter().map(|p| (p.id, p.name)).collect())
        .unwrap_or_default();
    let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for line in lines.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if v["reason"] != "compiler-message" {
            continue;
        }
        let Some(code) = v["message"]["code"]["code"]
            .as_str()
            .filter(|c| c.starts_with("clippy::"))
        else {
            continue;
        };
        let id = v["package_id"].as_str().unwrap_or_default();
        let package = names.get(id).cloned().unwrap_or_else(|| id.to_string());
        *counts.entry((package, code.to_string())).or_default() += 1;
    }
    let mut found: Vec<Lint> = counts
        .into_iter()
        .map(|((package, lint), count)| Lint {
            package,
            lint,
            count,
        })
        .collect();
    found.sort_by(|a, b| {
        a.package
            .cmp(&b.package)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.lint.cmp(&b.lint))
    });
    found
}

pub fn audit(json: &str) -> Option<(usize, Vec<String>)> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let vulns = v.get("vulnerabilities")?;
    let count = usize::try_from(vulns.get("count")?.as_u64()?).ok()?;
    let ids = vulns["list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["advisory"]["id"].as_str().map(str::to_string))
        .collect();
    Some((count, ids))
}

pub fn unsafe_lines(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let code = line.find("//").map_or(*line, |i| &line[..i]);
            code.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|w| w == "unsafe")
        })
        .count()
}

pub const PACKAGE_MARK: &str = "== ";

pub(crate) fn packages_with(metadata: &str, kind: &str) -> Vec<String> {
    serde_json::from_str::<Metadata>(metadata)
        .map(|m| {
            m.packages
                .into_iter()
                .filter(|p| p.targets.iter().any(|t| t.kind.iter().any(|k| k == kind)))
                .map(|p| p.name)
                .collect()
        })
        .unwrap_or_default()
}

pub fn per_package(text: &str) -> Vec<(String, Vec<String>)> {
    let mut found: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix(PACKAGE_MARK) {
            found.push((name.trim().to_string(), Vec::new()));
        } else if let Some((_, lines)) = found.last_mut() {
            lines.push(line.to_string());
        }
    }
    found
}

pub fn bloat(json: &str) -> Option<Vec<(String, u64)>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    v.get("crates")?
        .as_array()?
        .iter()
        .map(|c| Some((c["name"].as_str()?.to_string(), c["size"].as_u64()?)))
        .collect()
}
