#!/bin/sh
root="$(git rev-parse --show-toplevel)"
. "$root/tools/gates/cg-time.sh"
wb="$HOME/source/products/workboard-pilot"
bin="${ECC_GRAPH_BIN:-$root/target/release/ecc-graph}"
out="$root/target/cg-t8-gate"
mkdir -p "$out"
log="$out/wb.log"
fastest "$wb" "$log" "$bin" deps wb_views::spend
hits=$(grep -c '^    ' "$log")
if [ "$code" -eq 0 ] && [ "$(echo "$secs < 1" | bc)" -eq 1 ] && [ "$hits" -ge 1 ]; then
  echo "PASS cg-t8: deps wb_views::spend exit 0 in ${secs} s (fastest of 3), $hits hits"
else
  echo "FAIL cg-t8: exit $code in ${secs} s, $hits hits, see $log"
  exit 1
fi
