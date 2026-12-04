use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::model::{owner_of, Def, Graph, RootIndex};
use crate::query::{def_hit, strip_comment, Hit, Sources, Walk};

const COLLAPSE_OVER: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestKind {
    Plain,
    Cases,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestFn {
    pub hit: Hit,
    pub package: String,
    pub name: String,
    pub kind: TestKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestsFor {
    pub tests: Vec<TestFn>,
    pub unreached: Vec<String>,
    pub unreadable: Vec<String>,
}

pub(crate) fn test_kind(src: &mut Sources, d: &Def) -> Option<TestKind> {
    let mut kind = None;
    for n in (1..d.loc.line).rev() {
        let Some(line) = src.line(&d.loc.path, n) else {
            break;
        };
        let Some(attr) = line.strip_prefix("#[") else {
            if strip_comment(line).trim_end().ends_with([';', '{', '}']) {
                break;
            }
            continue;
        };
        let path = attr
            .split(|c: char| c == '(' || c == ']' || c.is_whitespace())
            .next()
            .unwrap_or_default();
        match path.rsplit("::").next() {
            Some("rstest" | "test_case") => kind = Some(TestKind::Cases),
            Some("test") => kind = kind.or(Some(TestKind::Plain)),
            _ => {}
        }
    }
    kind
}

pub fn tests_for(g: &Graph, targets: &[&Def], root: &Path) -> TestsFor {
    let mut src = Sources::new(root);
    let mut found: BTreeMap<(String, u32), TestFn> = BTreeMap::new();
    let mut unreached = Vec::new();
    for target in targets {
        let walk = Walk::reach(g, target, u32::MAX, true, |_| None);
        let mut reached = false;
        for d in walk.seen.iter().filter_map(|s| g.def(s)) {
            if !d.is_fn() {
                continue;
            }
            src.def_files.insert(d.loc.path.clone());
            let Some(kind) = test_kind(&mut src, d) else {
                continue;
            };
            reached = true;
            found
                .entry((d.loc.path.clone(), d.loc.line))
                .or_insert_with(|| TestFn {
                    hit: def_hit(d),
                    package: d.crate_name.clone(),
                    name: d
                        .display
                        .split_once("::")
                        .map_or(d.display.as_str(), |(_, rest)| rest)
                        .to_string(),
                    kind,
                });
        }
        if !reached {
            unreached.push(target.display.clone());
        }
    }
    TestsFor {
        tests: found.into_values().collect(),
        unreached,
        unreadable: src.unreadable(),
    }
}

fn package_expr(package: &str, tests: &[&TestFn]) -> String {
    if tests.len() > COLLAPSE_OVER {
        return format!("package(={package})");
    }
    let names: Vec<String> = tests
        .iter()
        .map(|t| {
            if t.kind == TestKind::Cases {
                format!("test(/^{}::/)", t.name)
            } else {
                format!("test(={})", t.name)
            }
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    format!("(package(={package}) & ({}))", names.join(" | "))
}

pub fn nextest_lines(tests: &[TestFn], roots: &[RootIndex]) -> Vec<String> {
    let mut by_root: Vec<BTreeMap<&str, Vec<&TestFn>>> = vec![BTreeMap::new(); roots.len()];
    for t in tests {
        if let Some(i) =
            owner_of(&t.hit.path, roots).and_then(|r| roots.iter().position(|x| std::ptr::eq(x, r)))
        {
            by_root[i].entry(t.package.as_str()).or_default().push(t);
        }
    }
    roots
        .iter()
        .zip(by_root)
        .filter(|(_, packages)| !packages.is_empty())
        .map(|(root, packages)| {
            let manifest = if root.dir.is_empty() {
                "Cargo.toml".to_string()
            } else {
                format!("{}/Cargo.toml", root.dir)
            };
            let expr: Vec<String> = packages
                .iter()
                .map(|(package, tests)| package_expr(package, tests))
                .collect();
            format!(
                "cargo nextest run --manifest-path {manifest} -E '{}'",
                expr.join(" | ")
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::{resolve, Resolved};

    fn fixture_root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    fn fixture_graph() -> Graph {
        let fx = fixture_root();
        let root = |name: &str, members: &[&str]| RootIndex {
            name: name.into(),
            dir: name.into(),
            scip: fx.join(format!("mini-{name}.scip")),
            members: members.iter().map(|m| m.to_string()).collect(),
        };
        Graph::load(
            &fx.join("mini"),
            &[
                root("ws", &["ws/alpha", "ws/beta", "ws/gamma-tools"]),
                root("solo", &["solo"]),
            ],
        )
        .expect("fixtures load")
    }

    fn one<'a>(g: &'a Graph, input: &str) -> &'a Def {
        match resolve(g, input) {
            Resolved::One(d) => d,
            _ => panic!("{input} does not resolve to one definition"),
        }
    }

    fn written_kind(attrs: &[&str]) -> Option<TestKind> {
        let root = Path::new("synthetic");
        let mut src = Sources::new(root);
        let mut lines: Vec<String> = attrs.iter().map(|a| a.to_string()).collect();
        lines.push("fn case() {}".to_string());
        let line = u32::try_from(lines.len()).expect("few lines");
        src.files.insert("src/t.rs".to_string(), Some(lines));
        let d = Def {
            symbol: "case().".to_string(),
            name: "case".to_string(),
            display: "p::case".to_string(),
            crate_name: "p".to_string(),
            kind: crate::model::Kind::Function,
            loc: crate::model::Loc {
                path: "src/t.rs".to_string(),
                line,
            },
            body: Some((line, line)),
            is_test: false,
        };
        test_kind(&mut src, &d)
    }

    /// A test function is one whose attribute lines name `test`, `rstest` or `test_case` as last path segment.
    #[test]
    fn test_kind_reads_attributes() {
        let g = fixture_graph();
        let fx = fixture_root().join("mini");
        let mut src = Sources::new(&fx);
        assert_eq!(
            test_kind(&mut src, one(&g, "alpha::tests::total_of_a")),
            Some(TestKind::Plain)
        );
        assert_eq!(test_kind(&mut src, one(&g, "alpha::total")), None);
        assert_eq!(written_kind(&["#[tokio::test]"]), Some(TestKind::Plain));
        assert_eq!(written_kind(&["#[rstest]"]), Some(TestKind::Cases));
        assert_eq!(written_kind(&["#[test_case(1)]"]), Some(TestKind::Cases));
        assert_eq!(written_kind(&["#[inline]"]), None);
        assert_eq!(
            written_kind(&["#[test]", "", "/// doc", "#[ignore]"]),
            Some(TestKind::Plain)
        );
        assert_eq!(
            written_kind(&[
                "fn before() {}",
                "#[tokio::test(",
                "    flavor = \"multi_thread\",",
                ")]"
            ]),
            Some(TestKind::Plain)
        );
        assert_eq!(
            written_kind(&["#[rstest]", "#[case(", "    1,", "    2", ")]"]),
            Some(TestKind::Cases)
        );
        assert_eq!(
            written_kind(&[
                "#[cfg_attr(",
                "    feature = \"x\",",
                "    ignore",
                ")]",
                "#[test]"
            ]),
            Some(TestKind::Plain)
        );
        assert_eq!(
            written_kind(&["#[test]", "fn before() {}", "#[inline]"]),
            None
        );
    }
}
