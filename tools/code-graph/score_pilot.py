# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Score code-graph pilot runs against the answer key and write pilot-results.csv."""

import argparse
import csv
import json
import os
import re
import statistics
import sys
from pathlib import Path

PILOT = (
    os.environ.get(
        "ECC_PILOT_REPO", str(Path.home() / "source/products/workboard-pilot")
    ).rstrip("/")
    + "/"
)
PREFIXES = (PILOT, "~/source/products/workboard-pilot/")
COLUMNS = [
    "arm",
    "question",
    "run",
    "tool_calls",
    "tokens",
    "input_tokens",
    "output_tokens",
    "cache_write_tokens",
    "cache_read_tokens",
    "graph_calls",
    "wall_s",
    "required_found",
    "required_total",
    "exclude_hits",
    "extra_hits",
    "flags",
]
QUESTIONS = ["Q1", "Q2", "Q3", "Q4", "Q5"]
ARMS = ["graph", "grep"]
PLUGIN_DIRS = {
    "graph": str(Path.home() / ".local/share/ecc-plugin"),
    "grep": str(Path.home() / ".local/share/ecc-plugin-grep"),
}
SITE = re.compile(r"([~./\w-][\w./@+-]*\.rs):(\d+)")
RUN_DIR = re.compile(r"^(Q[1-5])-r(\d+)$")
TOKEN_FIELDS = (
    "input_tokens",
    "output_tokens",
    "cache_creation_input_tokens",
    "cache_read_input_tokens",
)
QUERY_KINDS = {
    "defs",
    "refs",
    "callers",
    "callees",
    "impact",
    "unused",
    "deps",
    "tests-for",
    "diff-impact",
    "reaches",
    "effects",
    "untested",
    "rebuild-cost",
}
GRAPH_CALL = re.compile(
    r"(?<![\w.-])ecc-graph((?:\s+-[\w-]+)*)\s+([a-z][a-z-]*)([^;&|\n]*)"
)
HELP = re.compile(r"(?<!\S)(?:--help|-h)(?!\S)")
ROW_KEY = ("question", "path", "line", "class")
KEY_TEXT = re.compile(r'pilot-key|"class"\s*:\s*"required"')
PATH_TOOLS = {"Read": ("file_path",), "Grep": ("path",), "Glob": ("path", "pattern")}
BASH_PATH = re.compile(
    r"(?<![\w.])(?:(?:\$\{?HOME\}?|~|\.\.)(?:/[^\s'\"|;&<>()$`]*)?(?![\w.])|/[^\s'\"|;&<>()$`]*)"
)
BARE_CD = re.compile(r"(?m)(?:^|[;&|(])\s*cd[ \t]*(?:$|[;&|)])")
HOME_VAR = re.compile(r"^\$\{?HOME\}?")


def warn(msg):
    print(f"warning: {msg}", file=sys.stderr)


def norm(path):
    """Make a reported path relative to the workboard git root."""
    path = path.strip()
    for prefix in PREFIXES:
        if path.startswith(prefix):
            path = path[len(prefix) :]
    while path.startswith("./"):
        path = path[2:]
    return path


def apply_errata(key, errata):
    """Apply add and remove corrections to a copy of the key."""
    rows = list(key)
    for e in errata:
        row = {k: e[k] for k in ROW_KEY}
        if e["op"] == "add":
            rows.append(row)
        elif e["op"] == "remove":
            kept = [r for r in rows if {k: r[k] for k in ROW_KEY} != row]
            if len(kept) == len(rows):
                sys.exit(f"erratum removes no key row: {row}")
            rows = kept
        else:
            sys.exit(f"erratum op must be add or remove: {e}")
    return rows


def score(key, question, sites):
    """Return (required_found, required_total, exclude_hits, extra_hits, missed) for one answer."""
    rows = [r for r in key if r["question"] == question]
    required = {(r["path"], r["line"]) for r in rows if r["class"] == "required"}
    exclude = {(r["path"], r["line"]) for r in rows if r["class"] == "exclude"}
    missed = sorted(required - sites)
    return (
        len(required & sites),
        len(required),
        len(exclude & sites),
        len(sites - required - exclude),
        missed,
    )


def parse_json_objects(text):
    """Parse one JSON object, a JSON array of objects, or one object per line."""
    try:
        data = json.loads(text)
        return data if isinstance(data, list) else [data]
    except ValueError:
        pass
    objs = []
    for line in text.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            objs.append(json.loads(line))
        except ValueError:
            warn(f"skipped non-JSON line: {line[:80]}")
    return objs


def tool_run(path):
    """Read ecc-graph --json output for one question."""
    objs = parse_json_objects(path.read_text())
    sites = set()
    for obj in objs:
        if obj.get("status"):
            warn(f"{path}: status lines {obj['status']}")
        for h in obj.get("hits", []):
            sites.add((norm(h["path"]), int(h["line"])))
    return len(objs), sites


def read_events(path):
    events = []
    for line in path.read_text().splitlines():
        try:
            events.append(json.loads(line))
        except ValueError:
            continue
    return events


def tool_uses(events):
    """Every tool_use block in assistant events, deduplicated by id."""
    seen = {}
    for e in events:
        if e.get("type") != "assistant":
            continue
        for c in e.get("message", {}).get("content") or []:
            if isinstance(c, dict) and c.get("type") == "tool_use":
                seen[c.get("id") or len(seen)] = c
    return list(seen.values())


def text_of(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(text_of(c) for c in content)
    if isinstance(content, dict):
        return text_of(content.get("text") or content.get("content") or "")
    return ""


def outside(path, cwd):
    if not path or path == "/dev/null":
        return False
    full = Path(cwd, Path(HOME_VAR.sub("~", path)).expanduser()).resolve()
    return not full.is_relative_to(Path(cwd).resolve())


def graph_calls(uses):
    """Count ecc-graph query subcommands in Bash tool inputs as kind:n joined with ;."""
    counts = {}
    for u in uses:
        if u.get("name") != "Bash":
            continue
        for _, kind, rest in GRAPH_CALL.findall(
            (u.get("input") or {}).get("command", "")
        ):
            if kind in QUERY_KINDS and not HELP.search(rest):
                counts[kind] = counts.get(kind, 0) + 1
    return ";".join(f"{k}:{n}" for k, n in sorted(counts.items()))


def leak_flags(events, uses, cwd):
    """Key text in tool inputs or results, and file tools or Bash reaching outside the run cwd."""
    flags = []
    for u in uses:
        name, inp = u.get("name"), u.get("input") or {}
        if KEY_TEXT.search(text_of(list(inp.values()))):
            flags.append(("key-in-input", f"{name} {json.dumps(inp)[:120]}"))
        if name == "Bash":
            cmd = inp.get("command", "")
            paths = BASH_PATH.findall(cmd) + ["~"] * bool(BARE_CD.search(cmd))
        else:
            paths = [inp.get(k) for k in PATH_TOOLS.get(name, ()) if inp.get(k)]
        for path in paths:
            if outside(path, cwd):
                flags.append((f"outside-cwd:{name}", path))
    for e in events:
        if e.get("type") != "user":
            continue
        for c in e.get("message", {}).get("content") or []:
            if isinstance(c, dict) and c.get("type") == "tool_result":
                m = KEY_TEXT.search(text_of(c.get("content")))
                if m:
                    flags.append(
                        ("key-in-result", f"{c.get('tool_use_id')} {m.group()}")
                    )
    return flags


def agent_run(arm, run_dir, models):
    """Read stream.jsonl and answer.txt of one agent run."""
    events = read_events(run_dir / "stream.jsonl")
    uses = tool_uses(events)
    results = [e for e in events if e.get("type") == "result"]
    result = results[-1] if results else {}
    if not result:
        warn(f"{run_dir}: no result event")
    for r in results:
        if r.get("is_error") or r.get("subtype") != "success":
            warn(f"{run_dir}: result {r.get('subtype')} is_error={r.get('is_error')}")
    cwd = PILOT
    for e in events:
        if e.get("type") == "system" and e.get("subtype") == "init":
            cwd = e.get("cwd") or cwd
            models.add(e.get("model"))
            ecc = [
                p.get("path") for p in e.get("plugins", []) if p.get("name") == "ecc"
            ]
            if ecc != [PLUGIN_DIRS[arm]]:
                warn(f"{run_dir}: ecc plugin paths {ecc}, expected {PLUGIN_DIRS[arm]}")
            if arm == "grep" and any("code-graph" in s for s in e.get("skills", [])):
                warn(f"{run_dir}: grep arm loaded the code-graph skill")
    for u in uses:
        text = json.dumps(u.get("input", {}))
        if arm == "grep" and "ecc-graph" in text:
            warn(f"{run_dir}: grep arm called ecc-graph")
    flags = leak_flags(events, uses, cwd)
    kinds = tuple(
        sum((r.get("usage") or {}).get(k) or 0 for r in results) for k in TOKEN_FIELDS
    )
    durations = [r["duration_ms"] for r in results if "duration_ms" in r]
    wall = round(sum(durations) / 1000, 1) if durations else ""
    answer = run_dir / "answer.txt"
    text = answer.read_text() if answer.is_file() else result.get("result", "")
    sites = {(norm(p), int(n)) for p, n in SITE.findall(text)}
    return len(uses), sum(kinds), kinds, graph_calls(uses), wall, sites, flags


def collect(runs, questions):
    """Read every tool file and agent run once: (arm, question, run, tool_calls, tokens, kinds, graph_calls, wall_s, sites, flags)."""
    out = []
    for q in questions:
        f = runs / "tool" / f"{q}.json"
        if f.is_file():
            calls, sites = tool_run(f)
            out.append(("tool", q, 1, calls, "", ("",) * 4, "", "", sites, []))
        else:
            warn(f"missing {f}")
    models = set()
    for arm in ARMS:
        base = runs / arm
        dirs = sorted(base.iterdir()) if base.is_dir() else []
        for d in dirs:
            m = RUN_DIR.match(d.name)
            if not m or m.group(1) not in questions:
                continue
            if not (d / "stream.jsonl").is_file():
                continue
            out.append((arm, m.group(1), int(m.group(2)), *agent_run(arm, d, models)))
    if len(models) > 1:
        warn(f"runs used more than one model: {sorted(models, key=str)}")
    order = {"tool": 0, "graph": 1, "grep": 2}
    return sorted(out, key=lambda r: (order[r[0]], r[1], r[2]))


def write(path, key, runs, label, questions):
    rows = []
    with path.open("w", newline="") as fh:
        w = csv.writer(fh, lineterminator="\n")
        w.writerow(COLUMNS)
        for arm, q, n, calls, tokens, kinds, gcalls, wall, sites, flags in runs:
            found, total, exc, extra, missed = score(key, q, sites)
            flagged = ";".join(sorted({f for f, _ in flags}))
            w.writerow(
                [arm, q, n, calls, tokens, *kinds, gcalls, wall]
                + [found, total, exc, extra, flagged]
            )
            rows.append((arm, q, calls, found, total))
            for p, line in missed:
                print(f"{label} missed {arm} {q} r{n}: {p}:{line}")
            for kind, detail in flags:
                print(f"{label} flag {arm} {q} r{n}: {kind} {detail}")
    print(f"{label}: wrote {path}")
    for arm in ["tool", *ARMS]:
        for q in questions:
            sel = [r for r in rows if r[0] == arm and r[1] == q]
            if sel:
                med = statistics.median(r[2] for r in sel)
                recall = " ".join(f"{r[3]}/{r[4]}" for r in sel)
                print(
                    f"{label} {arm:5} {q} runs={len(sel)} median_tool_calls={med} required={recall}"
                )


def main():
    root = Path(__file__).resolve().parents[2]
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--key", type=Path, required=True)
    ap.add_argument("--errata", type=Path)
    ap.add_argument("--runs", type=Path, required=True)
    ap.add_argument(
        "--out", type=Path, default=root / "docs/code-graph/pilot-results.csv"
    )
    ap.add_argument(
        "--questions",
        type=lambda s: [q for q in s.split(",") if q],
        default=QUESTIONS,
        help="comma-separated questions to score, e.g. Q2",
    )
    args = ap.parse_args()
    unknown = sorted(set(args.questions) - set(QUESTIONS))
    if unknown:
        ap.error(f"unknown questions: {', '.join(unknown)}")
    key = json.loads(args.key.read_text())
    runs = collect(args.runs.expanduser(), args.questions)
    write(args.out, key, runs, "key", args.questions)
    if args.errata:
        fixed = apply_errata(key, json.loads(args.errata.read_text()))
        out = args.out.with_name(args.out.stem + "-errata.csv")
        write(out, fixed, runs, "errata", args.questions)


if __name__ == "__main__":
    main()
