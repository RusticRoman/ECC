#!/bin/sh
root="$(git rev-parse --show-toplevel)"
bin="${ECC_GRAPH_BIN:-$root/target/release/ecc-graph}"
out="$root/target/ri-gates/t8"
mkdir -p "$out"
log="$out/health-speed.log"
fail=0

(cd "$root" && cargo test -p ecc-graph --test health speed >"$log" 2>&1)
code=$?
passed=$(sed -n 's/^test result: [a-z]*\. \([0-9]*\) passed.*/\1/p' "$log" | awk '{ s += $1 } END { print s + 0 }')
if [ "$code" -eq 0 ] && [ "$passed" -ge 4 ]; then
  echo "PASS B1-speed: cargo test -p ecc-graph --test health speed exit 0, $passed passed"
else
  echo "FAIL B1-speed: exit $code, $passed passed (want 4 or more), see $log"
  fail=1
fi

hlog="$out/health.log"
if [ ! -x "$bin" ]; then
  echo "FAIL B-sections: $bin missing"
  exit 1
fi
(cd "$root" && "$bin" health --root crates/ecc-graph/tests/fixtures/mini/ws >"$hlog" 2>&1)
code=$?
report=$(sed -n 's/^\[ecc-graph\] health report: //p' "$hlog" | tail -1)
found=0
if [ -n "$report" ] && [ -f "$report" ]; then
  cp "$report" "$out/report.md"
  found=$(grep -cE '^(# Rust health: .+|## Compile time|## Robustness|## Runtime and size|## Skipped|## Failed)$' "$report")
fi
if [ "$code" -eq 0 ] && [ "$found" -eq 6 ]; then
  echo "PASS B-sections: health on fixtures/mini/ws exit 0, $found of 6 section headings"
else
  echo "FAIL B-sections: exit $code, $found of 6 section headings, see $hlog and $out/report.md"
  fail=1
fi

exit $fail
