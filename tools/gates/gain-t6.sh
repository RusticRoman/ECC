#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
export ECC_GAIN=0
out=target/gain-gates/t6
mkdir -p "$out"
fail=0
report() {
  case "$2" in
    ok) echo "PASS $1: $3" ;;
    *) echo "FAIL $1: $3"; fail=1 ;;
  esac
}

if cargo clippy -p ecc-graph --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report clippy ok "cargo clippy -p ecc-graph -D warnings exit 0"
else
  report clippy bad "tail: $(tail -n 3 "$out/clippy.log" | tr '\n' ' ')"
fi

cargo nextest run -p ecc-graph --test gain --no-fail-fast query_ >"$out/gain.log" 2>&1
for t in query_records_event query_tests_for_records_counts query_failure_records_not_ok; do
  if grep -Eq "^ *PASS .* ecc-graph::gain $t\$" "$out/gain.log"; then
    report "$t" ok "nextest PASS"
  else
    report "$t" bad "not passing, see $out/gain.log"
  fi
done

if cargo nextest run -p ecc-graph --test query --no-fail-fast >"$out/query.log" 2>&1; then
  report query_unchanged ok "$(grep -Eo '[0-9]+ tests? run: [0-9]+ passed' "$out/query.log" | tail -n 1)"
else
  report query_unchanged bad "see $out/query.log"
fi

if git diff --quiet 67a9e6ac -- crates/ecc-graph/tests/query.rs; then
  report query_tests_untouched ok "tests/query.rs unchanged since 67a9e6ac"
else
  report query_tests_untouched bad "tests/query.rs edited"
fi

n=$(grep -c 'print!(' crates/ecc-graph/src/main.rs)
if [ "$n" -le 5 ]; then
  report print_sites ok "$n print! left in main.rs (fail, run_gain x3, Out::emit)"
else
  report print_sites bad "$n print! left in main.rs, want <= 5"
fi

exit $fail
