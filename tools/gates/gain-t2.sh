#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
export ECC_GAIN=0
out=target/gain-gates/t2
mkdir -p "$out"
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

if cargo clippy -p ecc-graph --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report clippy ok "cargo clippy -p ecc-graph -D warnings exit 0"
else
  report clippy bad "tail: $(tail -n 3 "$out/clippy.log" | tr '\n' ' ')"
fi

if [ -f crates/ecc-graph/calibration.json ] &&
  node -e 'const c=JSON.parse(require("fs").readFileSync(process.argv[1],"utf8"));process.exit(c.v===1&&c.graph&&c.hooks?0:1)' crates/ecc-graph/calibration.json 2>/dev/null; then
  report calibration_file ok "crates/ecc-graph/calibration.json parses with v 1, graph, hooks"
else
  report calibration_file bad "crates/ecc-graph/calibration.json missing or malformed"
fi

cargo nextest run -p ecc-graph --test gain --no-fail-fast >"$out/tests.log" 2>&1
for t in fixture_totals report_reads_with_recording_off seeded_zero_kind_shows_zero \
  uncalibrated_kind_has_no_estimate project_filter since_filter since_date_form \
  history_rows_per_utc_day tests_for_shows_counts text_labels_measured_and_estimated \
  model_flag_changes_price empty_ledger_text_and_json skipped_lines_reported \
  calibration_bad_file_falls_back; do
  if grep -Eq "^ *PASS .* ecc-graph::gain $t\$" "$out/tests.log"; then
    report "$t" ok "nextest PASS"
  else
    report "$t" bad "not passing, see $out/tests.log"
  fi
done

if cargo build --release -p ecc-graph >"$out/build.log" 2>&1; then
  perf="$PWD/$out/perf"
  rm -rf "$perf"
  mkdir -p "$perf/home"
  node -e '
const fs = require("fs");
const dir = process.argv[1];
const now = Math.floor(Date.now() / 1000);
const kinds = ["impact", "callers", "refs", "tests-for", "unused"];
const g = [], h = [];
for (let i = 0; i < 100000; i++) {
  const ts = now - (i % (30 * 86400));
  const base = { v: 1, ts, project: "/perf/repo", session_id: "s" + (i % 50), ok: true };
  if (i % 2 === 0) {
    h.push(JSON.stringify({ ...base, tool: "hook", kind: "pre:bash:dispatcher", measured: { tokens: 0, us: 3000, calls: 1 }, tests: null }));
  } else if (i % 7 === 0) {
    g.push(JSON.stringify({ ...base, tool: "miss", kind: "grep", measured: { tokens: 500, us: 0, calls: 1 }, tests: null }));
  } else {
    const kind = kinds[i % kinds.length];
    const tests = kind === "tests-for" ? { selected: 3, total: 10 } : null;
    g.push(JSON.stringify({ ...base, tool: "graph", kind, measured: { tokens: 1000, us: 2000, calls: 1 }, tests }));
  }
}
fs.writeFileSync(dir + "/gain.jsonl", g.join("\n") + "\n");
fs.writeFileSync(dir + "/gain-hooks.jsonl", h.join("\n") + "\n");
' "$perf"
  lines=$(cat "$perf/gain.jsonl" "$perf/gain-hooks.jsonl" | wc -l | tr -d ' ')
  ms=$(HOME="$perf/home" ECC_GAIN_LEDGER="$perf/gain.jsonl" node -e '
const { spawnSync } = require("child_process");
const t = process.hrtime.bigint();
const r = spawnSync(process.argv[1], ["gain", "--all", "--history"], { stdio: ["ignore", "pipe", "pipe"] });
const ms = Number((process.hrtime.bigint() - t) / 1000000n);
require("fs").writeFileSync(process.argv[2], r.stdout);
console.log(r.status === 0 ? ms : -1);
' "$PWD/target/release/ecc-graph" "$perf/report.txt")
  if [ "$lines" = 100000 ] && [ "${ms:--1}" -ge 0 ] && [ "$ms" -lt 500 ]; then
    report report_100k_under_500ms ok "$lines events in $ms ms"
  else
    report report_100k_under_500ms bad "$lines events, ${ms:-?} ms (-1 = nonzero exit), see $perf/report.txt"
  fi
else
  report report_100k_under_500ms bad "release build failed, see $out/build.log"
fi

exit $fail
