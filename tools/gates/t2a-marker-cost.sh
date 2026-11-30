#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t2a-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

reg=crates/ecc-hook/src/registry.rs
native=0
not_native=""
for id in session:end:marker stop:cost-tracker; do
  if perl -0ne "exit(/\"\Q$id\E\",\s*Route::Native\(/ ? 0 : 1)" "$reg"; then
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

unexplained=""
summary=""
for f in session-end-marker.js cost-tracker.js; do
  if [ ! -e "scripts/hooks/$f" ]; then
    summary="$summary $f=deleted"
    continue
  fi
  refs=$(git grep -l "$f" -- . ':!scripts/hooks/legacy-route.js' ':!crates' ':!docs' ':!*.md' | grep -v "^scripts/hooks/$f$" | paste -sd, -)
  if grep -q "scripts/hooks/$f" scripts/hooks/legacy-route.js; then
    unexplained="$unexplained $f(still in legacy-route ROUTES)"
  elif [ -n "$refs" ]; then
    summary="$summary $f=kept(refs:$refs)"
  else
    unexplained="$unexplained $f(no external refs)"
  fi
done
if [ -z "$unexplained" ]; then
  report b_js_entry ok "$summary"
else
  report b_js_entry bad "$unexplained;$summary"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report c_clippy ok "clippy -D warnings exit 0"
else
  report c_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report d_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t2a-nextest.log"
  report d_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t2a-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  pattern='hooks\.json|cost-tracker|session-end-marker|observer-session|legacy-route|ecc-hook-command|stop-hooks-stdout'
  files=$(grep -rlE "$pattern" tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report e_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t2a-tests.log"
    report e_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t2a-tests.log"
  fi
else
  report e_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

exit $fail
