#!/bin/sh
root="$(git rev-parse --show-toplevel)"
out="$root/target/ri-gates/t7"
mkdir -p "$out"
log="$out/health-robust.log"

(cd "$root" && cargo test -p ecc-graph --test health robust >"$log" 2>&1)
code=$?
passed=$(sed -n 's/^test result: [a-z]*\. \([0-9]*\) passed.*/\1/p' "$log" | awk '{ s += $1 } END { print s + 0 }')
if [ "$code" -eq 0 ] && [ "$passed" -ge 3 ]; then
  echo "PASS B1-robust: cargo test -p ecc-graph --test health robust exit 0, $passed passed"
  exit 0
fi
echo "FAIL B1-robust: exit $code, $passed passed (want 3 or more), see $log"
exit 1
