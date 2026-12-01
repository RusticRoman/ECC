#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t3b-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

reg=crates/ecc-hook/src/registry.rs
ids="pre:observe:continuous-learning post:skill:track user-prompt:context-gate session-start:plan-canvas-sessions stop:plan-canvas-pending"
not_native=""
in_legacy=""
for id in $ids; do
  ID="$id" perl -0ne 'exit(/"\Q$ENV{ID}\E",\s*(route: )?Route::Native\(/ ? 0 : 1)' "$reg" || not_native="$not_native $id"
  grep -q "'$id'" scripts/hooks/legacy-route.js && in_legacy="$in_legacy $id"
done
if [ -z "$not_native" ]; then
  report a_native_route ok "5/5 ids Route::Native"
else
  report a_native_route bad "not native:$not_native"
fi
if [ -z "$in_legacy" ]; then
  report a_legacy_route ok "0 ids left in legacy-route.js ROUTES"
else
  report a_legacy_route bad "still in legacy-route.js:$in_legacy"
fi

refs=".cursor/hooks hooks/codex-hooks.json hooks/qoder-hooks.json hooks/memory-persistence/hooks.json scripts/harness-audit.js scripts/hooks/posttooluse-dispatcher.js .opencode/plugins .pi/extensions manifests/install-assets scaffolds"
unexplained=""
summary=""
for f in observe-runner.js skill-run-tracker.js context-gate.js plan-canvas-sessions.js plan-canvas-pending.js; do
  if [ -e "scripts/hooks/$f" ]; then
    n=$(grep -rl "$f" $refs 2>/dev/null | wc -l | tr -d ' ')
    summary="$summary $f:kept($n external refs)"
    [ "$n" = 0 ] && unexplained="$unexplained $f"
  else
    summary="$summary $f:deleted"
  fi
done
if [ -z "$unexplained" ]; then
  report b_js_entry ok "$summary"
else
  report b_js_entry bad "kept without external reference:$unexplained"
fi

stale=""
for t in tests/hooks/context-gate.test.js tests/hooks/context-gate-ownership.test.js tests/hooks/plan-canvas-sessions-hook.test.js tests/hooks/plan-canvas-pending-hook.test.js; do
  [ -e "$t" ] && stale="$stale $t"
done
rust_tests=0
for t in observe_runner skill_run_tracker context_gate plan_canvas_sessions plan_canvas_pending; do
  [ -f "crates/ecc-hook/tests/$t.rs" ] && rust_tests=$((rust_tests + 1))
done
if [ -z "$stale" ] && [ "$rust_tests" = 5 ]; then
  report b_tests ok "replaced JS tests deleted, $rust_tests/5 Rust test files"
else
  report b_tests bad "stale JS tests:${stale:- none}; rust test files $rust_tests/5"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report c_clippy ok "clippy -D warnings exit 0"
else
  report c_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report d_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t3b-nextest.log"
  report d_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t3b-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  pattern='hooks\.json|legacy-route|ecc-hook-command|observe-runner|skill-run-tracker|context-gate|plan-canvas|ui-canvas|claude-config-dir-routing'
  files=$(grep -rlE "$pattern" tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report e_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t3b-tests.log"
    report e_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t3b-tests.log"
  fi
else
  report e_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

exit $fail
