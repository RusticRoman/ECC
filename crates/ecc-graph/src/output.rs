use crate::query::{Deps, Hit};

pub fn render(hits: &[Hit], status: &[String], json: bool) -> String {
    let mut sorted: Vec<&Hit> = hits.iter().collect();
    sorted.sort_by(|a, b| (&a.group, &a.path, a.line).cmp(&(&b.group, &b.path, b.line)));
    if json {
        let v = serde_json::json!({ "status": status, "hits": sorted });
        return format!("{v}\n");
    }
    let mut out = String::new();
    for line in status {
        out.push_str(line);
        out.push('\n');
    }
    let mut group = None;
    for h in sorted {
        if h.group.is_some() && h.group.as_ref() != group {
            out.push_str(&format!("{}:\n", h.group.as_deref().unwrap_or_default()));
        }
        group = h.group.as_ref();
        let via = match &h.via {
            Some(v) if h.via != h.group => format!("  ({v})"),
            _ => String::new(),
        };
        let test = if h.is_test { "  [test]" } else { "" };
        out.push_str(&format!(
            "{}:{}  {}{via}{test}\n",
            h.path, h.line, h.enclosing
        ));
    }
    out
}

pub fn render_unused(hits: &[Hit], status: &[String], json: bool) -> String {
    if json {
        return render(hits, status, true);
    }
    let mut out: String = status.iter().map(|l| format!("{l}\n")).collect();
    out.push_str("candidates (check before deleting):\n");
    for h in hits {
        let mark = if h.group.is_some() {
            "  [tests only]"
        } else {
            ""
        };
        out.push_str(&format!("{}:{}  {}{mark}\n", h.path, h.line, h.enclosing));
    }
    out
}

fn cycle_crate(line: &str) -> &str {
    line.trim_start_matches("cycle: ")
        .split(' ')
        .next()
        .unwrap_or_default()
}

pub fn render_deps(d: &Deps, status: &[String], json: bool) -> String {
    if json {
        let mut hits: Vec<Hit> = d.needs.iter().chain(&d.used_by).cloned().collect();
        hits.extend(d.cycles.iter().map(|c| Hit {
            path: String::new(),
            line: 0,
            enclosing: c.clone(),
            group: Some(format!("cycle:{}", cycle_crate(c))),
            via: None,
            depth: 1,
            crate_name: String::new(),
            is_test: false,
        }));
        let v = serde_json::json!({ "status": status, "hits": hits });
        return format!("{v}\n");
    }
    let mut out: String = status.iter().map(|l| format!("{l}\n")).collect();
    for (title, hits) in [("needs", &d.needs), ("used by", &d.used_by)] {
        out.push_str(&format!("{title}:\n"));
        let mut group = None;
        for h in hits {
            if h.group != group {
                out.push_str(&format!("  {}:\n", h.crate_name));
                group = h.group.clone();
            }
            let test = if h.is_test { "  [test]" } else { "" };
            out.push_str(&format!(
                "    {}:{}  {}{test}\n",
                h.path, h.line, h.enclosing
            ));
        }
    }
    for c in &d.cycles {
        out.push_str(c);
        out.push('\n');
    }
    out
}
