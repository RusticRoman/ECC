use crate::query::Hit;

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
