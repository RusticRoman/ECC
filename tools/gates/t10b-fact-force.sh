#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t10b-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

reg=crates/ecc-hook/src/registry.rs
for id in pre:edit-write:gateguard-fact-force pre:powershell:gateguard-fact-force; do
  if perl -0ne "exit(/\"\Q$id\E\",\s*Route::Native\(/ ? 0 : 1)" "$reg"; then
    report "a_native_route $id" ok "Route::Native"
  else
    report "a_native_route $id" bad "not Route::Native"
  fi
  if grep -q "'$id':" scripts/hooks/legacy-route.js; then
    report "b_legacy_route $id" bad "still in legacy-route.js ROUTES"
  else
    report "b_legacy_route $id" ok "not in legacy-route.js ROUTES"
  fi
done

node_rows=$(grep -c 'Route::Node("scripts/hooks/gateguard-fact-force.js")' "$reg")
if [ "$node_rows" -eq 0 ]; then
  report c_no_node_rows ok "0 registry rows route to gateguard-fact-force.js"
else
  report c_no_node_rows bad "$node_rows registry rows route to gateguard-fact-force.js"
fi

bridges=$(grep -lE 'node.*-e|gateguard-fact-force\.js|POWERSHELL_BRIDGE' crates/ecc-hook/src/hooks/pre_bash.rs crates/ecc-hook/src/hooks/governance_capture.rs 2>/dev/null | paste -sd, -)
if [ -z "$bridges" ]; then
  report d_bridges_removed ok "pre_bash.rs and governance_capture.rs have no node -e bridge"
else
  report d_bridges_removed bad "bridge still present in: $bridges"
fi

if [ -e crates/ecc-hook/src/hooks/gateguard_fact_force.rs ] || [ -e crates/ecc-hook/src/hooks/gateguard_fact_force/mod.rs ]; then
  report e_native_module ok "hooks/gateguard_fact_force present"
else
  report e_native_module bad "hooks/gateguard_fact_force missing"
fi

f=scripts/hooks/gateguard-fact-force.js
if [ -e "$f" ]; then
  refs=$(git grep -l "gateguard-fact-force" -- . ':!scripts/hooks/legacy-route.js' ':!tools/gates' ':!crates' ":!$f" ':!docs/rust-hooks' | paste -sd, -)
  if [ -n "$refs" ]; then
    report f_js_entry ok "kept, referenced by: $refs"
  else
    report f_js_entry bad "$f unreferenced but still present"
  fi
else
  report f_js_entry ok "$f deleted"
fi

rt=crates/ecc-hook/tests/gateguard_fact_force.rs
if [ -e "$rt" ]; then
  n=$(grep -c '#\[test\]' "$rt")
  ig=$(grep -c 'needs task 10a' "$rt")
  if [ "$n" -ge 100 ]; then
    report g_rust_tests ok "$n Rust tests, $ig ignored pending task 10a"
  else
    report g_rust_tests bad "only $n Rust tests in $rt"
  fi
else
  report g_rust_tests bad "$rt missing"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report h_clippy ok "clippy -D warnings exit 0"
else
  report h_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo fmt -p ecc-hook --check >"$out/fmt.log" 2>&1; then
  report i_fmt ok "cargo fmt -p ecc-hook --check exit 0"
else
  report i_fmt bad "$(grep -c '^Diff in' "$out/fmt.log") files need formatting"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report j_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t10b-nextest.log"
  report j_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t10b-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  pattern='hooks\.json|gateguard|governance-capture|pre:bash:dispatcher|legacy-route|ecc-hook-command'
  files=$(grep -rlE "$pattern" tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report k_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t10b-tests.log"
    report k_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t10b-tests.log"
  fi
else
  report k_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

exit $fail
