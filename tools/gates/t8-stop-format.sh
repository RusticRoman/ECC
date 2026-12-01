#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t8-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

id="stop:format-typecheck"
reg=crates/ecc-hook/src/registry.rs
if perl -0ne "exit(/\"\Q$id\E\",\s*Route::Native\(/ ? 0 : 1)" "$reg"; then
  report a_native_route ok "$id is Route::Native"
else
  report a_native_route bad "$id is not Route::Native"
fi

if grep -q "'$id':" scripts/hooks/legacy-route.js; then
  report b_legacy_route_removed bad "$id still in legacy-route.js ROUTES"
else
  report b_legacy_route_removed ok "$id not in legacy-route.js ROUTES"
fi

f=stop-format-typecheck.js
if [ -e "scripts/hooks/$f" ]; then
  refs=$(git grep -l "$f" -- . ':!scripts/hooks/legacy-route.js' ':!tools/gates' ':!crates' ":!scripts/hooks/$f" ':!tests' ':!docs/rust-hooks' ':!.pr' | paste -sd, -)
  if [ -n "$refs" ]; then
    report c_js_entry ok "kept, referenced by [$refs]"
  else
    report c_js_entry bad "scripts/hooks/$f unreferenced but still present"
  fi
else
  report c_js_entry ok "scripts/hooks/$f deleted"
fi

if [ -e tests/hooks/stop-format-typecheck.test.js ]; then
  report d_js_test_replaced bad "tests/hooks/stop-format-typecheck.test.js still present"
elif [ -e crates/ecc-hook/tests/stop_format_typecheck.rs ]; then
  report d_js_test_replaced ok "$(grep -c '#\[test\]' crates/ecc-hook/tests/stop_format_typecheck.rs) Rust tests replace the JS suite"
else
  report d_js_test_replaced bad "crates/ecc-hook/tests/stop_format_typecheck.rs missing"
fi

stale=$(grep -lE "(loadHook|invokeHook|runHook)\('stop-format-typecheck" tests/hooks/*.test.js | paste -sd, -)
if [ -z "$stale" ]; then
  report e_js_cases_replaced ok "no JS test drives stop-format-typecheck.js in-process"
else
  report e_js_cases_replaced bad "still driven by [$stale]"
fi

if grep -q -- '--no-install' crates/ecc-hook/src/hooks/stop_format_typecheck.rs; then
  report f_npx_no_install ok "tsc runs through npx --no-install"
else
  report f_npx_no_install bad "--no-install missing from the native tsc call"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report g_clippy ok "clippy -D warnings exit 0"
else
  report g_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report h_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t8-nextest.log"
  report h_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t8-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  pattern='hooks\.json|stop-format-typecheck|format-typecheck|post-edit-accumulator|legacy-route|ecc-hook-command'
  files=$(grep -rlE "$pattern" tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report i_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t8-tests.log"
    report i_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t8-tests.log"
  fi
else
  report i_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

exit $fail
