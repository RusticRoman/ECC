#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
export ECC_GAIN=0
out=target/gain-gates/t4
mkdir -p "$out"
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}
csv=docs/code-graph/pilot-results-r3.csv
calib=crates/ecc-graph/calibration.json
bench=docs/code-graph/gain-bench.json
notes=docs/code-graph/gain-calibration.md
runs="${GAIN_R3_RUNS:-$HOME/work-archive/ECC/code-graph-pilot/r3}"
fixture=tools/code-graph/fixtures/r3

if uv run --no-project tools/code-graph/score_pilot.py --key docs/code-graph/pilot-key.json \
  --runs "$fixture" --questions Q2 --out "$out/fixture.csv" >"$out/fixture.txt" 2>&1; then
  uv run --no-project python - "$out/fixture.csv" >"$out/fixture-check.txt" 2>&1 <<'EOF'
import csv
import sys

rows = {r["arm"]: r for r in csv.DictReader(open(sys.argv[1]))}
want = {"input_tokens": "11", "output_tokens": "22", "cache_write_tokens": "33",
        "cache_read_tokens": "44", "tokens": "110"}
calls = {"graph": "callers:2;impact:1;refs:1", "grep": ""}
bad = []
for arm in ("graph", "grep"):
    r = rows.get(arm)
    if r is None:
        bad.append(f"{arm} row missing")
        continue
    got = {k: r.get(k) for k in want}
    if got != want:
        bad.append(f"{arm} tokens {got}")
    if r.get("graph_calls") != calls[arm]:
        bad.append(f"{arm} graph_calls {r.get('graph_calls')!r}")
if set(rows) - {"graph", "grep"}:
    bad.append(f"extra arms {sorted(set(rows) - {'graph', 'grep'})}")
print("ok" if not bad else "bad " + "; ".join(bad))
EOF
  r=$(tail -n 1 "$out/fixture-check.txt")
  case "$r" in
    ok) report "scorer fixture" ok "tokens 11/22/33/44 sum 110 over both result events, graph_calls callers:2;impact:1;refs:1 and empty" ;;
    *) report "scorer fixture" bad "$r" ;;
  esac
else
  report "scorer fixture" bad "score_pilot.py failed, see $out/fixture.txt"
fi

if [ -f "$csv" ] && git ls-files --error-unmatch "$csv" >/dev/null 2>&1 && git diff --quiet HEAD -- "$csv"; then
  report "csv committed" ok "$csv tracked, no uncommitted change"
else
  report "csv committed" bad "$csv missing, untracked or modified"
fi

git show edb6096d^:hooks/hooks.json >"$out/old-hooks.json" 2>/dev/null
uv run --no-project python - "$csv" "$calib" "$bench" "$notes" "$runs" \
  crates/ecc-hook/src/registry.rs "$out/old-hooks.json" >"$out/checks.txt" 2>&1 <<'EOF'
import csv
import json
import math
import re
import statistics
import subprocess
import sys
from pathlib import Path

csv_path, calib_path, bench_path, notes_path, runs, registry, old_hooks = map(Path, sys.argv[1:])
KINDS = {"input": "input_tokens", "output": "output_tokens",
         "cache_write": "cache_write_tokens", "cache_read": "cache_read_tokens"}


def line(tag, ok, detail):
    print(f"{tag}\t{'ok' if ok else 'bad'}\t{detail}")


def load(path):
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError) as e:
        return e


notes = notes_path.read_text() if notes_path.is_file() else ""
calib = load(calib_path)
bench = load(bench_path)
ids = set(re.findall(r'"([a-z][a-z-]*(?::[a-z0-9-]+)+)"', registry.read_text()))

if not isinstance(calib, dict):
    line("calibration header", False, f"{calib_path} unreadable: {calib}")
    calib = {}
else:
    models = set()
    for s in sorted(runs.glob("*/Q2-r*/stream.jsonl")):
        for raw in s.read_text().splitlines():
            try:
                e = json.loads(raw)
            except ValueError:
                continue
            if e.get("type") == "system" and e.get("subtype") == "init":
                models.add(e.get("model"))
    src = str(calib.get("source", ""))
    commits = [c for c in re.findall(r"\b[0-9a-f]{7,40}\b", src)
               if subprocess.run(["git", "cat-file", "-e", f"{c}^{{commit}}"],
                                 capture_output=True).returncode == 0]
    problems = []
    if calib.get("v") != 1:
        problems.append(f"v {calib.get('v')!r}")
    if not calib.get("date"):
        problems.append("date empty")
    if len(models) != 1 or calib.get("model") not in models:
        problems.append(f"model {calib.get('model')!r} vs init models {sorted(map(str, models))}")
    if "pilot-results-r3.csv" not in src or not commits:
        problems.append(f"source {src!r} lacks the CSV name or a commit")
    line("calibration header", not problems,
         "; ".join(problems) or f"v 1, date {calib['date']}, model {calib['model']}, source {src}")

rows = list(csv.DictReader(csv_path.open())) if csv_path.is_file() else []
rows = [r for r in rows if r["question"] == "Q2" and "key-in-" not in r["flags"]]
grep = [r for r in rows if r["arm"] == "grep"]
graph_cal = calib.get("graph")
if not grep:
    line("graph values", False, f"no usable Q2 grep rows in {csv_path}")
else:
    med = statistics.median(int(r["required_found"]) for r in grep)
    g = [r for r in rows if r["arm"] == "graph" and r["graph_calls"]
         and int(r["required_found"]) >= med]
    if len(g) < 3:
        ok = graph_cal == {} and re.search(rf"\bG has {len(g)} runs?\b", notes) is not None
        line("graph values", ok,
             f"G has {len(g)} runs (grep median required_found {med:g}); graph {graph_cal!r}; "
             f"count {'in' if ok else 'not found in'} {notes_path}")
    else:
        def calls(r):
            return {k: int(n) for k, n in (p.split(":") for p in r["graph_calls"].split(";"))}
        per_run = statistics.mean(sum(calls(r).values()) for r in g)
        want = {}
        for k, col in KINDS.items():
            saving = (statistics.mean(int(r[col]) for r in grep)
                      - statistics.mean(int(r[col]) for r in g))
            want[k] = math.trunc(saving / per_run)
        kinds = sorted(set().union(*(calls(r) for r in g)))
        expect = {k: want for k in kinds}
        line("graph values", graph_cal == expect,
             f"G {len(g)} runs, grep {len(grep)} runs, median required_found {med:g}, "
             f"calls/run {per_run:g}, expected {json.dumps(expect)}, got {json.dumps(graph_cal)}")

hooks_cal = calib.get("hooks")
if not isinstance(bench, dict):
    line("bench rows", False, f"{bench_path} unreadable: {bench}")
    line("hooks values", False, "no bench file")
else:
    entries = bench.get("ids", {})
    try:
        old = json.loads(old_hooks.read_text())["hooks"]
        old_n = sum(len(m["hooks"]) for v in old.values() for m in v)
    except (OSError, ValueError, KeyError) as e:
        old_n = None
        line("bench rows", False, f"old hooks.json at edb6096d^ unreadable: {e}")
    olds = {v.get("old") for v in entries.values()}
    bad_rows = [i for i, v in entries.items()
                if not v.get("old") or not (
                    (isinstance(v.get("node_us"), int) and isinstance(v.get("rust_us"), int))
                    or (isinstance(v.get("skipped"), str) and v["skipped"].strip()))]
    unknown = sorted(set(entries) - ids)
    if old_n is not None:
        line("bench rows", len(olds) == old_n and not bad_rows and not unknown
             and bench.get("host") and bench.get("date"),
             f"{len(olds)} old entries of {old_n}, {len(entries)} ids, "
             f"incomplete {bad_rows}, not in registry {unknown}, host {bench.get('host')!r}")
    timed = {i: v["node_us"] - v["rust_us"] for i, v in entries.items()
             if isinstance(v.get("node_us"), int) and isinstance(v.get("rust_us"), int)}
    if hooks_cal == {} and not timed:
        ok = re.search(r"(?i)hooks", notes) is not None
        line("hooks values", ok, f"hooks empty, no timed bench rows, reason {'in' if ok else 'missing from'} {notes_path}")
    else:
        line("hooks values", hooks_cal == timed,
             f"{len(timed)} timed ids; mismatched {sorted(set(timed.items()) ^ set((hooks_cal or {}).items()))}")
    line("hooks keys", isinstance(hooks_cal, dict) and set(hooks_cal) <= ids,
         f"{len(hooks_cal or {})} keys, not in registry.rs {sorted(set(hooks_cal or {}) - ids)}")
if graph_cal == {} and not re.search(r"(?i)graph", notes):
    line("empty table reason", False, f"graph table empty, {notes_path} gives no reason")
EOF
if [ -s "$out/checks.txt" ] && ! grep -qv "$(printf '\t')" "$out/checks.txt"; then
  while IFS="$(printf '\t')" read -r tag st detail; do
    report "$tag" "$st" "$detail"
  done <"$out/checks.txt"
else
  report "calibration checks" bad "check script failed, see $out/checks.txt"
fi

exit $fail
