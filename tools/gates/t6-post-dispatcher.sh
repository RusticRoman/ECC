#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t6-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

ids="post:dispatcher:sync post:dispatcher:async"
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

entries="posttooluse-dispatcher.js bash-hook-dispatcher.js post-bash-dispatcher.js post-bash-command-log.js post-bash-pr-created.js post-bash-build-complete.js quality-gate.js design-quality-check.js post-edit-accumulator.js post-edit-console-warn.js session-activity-tracker.js ecc-metrics-bridge.js ecc-context-monitor.js observe-runner.js skill-run-tracker.js governance-capture.js"
kept=0
deleted=0
orphans=""
for f in $entries; do
  if [ -e "scripts/hooks/$f" ]; then
    refs=$(git grep -l "$f" -- . ':!scripts/hooks/legacy-route.js' ':!tools/gates' ':!crates' ":!scripts/hooks/$f" ':!tests' ':!docs/rust-hooks' | paste -sd, -)
    if [ -n "$refs" ]; then
      kept=$((kept + 1))
      echo "  kept $f: [$refs]"
    else
      orphans="$orphans $f"
    fi
  else
    deleted=$((deleted + 1))
  fi
done
if [ -z "$orphans" ]; then
  report c_js_entries ok "$deleted deleted, $kept kept with referencers listed above"
else
  report c_js_entries bad "unreferenced but still present:$orphans"
fi

rt=crates/ecc-hook/tests/posttooluse_dispatcher.rs
if [ -e "$rt" ]; then
  report d_rust_tests ok "$(grep -c '#\[test\]' "$rt") Rust tests in $rt"
else
  report d_rust_tests bad "$rt missing"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report e_clippy ok "clippy -D warnings exit 0"
else
  report e_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report f_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t6-nextest.log"
  report f_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t6-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  pattern='hooks\.json|legacy-route|ecc-hook-command|posttooluse-dispatcher|bash-hook-dispatcher|quality-gate|design-quality-check|ecc-metrics-bridge|ecc-context-monitor|session-activity-tracker|post:dispatcher'
  files=$(grep -rlE "$pattern" tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report g_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t6-tests.log"
    report g_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t6-tests.log"
  fi
else
  report g_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

exit $fail
