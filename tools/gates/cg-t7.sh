#!/bin/sh
wb="$HOME/source/products/workboard-pilot"
bin="${ECC_GRAPH_BIN:-$(git rev-parse --show-toplevel)/target/debug/ecc-graph}"
log="$(mktemp)"
start=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
(cd "$wb" && "$bin" unused --crate wb_rules >"$log" 2>&1)
code=$?
end=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
secs=$(echo "$end - $start" | bc)
hits=$(sed -n '/^candidates (check before deleting):$/,$p' "$log" | tail -n +2 | grep -c .)
rm -f "$log"
if [ "$code" -eq 0 ] && [ "$(echo "$secs < 1" | bc)" -eq 1 ] && [ "$hits" -ge 1 ]; then
  echo "PASS cg-t7: unused --crate wb_rules exit 0 in ${secs} s, $hits hits"
else
  echo "FAIL cg-t7: exit $code in ${secs} s, $hits hits"
  exit 1
fi
