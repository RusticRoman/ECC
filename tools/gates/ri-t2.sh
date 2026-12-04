#!/bin/sh
root="$(git rev-parse --show-toplevel)"
out="$root/target/ri-gates/t2"
mkdir -p "$out"
log="$out/diff-tests.log"
(cd "$root" && cargo test -p ecc-graph --test diff) >"$log" 2>&1
code=$?
passed=$(sed -n 's/^test result: [a-zA-Z]*\. \([0-9][0-9]*\) passed.*/\1/p' "$log" | awk '{n += $1} END {print n + 0}')
failed=$(sed -n 's/^test result: .* \([0-9][0-9]*\) failed.*/\1/p' "$log" | awk '{n += $1} END {print n + 0}')
if [ "$code" -eq 0 ] && [ "$passed" -ge 7 ] && [ "$failed" -eq 0 ]; then
  echo "PASS A1: cargo test -p ecc-graph --test diff exit 0, $passed passed, $failed failed"
  exit 0
fi
echo "FAIL A1: exit $code, $passed passed, $failed failed, see $log"
exit 1
