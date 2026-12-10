#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
gates=0
for n in 1 2 3 4 5 6 7; do
  [ -f "tools/gates/gain-t$n.sh" ] && gates=$((gates + 1))
done
writers=0
for f in crates/ecc-hook/src/dispatch.rs crates/ecc-hook/src/hooks/gain_miss.rs crates/ecc-graph/src/main.rs; do
  [ -f "$f" ] && grep -q 'ecc_gain::record' "$f" && writers=$((writers + 1))
done
cal=crates/ecc-graph/calibration.json
kinds=0
hooks=0
if [ -f "$cal" ]; then
  counts=$(node -e 'const c=JSON.parse(require("fs").readFileSync(process.argv[1],"utf8"));console.log(Object.keys(c.graph||{}).length+" "+Object.keys(c.hooks||{}).length)' "$cal" 2>/dev/null)
  [ -n "$counts" ] && kinds=${counts% *} && hooks=${counts#* }
fi
echo "gates $gates/7, writers $writers/3, calibration graph kinds $kinds, hook baselines $hooks"
