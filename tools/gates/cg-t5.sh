#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=target/cg-t5-gate
mkdir -p "$out"
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}
runs="${CG_PILOT_RUNS:-$HOME/work-archive/ECC/code-graph-pilot}"
csv=docs/code-graph/pilot-results.csv
wb="$HOME/source/products/workboard-pilot"
bin="$HOME/.local/share/ecc-plugin/bin/ecc-graph"

missing=""
for q in Q1 Q2 Q3 Q4 Q5; do
  [ -s "$runs/tool/$q.json" ] || missing="$missing $q"
done

if [ ! -f "$csv" ]; then
  report "criterion 1" bad "$csv missing"
  report "criterion 2" bad "$csv missing"
else
  uv run --no-project python - "$csv" >"$out/criteria.txt" <<'EOF'
import csv
import statistics
import sys
from pathlib import Path

qs = ["Q1", "Q2", "Q3", "Q4", "Q5"]
path = Path(sys.argv[1])
rows = list(csv.DictReader(path.open()))


def recall(rs, tag, label):
    tool = {r["question"]: r for r in rs if r["arm"] == "tool"}
    passed = {q for q, r in tool.items() if r["required_found"] == r["required_total"] and r["exclude_hits"] == "0"}
    ok = passed >= set(qs)
    found = ", ".join(f"{q} {'ok' if q in passed else 'bad'} {r['required_found']}/{r['required_total']} exclude {r['exclude_hits']}"
                      for q, r in sorted(tool.items()))
    print(f"{tag} {'ok' if ok else 'bad'} {label} {found or 'no tool rows'}")


def mid(arm, col, q=None):
    vals = [float(r[col]) for r in rows if r["arm"] == arm and r[col] and q in (None, r["question"])]
    return statistics.median(vals) if vals else None


recall(rows, "c1", "tool recall")
errata = path.with_name("pilot-results-errata.csv")
if errata.is_file():
    recall(list(csv.DictReader(errata.open())), "c1e", "tool recall with errata")
per = {q: (mid("graph", "tool_calls", q), mid("grep", "tool_calls", q)) for q in qs}
if any(None in v for v in per.values()):
    print("c2 bad agent runs missing for " + " ".join(q for q, v in per.items() if None in v))
else:
    g = statistics.median(v[0] for v in per.values())
    b = statistics.median(v[1] for v in per.values())
    cut = 1 - g / b if b else 0
    detail = " ".join(f"{q} {v[0]:g}/{v[1]:g}" for q, v in per.items())
    rec = " ".join(f"{a} tokens {mid(a, 'tokens')} wall_s {mid(a, 'wall_s')}" for a in ("graph", "grep"))
    print(f"c2 {'ok' if cut >= 0.4 else 'bad'} median tool calls graph {g:g} vs grep {b:g}, {cut:.0%} fewer (graph/grep per question: {detail}); medians {rec}")
EOF
  while read -r id verdict msg; do
    case $id in
      c1) [ -n "$missing" ] && verdict=bad msg="$msg; tool files missing:$missing"
          report "criterion 1" "$verdict" "$msg" ;;
      c1e) report "criterion 1 (errata)" "$verdict" "$msg" ;;
      c2) report "criterion 2" "$verdict" "$msg" ;;
    esac
  done <"$out/criteria.txt"
fi

rebuild=$(grep -E '^\| total \(wall\)' crates/ecc-graph/NOTES.md | awk -F'|' '{gsub(/ /,"",$3); print $3}')
if [ -x "$bin" ] && [ -d "$wb/.ecc-graph" ]; then
  log="$(pwd)/$out/wb.log"
  start=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
  (cd "$wb" && "$bin" callers wb_rules::Prices::cost >"$log" 2>&1)
  code=$?
  end=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
  secs=$(echo "$end - $start" | bc)
  if [ "$code" -eq 0 ] && [ "$(echo "$secs < 1" | bc)" -eq 1 ] && [ -n "$rebuild" ]; then
    report "criterion 3" ok "query ${secs} s on workboard, full rebuild ${rebuild} (NOTES.md)"
  else
    report "criterion 3" bad "query exit $code in ${secs} s, rebuild time '${rebuild}' (see $log)"
  fi
else
  report "criterion 3" bad "$bin or $wb/.ecc-graph missing"
fi

cargo nextest run -p ecc-graph --test index --no-fail-fast \
  -E 'test(=stale_query_starts_one_rebuild) | test(=missing_root_reported)' >"$out/tests.log" 2>&1
passed=0
for t in stale_query_starts_one_rebuild missing_root_reported; do
  grep -Eq "^ *PASS .* ecc-graph::index $t\$" "$out/tests.log" && passed=$((passed + 1))
done
if [ "$passed" -eq 2 ]; then
  report "criterion 4" ok "stale_query_starts_one_rebuild and missing_root_reported pass"
else
  report "criterion 4" bad "$passed of 2 tests pass, see $out/tests.log"
fi

exit $fail
