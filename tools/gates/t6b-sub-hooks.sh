#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t6b-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

score=$(sh tools/gates/rust-hooks-score.sh)
js=$(echo "$score" | sed -n 's/.*js_sub_hooks=\([0-9]*\).*/\1/p')
if [ "$js" = 0 ]; then
  report a_js_sub_hooks ok "js_sub_hooks=$js ($score)"
else
  report a_js_sub_hooks bad "js_sub_hooks=$js ($score)"
fi

shim=crates/ecc-hook/src/common/js_hooks.rs
users=$(grep -rl 'js_hooks' crates/ecc-hook/src | paste -sd, -)
if [ ! -e "$shim" ] && [ -z "$users" ]; then
  report b_js_shim_removed ok "$shim gone, 0 references"
else
  report b_js_shim_removed bad "present=$([ -e "$shim" ] && echo yes || echo no) refs=[$users]"
fi

native=0
missing=""
for id in post:hookify-runtime post:session-activity-tracker post:ecc-metrics-bridge post:ecc-context-monitor; do
  if perl -0ne "exit(/\"\Q$id\E\"[^)]*Runner::Native\(/s ? 0 : 1)" crates/ecc-hook/src/hooks/posttooluse_dispatcher.rs; then
    native=$((native + 1))
  else
    missing="$missing $id"
  fi
done
if grep -q 'run_batch\|COMMAND_LOG' crates/ecc-hook/src/hooks/post_bash.rs; then
  missing="$missing post:bash:command-log"
fi
if [ -z "$missing" ]; then
  report c_native_rows ok "$native/4 dispatcher rows Runner::Native, post_bash command-log native"
else
  report c_native_rows bad "not native:$missing"
fi

entries="post-bash-command-log.js session-activity-tracker.js ecc-metrics-bridge.js ecc-context-monitor.js hookify-runtime.js"
kept=0
deleted=0
orphans=""
for f in $entries; do
  if [ -e "scripts/hooks/$f" ]; then
    refs=$(git grep -l "$f" -- . ':!tools/gates' ':!crates' ":!scripts/hooks/$f" ':!docs/rust-hooks' | paste -sd, -)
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
  report d_js_entries ok "$deleted deleted, $kept kept with referencers listed above"
else
  report d_js_entries bad "unreferenced but still present:$orphans"
fi

tests=""
count=0
for t in session_activity_tracker ecc_metrics_bridge ecc_context_monitor command_log; do
  rt=crates/ecc-hook/tests/$t.rs
  if [ -e "$rt" ]; then
    count=$((count + $(grep -c '#\[test\]' "$rt")))
  else
    tests="$tests $t"
  fi
done
if [ -z "$tests" ]; then
  report e_rust_tests ok "$count Rust tests across 4 files"
else
  report e_rust_tests bad "missing test files:$tests"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report f_clippy ok "clippy -D warnings exit 0"
else
  report f_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report g_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t6b-nextest.log"
  report g_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t6b-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  pattern='posttooluse-dispatcher|bash-hook-dispatcher|post-bash-command-log|command-log|ecc-metrics-bridge|ecc-context-monitor|session-activity-tracker|hookify|session-bridge|session-cost-snapshot'
  files=$(grep -rlE "$pattern" tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report h_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t6b-tests.log"
    report h_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t6b-tests.log"
  fi
else
  report h_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

exit $fail
