#!/bin/sh
root="$(git rev-parse --show-toplevel)"
. "$root/tools/gates/cg-time.sh"
wb="$HOME/source/products/workboard-pilot"
bin="${ECC_GRAPH_BIN:-$root/target/release/ecc-graph}"
out="$root/target/ri-gates/t3"
mkdir -p "$out"
file=rust/server/wb-views/src/spend.rs

if [ ! -x "$bin" ] || [ ! -d "$wb/.ecc-graph" ] || [ ! -f "$wb/$file" ]; then
  echo "FAIL ri-t3: $bin, $wb/.ecc-graph or $wb/$file missing"
  exit 1
fi
if [ -n "$(git -C "$wb" status --porcelain -- "$file")" ]; then
  echo "FAIL ri-t3: $file already has local changes"
  exit 1
fi
before=$(git -C "$wb" status --porcelain --untracked-files=no)
trap 'git -C "$wb" checkout -- "$file"' EXIT INT TERM

def=$(grep -nE 'fn finite[^A-Za-z0-9_]' "$wb/$file" | head -1 | cut -d: -f1)
if [ -z "$def" ]; then
  echo "FAIL ri-t3: no fn finite in $file"
  exit 1
fi
body=$(awk -v d="$def" 'NR > d && NF > 0 && $0 !~ /^[ \t]*\/\// { print NR; exit }' "$wb/$file")
awk -v n="$body" '{ if (NR == n) print $0 " "; else print }' "$wb/$file" >"$out/spend.rs"
cp "$out/spend.rs" "$wb/$file"
rm -f "$out/spend.rs"

fail=0
log="$out/tests-for.log"
fastest "$wb" "$log" "$bin" tests-for --nextest
lines=$(grep -c '^cargo nextest run --manifest-path rust/server/Cargo\.toml ' "$log")
none=$(grep -c '^\[ecc-graph\] no test reaches: ' "$log")
if [ "$code" -eq 0 ] && [ "$(echo "$secs < 1" | bc)" -eq 1 ] && [ $((lines + none)) -ge 1 ]; then
  echo "PASS A2: tests-for --nextest exit 0 in ${secs} s (fastest of 3), $lines nextest lines, $none no-test lines, line $body of $file edited"
else
  echo "FAIL A2: exit $code in ${secs} s, $lines nextest lines, $none no-test lines, see $log"
  fail=1
fi

git -C "$wb" checkout -- "$file"
trap - EXIT INT TERM
if [ "$(git -C "$wb" status --porcelain --untracked-files=no)" != "$before" ]; then
  echo "FAIL wb-clean: workboard-pilot tracked files changed during the gate"
  fail=1
fi

exit $fail
