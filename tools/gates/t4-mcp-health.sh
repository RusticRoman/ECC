#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t4-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

ids="pre:mcp-health-check post:mcp-health-check"
reg=crates/ecc-hook/src/registry.rs
native=0
not_native=""
for id in $ids; do
  if perl -0ne "exit(/(id: )?\"\Q$id\E\",\s*(route: )?Route::Native\(/ ? 0 : 1)" "$reg"; then
    native=$((native + 1))
  else
    not_native="$not_native $id"
  fi
done
if [ -z "$not_native" ]; then
  report a_native_routes ok "$native/2 ids are Route::Native"
else
  report a_native_routes bad "$native/2 native, still node:$not_native"
fi

routed=""
for id in $ids; do
  grep -q "'$id':" scripts/hooks/legacy-route.js && routed="$routed $id"
done
if [ -z "$routed" ]; then
  report b_legacy_routes_removed ok "0/2 ids left in legacy-route.js ROUTES"
else
  report b_legacy_routes_removed bad "still routed:$routed"
fi

f=mcp-health-check.js
if [ -e "scripts/hooks/$f" ]; then
  refs=$(git grep -l "$f" -- . ':!scripts/hooks/legacy-route.js' ':!tools/gates' ':!crates' ":!scripts/hooks/$f" ':!tests' ':!docs/rust-hooks' | paste -sd, -)
  if [ -n "$refs" ]; then
    report c_js_entry ok "kept, referenced by [$refs]"
  else
    report c_js_entry bad "scripts/hooks/$f unreferenced but still present"
  fi
else
  report c_js_entry ok "scripts/hooks/$f deleted"
fi

if [ -e tests/hooks/mcp-health-check.test.js ]; then
  report d_js_test_replaced bad "tests/hooks/mcp-health-check.test.js still present"
elif [ -e crates/ecc-hook/tests/mcp_health_check.rs ]; then
  report d_js_test_replaced ok "$(grep -c '#\[test\]' crates/ecc-hook/tests/mcp_health_check.rs) Rust tests replace the JS suite"
else
  report d_js_test_replaced bad "crates/ecc-hook/tests/mcp_health_check.rs missing"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report e_clippy ok "clippy -D warnings exit 0"
else
  report e_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report f_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t4-nextest.log"
  report f_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t4-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  pattern='hooks\.json|mcp-health-check|legacy-route|ecc-hook-command|claude-config-dir-routing'
  files=$(grep -rlE "$pattern" tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report g_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t4-tests.log"
    report g_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t4-tests.log"
  fi
else
  report g_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

exit $fail
