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
