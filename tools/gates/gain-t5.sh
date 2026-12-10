#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
export ECC_GAIN=0
out=target/gain-gates/t5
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

cargo nextest run -p ecc-graph --test index --no-fail-fast >"$out/index.log" 2>&1
index_rc=$?
for t in symbols_file_written symbols_file_written_when_fresh symbols_file_has_no_fields; do
  if grep -Eq "^ *PASS .* ecc-graph::index $t\$" "$out/index.log"; then
    report "$t" ok "nextest PASS"
  else
    report "$t" bad "not passing, see $out/index.log"
  fi
done
if [ "$index_rc" -eq 0 ]; then
  report index_suite ok "$(grep -Eo '[0-9]+ tests? run: [0-9]+ passed' "$out/index.log" | tail -n 1)"
else
  report index_suite bad "$(grep -Ec '^ *FAIL ' "$out/index.log") failing, see $out/index.log"
fi

if cargo nextest run -p ecc-graph --test query --no-fail-fast >"$out/query.log" 2>&1; then
  report query_suite ok "$(grep -Eo '[0-9]+ tests? run: [0-9]+ passed' "$out/query.log" | tail -n 1)"
else
  report query_suite bad "$(grep -Ec '^ *FAIL ' "$out/query.log") failing, see $out/query.log"
fi

exit $fail
