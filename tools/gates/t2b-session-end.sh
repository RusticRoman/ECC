#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t2b-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

ids="stop:session-end stop:evaluate-session pre:compact"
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
  report a_native_routes ok "$native/3 ids are Route::Native"
else
  report a_native_routes bad "$native/3 native, still node:$not_native"
fi

routed=""
for id in $ids; do
  grep -q "'$id':" scripts/hooks/legacy-route.js && routed="$routed $id"
done
if [ -z "$routed" ]; then
  report b_legacy_routes_removed ok "0/3 ids left in legacy-route.js ROUTES"
else
  report b_legacy_routes_removed bad "still routed:$routed"
fi

kept=""
unexplained=""
for f in session-end.js evaluate-session.js pre-compact.js; do
  [ -e "scripts/hooks/$f" ] || continue
  refs=$(git grep -l "$f" -- . ':!scripts/hooks/legacy-route.js' ':!tools/gates' ':!crates' ":!scripts/hooks/$f" ':!tests' | paste -sd, -)
  if [ -n "$refs" ]; then
    kept="$kept $f<-[$refs]"
  else
    unexplained="$unexplained $f"
  fi
done
if [ -z "$unexplained" ]; then
  report c_js_entries ok "deleted or externally referenced:${kept:- all deleted}"
else
  report c_js_entries bad "unreferenced but still present:$unexplained"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report d_clippy ok "clippy -D warnings exit 0"
else
  report d_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report e_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t2b-nextest.log"
  report e_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t2b-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  pattern='hooks\.json|session-end|pre-compact|evaluate-session|llm-summary|transcript-context|legacy-route|ecc-hook-command'
  files=$(grep -rlE "$pattern" tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report f_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t2b-tests.log"
    report f_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t2b-tests.log"
  fi
else
  report f_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

exit $fail
