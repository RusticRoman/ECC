#!/bin/sh
root="$(git rev-parse --show-toplevel)"
. "$root/tools/gates/cg-time.sh"
wb="$HOME/source/products/workboard-pilot"
bin="${ECC_GRAPH_BIN:-$root/target/release/ecc-graph}"
out="$root/target/ri-gates/t1"
mkdir -p "$out"
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}
fast() {
  [ "$code" -eq 0 ] && [ "$(echo "$secs < 1" | bc)" -eq 1 ]
}

if [ ! -x "$bin" ] || [ ! -d "$wb/.ecc-graph" ]; then
  echo "FAIL ri-t1: $bin or $wb/.ecc-graph missing"
  exit 1
fi
before=$(git -C "$wb" status --porcelain --untracked-files=no)

log="$out/refs.log"
fastest "$wb" "$log" "$bin" refs wb_views::filters
found=0
for site in rust/server/wb-views/tests/tt4_views/serve.rs:169 rust/server/wb-views/tests/tt4_views/filters.rs:76; do
  grep -q "^$site  " "$log" && found=$((found + 1))
done
if fast && [ "$found" -eq 2 ]; then
  report T1 ok "refs wb_views::filters exit 0 in ${secs} s (fastest of 3), $found of 2 sites listed"
else
  report T1 bad "exit $code in ${secs} s, $found of 2 sites listed, see $log"
fi

log="$out/deps.log"
fastest "$wb" "$log" "$bin" deps wb_views::filters
tests=$(sed -n '/^needs:$/,/^used by:$/p' "$log" | grep -cE '^    ([^ ]*/)?tests/')
if fast && [ "$tests" -eq 0 ]; then
  report T2 ok "deps wb_views::filters exit 0 in ${secs} s (fastest of 3), $tests needs lines under tests/"
else
  report T2 bad "exit $code in ${secs} s, $tests needs lines under tests/, see $log"
fi

log="$out/callers.log"
fastest "$wb" "$log" "$bin" callers wb_views::overview::view
amb=$(grep -c '^ambiguous:' "$log")
if fast && [ "$amb" -eq 0 ]; then
  report T3 ok "callers wb_views::overview::view exit 0 in ${secs} s (fastest of 3), $amb ambiguous lines"
else
  report T3 bad "exit $code in ${secs} s, $amb ambiguous lines, see $log"
fi

if [ "$(git -C "$wb" status --porcelain --untracked-files=no)" != "$before" ]; then
  report wb-clean bad "workboard-pilot tracked files changed during the gate"
fi

exit $fail
