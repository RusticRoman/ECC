#!/bin/sh
root="$(git rev-parse --show-toplevel)"
. "$root/tools/gates/cg-time.sh"
wb="$HOME/source/products/workboard-pilot"
bin="${ECC_GRAPH_BIN:-$root/target/release/ecc-graph}"
out="$root/target/ri-gates/t10"
mkdir -p "$out"

if [ ! -x "$bin" ] || [ ! -d "$wb/.ecc-graph" ]; then
  echo "FAIL ri-t10: $bin or $wb/.ecc-graph missing"
  exit 1
fi
before=$(git -C "$wb" status --porcelain --untracked-files=no)

fail=0
log="$out/rebuild-cost.log"
fastest "$wb" "$log" "$bin" rebuild-cost rust/server/wb-views/src/spend.rs
found=$(grep -c '^rebuilds: [0-9]* crates, ' "$log")
if [ "$code" -eq 0 ] && [ "$(echo "$secs < 2" | bc)" -eq 1 ] && [ "$found" -ge 1 ]; then
  echo "PASS C4: rebuild-cost wb-views/src/spend.rs exit 0 in ${secs} s (fastest of 3), $found rebuilds lines"
else
  echo "FAIL C4: exit $code in ${secs} s, $found rebuilds lines, see $log"
  fail=1
fi

if [ "$(git -C "$wb" status --porcelain --untracked-files=no)" != "$before" ]; then
  echo "FAIL wb-clean: workboard-pilot tracked files changed during the gate"
  fail=1
fi

exit $fail
