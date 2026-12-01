#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t10c-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

t=crates/ecc-hook/tests
for f in gateguard_fact_force_2 gateguard_hook_metrics gateguard_batch_message gateguard_scenarios; do
  if [ -e "$t/$f.rs" ]; then
    n=$(cat "$t/$f.rs" $(ls "$t/$f"/*.rs 2>/dev/null) | grep -c '#\[test\]')
    ig=$(cat "$t/$f.rs" $(ls "$t/$f"/*.rs 2>/dev/null) | grep -c '#\[ignore')
    if [ "$n" -gt 0 ]; then
      report "a_rust_tests $f" ok "$n tests, $ig ignored"
    else
      report "a_rust_tests $f" bad "no #[test] in $f"
    fi
  else
    report "a_rust_tests $f" bad "$t/$f.rs missing"
  fi
done

if [ -e "$t/support/gateguard.rs" ] && ! grep -qE '^(pub )?struct Gate\b' "$t"/gateguard_*.rs $(ls "$t"/gateguard_fact_force_2/*.rs 2>/dev/null); then
  report b_shared_helpers ok "Gate helpers live only in tests/support/gateguard.rs"
else
  report b_shared_helpers bad "support/gateguard.rs missing or Gate copied into a test file"
fi

for js in gateguard-fact-force gateguard-batch-message gateguard-scenarios gateguard-metrics; do
  f=tests/hooks/$js.test.js
  if [ -e "$f" ]; then
    refs=$(git grep -l "$js.test" -- . ':!tools/gates' ':!docs/rust-hooks' ":!$f" | paste -sd, -)
    if [ -n "$refs" ]; then
      report "c_js_test $js" ok "kept, referenced by: $refs"
    elif [ "$js" = gateguard-metrics ] && ! grep -qE 'gateguard-fact-force|run-with-flags|spawnSync' "$f"; then
      report "c_js_test $js" ok "kept with lib-level cases only"
    else
      report "c_js_test $js" bad "$f still present and unreferenced"
    fi
  else
    report "c_js_test $js" ok "deleted"
  fi
done

if [ -e scripts/hooks/gateguard-fact-force.js ]; then
  report d_js_entry_kept ok "scripts/hooks/gateguard-fact-force.js kept"
else
  report d_js_entry_kept bad "scripts/hooks/gateguard-fact-force.js was deleted"
fi

if git diff --quiet task-10-base -- crates/ecc-hook/src/gateguard/powershell_destructive.rs; then
  report e_ps_untouched ok "powershell_destructive.rs unchanged"
else
  report e_ps_untouched bad "powershell_destructive.rs edited"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report f_clippy ok "clippy -D warnings exit 0"
else
  report f_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo fmt -p ecc-hook --check >"$out/fmt.log" 2>&1; then
  report g_fmt ok "cargo fmt -p ecc-hook --check exit 0"
else
  report g_fmt bad "$(grep -c '^Diff in' "$out/fmt.log") files need formatting"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report h_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t10c-nextest.log"
  report h_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t10c-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  files=$(grep -rlE 'gateguard' tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
  if [ -z "$files" ]; then
    report i_node_tests ok "no Node tests reference gateguard"
  elif ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report i_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t10c-tests.log"
    report i_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t10c-tests.log"
  fi
else
  report i_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

exit $fail
