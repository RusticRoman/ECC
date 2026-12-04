use serde_json::{json, Value};

use crate::cost::RebuildCost;
use crate::query::{Cycle, Deps, Group, Hit};
use crate::reach::Untested;
use crate::testfns::TestsFor;

fn status_block(status: &[String]) -> String {
    status.iter().map(|l| format!("{l}\n")).collect()
}

fn json_doc(status: &[String], hits: &[&Hit], extra: Option<(&str, Value)>) -> String {
    let mut v = json!({ "status": status, "hits": hits });
    if let Some((key, value)) = extra {
        v[key] = value;
    }
    format!("{v}\n")
}

fn hit_line(h: &Hit) -> String {
    format!(
        "{}:{}  {}",
        h.path,
        h.line,
        h.enclosing.as_deref().unwrap_or("-")
    )
}

fn test_mark(h: &Hit) -> &'static str {
    if h.is_test {
        "  [test]"
    } else {
        ""
    }
}

fn cycle_line(c: &Cycle) -> String {
    format!(
        "cycle: {} - needs {}, used by {}",
        c.crate_name, c.needs, c.used_by
    )
}

pub fn render(hits: &[Hit], status: &[String], json: bool) -> String {
    let mut sorted: Vec<&Hit> = hits.iter().collect();
    sorted.sort_by(|a, b| (&a.group, &a.path, a.line).cmp(&(&b.group, &b.path, b.line)));
    if json {
        return json_doc(status, &sorted, None);
    }
    let mut out = status_block(status);
    let mut group = None;
    for h in sorted {
        if let Some(g) = h.group.as_ref().filter(|g| Some(*g) != group) {
            out.push_str(&format!("{g}:\n"));
        }
        group = h.group.as_ref();
        let via = match (&h.via, &h.group) {
            (Some(_), Some(Group::Via(_))) | (None, _) => String::new(),
            (Some(v), _) => format!("  ({v})"),
        };
        out.push_str(&format!("{}{via}{}\n", hit_line(h), test_mark(h)));
    }
    out
}

pub fn render_error(status: &[String], error: &str, hits: &[Hit], json: bool) -> String {
    if json {
        let hits: Vec<&Hit> = hits.iter().collect();
        return json_doc(status, &hits, Some(("error", json!(error))));
    }
    let mut out = status_block(status);
    out.push_str(error);
    out.push('\n');
    for h in hits {
        out.push_str(&hit_line(h));
        out.push('\n');
    }
    out
}

pub fn render_unused(hits: &[Hit], status: &[String], json: bool) -> String {
    if json {
        return render(hits, status, true);
    }
    let mut out = status_block(status);
    out.push_str("candidates (check before deleting):\n");
    for h in hits {
        let mark = if h.group == Some(Group::TestsOnly) {
            "  [tests only]"
        } else {
            ""
        };
        out.push_str(&format!("{}{mark}\n", hit_line(h)));
    }
    out
}

pub fn render_deps(d: &Deps, status: &[String], json: bool) -> String {
    if json {
        let hits: Vec<&Hit> = d.needs.iter().chain(&d.used_by).collect();
        return json_doc(status, &hits, Some(("cycles", json!(d.cycles))));
    }
    let mut out = status_block(status);
    for (title, hits) in [("needs", &d.needs), ("used by", &d.used_by)] {
        out.push_str(&format!("{title}:\n"));
        let mut group = None;
        for h in hits {
            if h.group != group {
                out.push_str(&format!("  {}:\n", h.crate_name.as_deref().unwrap_or("-")));
                group = h.group.clone();
            }
            out.push_str(&format!("    {}{}\n", hit_line(h), test_mark(h)));
        }
    }
    for c in &d.cycles {
        out.push_str(&cycle_line(c));
        out.push('\n');
    }
    out
}

pub fn render_tests_for(
    t: &TestsFor,
    nextest: Option<&[String]>,
    status: &[String],
    json: bool,
) -> String {
    let mut tests: Vec<_> = t.tests.iter().collect();
    tests.sort_by(|a, b| {
        (&a.package, &a.hit.path, a.hit.line).cmp(&(&b.package, &b.hit.path, b.hit.line))
    });
    if json {
        let hits: Vec<&Hit> = tests.iter().map(|t| &t.hit).collect();
        return json_doc(status, &hits, nextest.map(|n| ("nextest", json!(n))));
    }
    let mut out = status_block(status);
    if let Some(lines) = nextest {
        out.push_str(&status_block(lines));
        return out;
    }
    let mut package = None;
    for t in tests {
        if package != Some(&t.package) {
            out.push_str(&format!("{}:\n", t.package));
            package = Some(&t.package);
        }
        out.push_str(&format!("{}\n", hit_line(&t.hit)));
    }
    out
}

pub fn render_reaches(hits: &[Hit], status: &[String], json: bool) -> String {
    if json {
        let hits: Vec<&Hit> = hits.iter().collect();
        return json_doc(status, &hits, None);
    }
    let mut out = status_block(status);
    for h in hits {
        let via = h.via.as_ref().map_or(String::new(), |v| format!("  ({v})"));
        out.push_str(&format!("{}{via}{}\n", hit_line(h), test_mark(h)));
    }
    out
}

pub fn render_untested(u: &Untested, status: &[String], json: bool) -> String {
    let mut status = status.to_vec();
    status.push(format!(
        "[ecc-graph] {} of {} functions reached by tests",
        u.reached, u.total
    ));
    status.extend(u.unreadable.iter().cloned());
    if json {
        return render(&u.hits, &status, true);
    }
    let mut out = status_block(&status);
    out.push_str("not reached by any test:\n");
    for h in &u.hits {
        out.push_str(&hit_line(h));
        out.push('\n');
    }
    out
}

fn secs(s: Option<f64>) -> String {
    s.map_or("-".to_string(), |s| format!("{s:.1}"))
}

pub fn render_rebuild_cost(c: &RebuildCost, status: &[String], json: bool) -> String {
    let mut status = status.to_vec();
    if c.total_seconds.is_none() {
        status.push("[ecc-graph] no timings: run ecc-graph health --only compile".to_string());
    }
    if json {
        let v = json!({
            "status": status,
            "hits": [],
            "crates": c.crates,
            "total_seconds": c.total_seconds,
        });
        return format!("{v}\n");
    }
    let mut out = status_block(&status);
    out.push_str(&format!(
        "rebuilds: {} crates, {} s\n",
        c.crates.len(),
        secs(c.total_seconds)
    ));
    for k in &c.crates {
        out.push_str(&format!(
            "{}  {}  {}\n",
            k.name,
            secs(k.seconds),
            k.relation.label()
        ));
    }
    out
}
