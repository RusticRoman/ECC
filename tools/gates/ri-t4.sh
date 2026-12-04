#!/bin/sh
root="$(git rev-parse --show-toplevel)"
wb="$HOME/source/products/workboard-pilot"
bin="${ECC_GRAPH_BIN:-$root/target/release/ecc-graph}"
out="$root/target/ri-gates/t4"
mkdir -p "$out"
log="$out/health.log"

if [ ! -x "$bin" ] || [ ! -f "$wb/rust/server/Cargo.toml" ]; then
  echo "FAIL ri-t4: $bin or $wb/rust/server/Cargo.toml missing"
  exit 1
fi
before=$(git -C "$wb" status --porcelain --untracked-files=no)

fail=0
start=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
(cd "$wb" && "$bin" health --root rust/server --only compile >"$log" 2>&1)
code=$?
end=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
secs=$(echo "$end - $start" | bc)
report=$(sed -n 's/^\[ecc-graph\] health report: //p' "$log" | tail -1)
total=0
units=0
if [ -n "$report" ] && [ -f "$report" ]; then
  cp "$report" "$out/report.md"
  section=$(awk '/^## Compile time$/ { on = 1; next } /^## / { on = 0 } on' "$report")
  total=$(printf '%s\n' "$section" | grep -cE '^total: [0-9]+\.[0-9] s$')
  units=$(printf '%s\n' "$section" | grep -cE '^- .+: [0-9]+\.[0-9] s$')
fi
if [ "$code" -eq 0 ] && [ "$total" -eq 1 ] && [ "$units" -eq 10 ]; then
  echo "PASS B3: health --root rust/server --only compile exit 0 in ${secs} s, total line $total, $units unit lines under ## Compile time"
else
  echo "FAIL B3: exit $code in ${secs} s, total line $total, $units unit lines (want 10), see $log and $out/report.md"
  fail=1
fi

if [ -d "$wb/rust/server/target/health" ]; then
  echo "FAIL B3-clean: $wb/rust/server/target/health left behind"
  fail=1
fi
if [ "$(git -C "$wb" status --porcelain --untracked-files=no)" != "$before" ]; then
  echo "FAIL wb-clean: workboard-pilot tracked files changed during the gate"
  fail=1
fi

exit $fail
