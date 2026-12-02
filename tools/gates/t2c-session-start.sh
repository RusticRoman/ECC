#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t2c-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

reg=crates/ecc-hook/src/registry.rs
if perl -0ne 'exit(/(id: )?"session:start",\s*(route: )?Route::Native\(/ ? 0 : 1)' "$reg"; then
  report a_native_route ok "session:start is Route::Native"
else
  report a_native_route bad "session:start is not Route::Native in $reg"
fi
left=""
for f in session-start-bootstrap.js session-start.js; do
  [ -e "scripts/hooks/$f" ] && left="$left $f"
done
if [ -z "$left" ]; then
  report b_js_entry ok "0/2 entry files remain in scripts/hooks"
else
  report b_js_entry bad "still present:$left"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report c_clippy ok "clippy -D warnings exit 0"
else
  report c_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report d_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t2c-nextest.log"
  report d_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t2c-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  pattern='hooks\.json|session-start|ecc-hook-command|plugin-manifest|observer-session'
  files=$(grep -rlE "$pattern" tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report e_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t2c-tests.log"
    report e_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t2c-tests.log"
  fi
else
  report e_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

exit $fail
