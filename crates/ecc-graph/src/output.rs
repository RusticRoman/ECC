use serde_json::{json, Value};

use crate::query::{Cycle, Deps, Group, Hit};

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
