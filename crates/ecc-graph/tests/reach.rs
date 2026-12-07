use ecc_graph::{
    effects, reaches, rebuild_cost, render_rebuild_cost, render_untested, sources, target,
    untested, Graph, Hit, RebuildCost, Relation, Untested,
};

mod common;
use common::{
    copy_dir, fixtures, indexed, line_of, load, one, run, solo_root, stdout, tmp, ws_root,
};

const BETA: &str = "ws/beta/src/lib.rs";

fn path(g: &Graph, from: &str, to: &str) -> Option<Vec<Hit>> {
    let t = target(g, to).unwrap_or_else(|| panic!("{to} matches nothing"));
    reaches(g, &[one(g, from)], &t)
}

fn sites(hits: &[Hit]) -> Vec<(&str, u32)> {
    hits.iter().map(|h| (h.path.as_str(), h.line)).collect()
}

/// reaches follows a trait method call to its impl and marks that hit via impl.
#[test]
fn path_through_trait_method_to_impl() {
    let g = load();
    let hits = path(&g, "alpha::dyn_total", "alpha::B::cost").expect("a path");
    let call = line_of("ws/alpha/src/lib.rs", "pub fn dyn_total") + 1;
    assert_eq!(sites(&hits), vec![("ws/alpha/src/lib.rs", call)]);
    assert_eq!(hits.last().unwrap().via.as_deref(), Some("impl"));
}

/// reaches finds std::thread::sleep two calls away, one hit per call site in order.
#[test]
fn path_to_external_sleep() {
    let g = load();
    let hits = path(&g, "beta::waits", "std::thread::sleep").expect("a path");
    assert_eq!(
        sites(&hits),
        vec![
            (BETA, line_of(BETA, "    naps();")),
            (BETA, line_of(BETA, "std::thread::sleep(")),
        ]
    );
}

/// reaches finds Option::unwrap called directly.
#[test]
fn path_to_option_unwrap() {
    let g = load();
    let hits = path(&g, "beta::opens", "Option::unwrap").expect("a path");
    assert_eq!(sites(&hits), vec![(BETA, line_of(BETA, "x.unwrap()"))]);
}

/// reaches gives no path when the target is not called.
#[test]
fn no_path() {
    let g = load();
    assert!(path(&g, "beta::never_called", "std::thread::sleep").is_none());
}

/// a cycle in the call graph ends the search with no path.
#[test]
fn cycle_ends() {
    let g = load();
    assert!(path(&g, "beta::ping", "std::thread::sleep").is_none());
}

/// a to that matches nothing exits 2 with no symbol matches.
#[test]
fn unknown_target_exits_two() {
    let root = indexed("ecc-graph-reach", "unknown_target");
    let out = run(&root, &["reaches", "beta::waits", "no::such"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stdout(&out)
        .lines()
        .any(|l| l == "[ecc-graph] no symbol matches no::such"));
}

/// a module path as source covers every function in it.
#[test]
fn module_as_source() {
    let g = load();
    let names: Vec<&str> = sources(&g, "beta::tally")
        .iter()
        .map(|d| d.display.as_str())
        .collect();
    assert!(names.contains(&"beta::tally::sum"), "{names:?}");
}

fn untested_in(g: &Graph, all: bool) -> Untested {
    untested(g, Some("beta"), all, &fixtures().join("mini")).expect("beta matches")
}

fn listed(u: &Untested) -> Vec<&str> {
    u.hits
        .iter()
        .filter_map(|h| h.enclosing.as_deref())
        .collect()
}

/// untested lists a pub fn that nothing calls.
#[test]
fn untested_lists_uncalled_pub_fn() {
    let g = load();
    assert!(listed(&untested_in(&g, false)).contains(&"beta::never_called"));
}

/// untested omits a fn a test reaches through two calls.
#[test]
fn untested_omits_fn_reached_through_two_calls() {
    let g = load();
    let u = untested_in(&g, false);
    let names = listed(&u);
    assert!(!names.contains(&"beta::two_deep"), "{names:?}");
    assert!(!names.contains(&"beta::only_tested"), "{names:?}");
}

/// untested lists private fns only with --all.
#[test]
fn untested_all_adds_private() {
    let g = load();
    assert!(!listed(&untested_in(&g, false)).contains(&"beta::never_called_private"));
    assert!(listed(&untested_in(&g, true)).contains(&"beta::never_called_private"));
}

/// the count line reads reached of total, and total minus reached is the hit count.
#[test]
fn untested_count_line() {
    let g = load();
    let u = untested_in(&g, false);
    assert_eq!(u.total - u.reached, u.hits.len());
    let line = format!(
        "[ecc-graph] {} of {} functions reached by tests",
        u.reached, u.total
    );
    assert!(render_untested(&u, &[], false).lines().any(|l| l == line));
}

/// untested with a crate that matches nothing gives None.
#[test]
fn untested_unknown_crate() {
    let g = load();
    assert!(untested(&g, Some("no-such"), false, &fixtures().join("mini")).is_none());
}

const ALPHA: &str = "ws/alpha/src/lib.rs";

fn cost_in(root: &std::path::Path, file: &str) -> Option<RebuildCost> {
    rebuild_cost(&load(), root, &[ws_root(), solo_root()], file).expect("cargo metadata")
}

fn relation(c: &RebuildCost, name: &str) -> Option<Relation> {
    c.crates.iter().find(|k| k.name == name).map(|k| k.relation)
}

/// rebuild-cost names the owner and every package that reaches it by path dependencies.
#[test]
fn rebuild_cost_names_owner_and_dependents() {
    let c = cost_in(&fixtures().join("mini"), ALPHA).expect("alpha owns the file");
    let mut names: Vec<&str> = c.crates.iter().map(|k| k.name.as_str()).collect();
    names.sort();
    assert_eq!(names, vec!["alpha", "beta", "gamma-tools", "solo"]);
    assert_eq!(relation(&c, "alpha"), Some(Relation::Owner));
    assert_eq!(relation(&c, "solo"), Some(Relation::Uses));
}

/// without timings the total is dash seconds and the no timings status line is shown.
#[test]
fn rebuild_cost_without_timings() {
    let c = cost_in(&fixtures().join("mini"), ALPHA).expect("alpha owns the file");
    assert!(c.total_seconds.is_none());
    let text = render_rebuild_cost(&c, &[], false);
    let first = text
        .lines()
        .find(|l| l.starts_with("rebuilds: "))
        .expect("rebuilds line");
    assert!(first.ends_with("- s"), "{first}");
    assert!(text
        .lines()
        .any(|l| l == "[ecc-graph] no timings: run ecc-graph health --only compile"));
}

/// timings from the last health run give per-crate seconds and a total.
#[test]
fn rebuild_cost_with_timings() {
    let root = tmp("ecc-graph-reach", "rebuild_cost_with_timings");
    copy_dir(&fixtures().join("mini"), &root);
    let dir = root.join(".ecc-graph/health/ws");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("health.json"),
        r#"{"compile":{"units":[{"name":"alpha","version":"0.1.0","target":"","seconds":2.5}]}}"#,
    )
    .unwrap();
    let c = cost_in(&root, ALPHA).expect("alpha owns the file");
    assert!(c.total_seconds.is_some_and(|t| t >= 2.5));
    let text = render_rebuild_cost(&c, &[], false);
    assert!(text.lines().any(|l| l == "alpha  2.5  owner"), "{text}");
}

/// a file no package owns gives None.
#[test]
fn rebuild_cost_unknown_file() {
    assert!(cost_in(&fixtures().join("mini"), "elsewhere/src/lib.rs").is_none());
}

fn effect_rows(g: &Graph, from: &str) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = effects(g, &[one(g, from)])
        .into_iter()
        .map(|h| (h.group.unwrap().to_string(), h.via.unwrap()))
        .collect();
    rows.sort();
    rows
}

/// effects reports a sleep two calls away under time.
#[test]
fn effects_time_through_calls() {
    let g = load();
    assert_eq!(
        effect_rows(&g, "beta::waits"),
        vec![("time".into(), "std::thread::functions::sleep".into())]
    );
}

/// effects reports Option::unwrap and panic! under panic.
#[test]
fn effects_panic() {
    let g = load();
    assert_eq!(
        effect_rows(&g, "beta::opens"),
        vec![("panic".into(), "core::option::Option::unwrap".into())]
    );
    assert_eq!(
        effect_rows(&g, "beta::halts"),
        vec![("panic".into(), "std::macros::panic".into())]
    );
}

/// effects is empty for a function that only does arithmetic.
#[test]
fn effects_none() {
    let g = load();
    assert!(effect_rows(&g, "beta::never_called").is_empty());
}
