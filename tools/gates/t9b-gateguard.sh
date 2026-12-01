#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t9b-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

missing=""
for m in mod target_class search_filters turn_scan search_evidence state heredoc; do
  [ -e "crates/ecc-hook/src/gateguard/$m.rs" ] || missing="$missing $m.rs"
done
if [ -z "$missing" ]; then
  report a_modules ok "gateguard modules present"
else
  report a_modules bad "missing:$missing"
fi

if grep -q '^pub mod gateguard;' crates/ecc-hook/src/lib.rs; then
  report b_lib_mod ok "lib.rs declares gateguard"
else
  report b_lib_mod bad "lib.rs lacks pub mod gateguard"
fi

missing=""
tests=0
for t in target_class search_filters turn_scan search_evidence state; do
  f=crates/ecc-hook/tests/gateguard_$t.rs
  if [ -e "$f" ]; then
    tests=$((tests + $(grep -c '#\[test\]' "$f")))
  else
    missing="$missing $f"
  fi
done
if [ -z "$missing" ]; then
  report c_tests ok "$tests Rust tests across the t9b suites"
else
  report c_tests bad "missing:$missing"
fi

kept=""
for f in scripts/lib/gateguard-target-class.js scripts/lib/gateguard-search-filters.js scripts/lib/gateguard-turn-scan.js \
  scripts/lib/gateguard-search-evidence.js scripts/lib/gateguard-state.js scripts/hooks/gateguard-heredoc.js; do
  [ -e "$f" ] || kept="$kept $f"
done
if [ -z "$kept" ]; then
  report d_js_kept ok "JS libs kept"
else
  report d_js_kept bad "deleted:$kept"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report e_clippy ok "clippy -D warnings exit 0"
else
  report e_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook -E 'binary(/^gateguard_/)' >"$out/nextest.log" 2>&1; then
  report f_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t9b-nextest.log"
  report f_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t9b-nextest.log"
fi

exit $fail
