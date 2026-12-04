use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::manifest::INDEX_DIR;
use crate::model::{owner_of, under, Graph, GraphError, RootIndex};
use crate::roots::{packages, Pkg};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Owner,
    Uses,
    DependsOnly,
}

impl Relation {
    pub fn label(self) -> &'static str {
        match self {
            Relation::Owner => "owner",
            Relation::Uses => "uses this file",
            Relation::DependsOnly => "depends only",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CrateCost {
    pub name: String,
    pub seconds: Option<f64>,
    pub relation: Relation,
}

#[derive(Debug, Clone, Serialize)]
pub struct RebuildCost {
    pub crates: Vec<CrateCost>,
    pub total_seconds: Option<f64>,
}

fn pkg_of<'a>(path: &str, pkgs: &'a [Pkg]) -> Option<&'a Pkg> {
    pkgs.iter()
        .filter(|p| under(path, &p.dir))
        .max_by_key(|p| p.dir.len())
}

fn timings(git_root: &Path, root: &RootIndex) -> BTreeMap<String, f64> {
    let path = git_root
        .join(INDEX_DIR)
        .join("health")
        .join(&root.name)
        .join("health.json");
    let Some(v) = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for u in v["compile"]["units"].as_array().into_iter().flatten() {
        if let (Some(name), Some(s)) = (u["name"].as_str(), u["seconds"].as_f64()) {
            *out.entry(name.to_string()).or_insert(0.0) += s;
        }
    }
    out
}

pub fn rebuild_cost(
    g: &Graph,
    git_root: &Path,
    roots: &[RootIndex],
    file: &str,
) -> Result<Option<RebuildCost>, GraphError> {
    let mut pkgs: Vec<Pkg> = Vec::new();
    for r in roots {
        for p in packages(git_root, &r.dir)? {
            if !pkgs.iter().any(|q| q.dir == p.dir) {
                pkgs.push(p);
            }
        }
    }
    let Some(owner) = pkg_of(file, &pkgs) else {
        return Ok(None);
    };
    let mut rebuilt: BTreeSet<&str> = BTreeSet::from([owner.dir.as_str()]);
    loop {
        let more: Vec<&str> = pkgs
            .iter()
            .filter(|p| !rebuilt.contains(p.dir.as_str()))
            .filter(|p| p.deps.iter().any(|d| rebuilt.contains(d.as_str())))
            .map(|p| p.dir.as_str())
            .collect();
        if more.is_empty() {
            break;
        }
        rebuilt.extend(more);
    }
    let users: BTreeSet<&str> = g
        .defs()
        .filter(|d| d.loc.path == file)
        .flat_map(|d| g.refs_to(&d.symbol))
        .filter(|r| !r.import)
        .filter_map(|r| pkg_of(&r.loc.path, &pkgs))
        .map(|p| p.dir.as_str())
        .collect();
    let mut cache: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let mut crates: Vec<CrateCost> = pkgs
        .iter()
        .filter(|p| rebuilt.contains(p.dir.as_str()))
        .map(|p| {
            let seconds = owner_of(&p.dir, roots).and_then(|r| {
                cache
                    .entry(r.name.clone())
                    .or_insert_with(|| timings(git_root, r))
                    .get(&p.name)
                    .copied()
            });
            let relation = if p.dir == owner.dir {
                Relation::Owner
            } else if users.contains(p.dir.as_str()) {
                Relation::Uses
            } else {
                Relation::DependsOnly
            };
            CrateCost {
                name: p.name.clone(),
                seconds,
                relation,
            }
        })
        .collect();
    crates.sort_by(|a, b| {
        b.seconds
            .unwrap_or(-1.0)
            .total_cmp(&a.seconds.unwrap_or(-1.0))
            .then_with(|| a.name.cmp(&b.name))
    });
    let total_seconds = crates
        .iter()
        .any(|c| c.seconds.is_some())
        .then(|| crates.iter().filter_map(|c| c.seconds).sum());
    Ok(Some(RebuildCost {
        crates,
        total_seconds,
    }))
}
