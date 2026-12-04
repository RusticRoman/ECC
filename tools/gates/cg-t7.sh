#!/bin/sh
root="$(git rev-parse --show-toplevel)"
. "$root/tools/gates/cg-time.sh"
wb="$HOME/source/products/workboard-pilot"
bin="${ECC_GRAPH_BIN:-$root/target/release/ecc-graph}"
out="$root/target/cg-t7-gate"
mkdir -p "$out"
log="$out/wb.log"
fastest "$wb" "$log" "$bin" unused --crate wb-views
hits=$(sed -n '/^candidates (check before deleting):$/,$p' "$log" | tail -n +2 | grep -c .)
if [ "$code" -eq 0 ] && [ "$(echo "$secs < 1" | bc)" -eq 1 ] && [ "$hits" -ge 1 ]; then
  echo "PASS cg-t7: unused --crate wb-views exit 0 in ${secs} s (fastest of 3), $hits hits"
else
  echo "FAIL cg-t7: exit $code in ${secs} s, $hits hits, see $log"
  exit 1
fi
