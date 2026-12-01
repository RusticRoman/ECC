#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t10a-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

src=crates/ecc-hook/src/gateguard/powershell_destructive.rs
lines=$(wc -l <"$src" | tr -d ' ')
if [ "$lines" -gt 100 ] && ! grep -q 'classify_powershell_destructive_command(_command: &str)' "$src"; then
  report a_port ok "$src has $lines lines, stub replaced"
else
  report a_port bad "$src has $lines lines or still holds the stub"
fi

sigs=0
grep -q '^pub fn classify_powershell_destructive_command(command: &str) -> Vec<String>' "$src" && sigs=$((sigs + 1))
grep -q '^pub fn is_elevated_powershell_command(command: &str) -> bool' "$src" && sigs=$((sigs + 1))
if [ "$sigs" = 2 ]; then
  report b_signatures ok "both public signatures unchanged"
else
  report b_signatures bad "$sigs/2 public signatures match"
fi

rules=$(grep -c "^pub const [A-Z_]*: &str = \"powershell\." "$src")
if [ "$rules" = 13 ]; then
  report c_rule_ids ok "13 rule id consts exported"
else
  report c_rule_ids bad "$rules/13 rule id consts exported"
fi

t=crates/ecc-hook/tests/gateguard_powershell_destructive.rs
js=tests/lib/powershell-destructive-command.test.js
if [ -e "$t" ]; then
  rust_tests=$(grep -c '#\[test\]' "$t")
  js_tests=$(grep -c "^test('" "$js")
  if [ "$rust_tests" -ge "$js_tests" ]; then
    report d_tests ok "$rust_tests Rust tests for $js_tests JS tests"
  else
    report d_tests bad "$rust_tests Rust tests for $js_tests JS tests"
  fi
else
  report d_tests bad "missing $t"
fi

kept=""
for f in scripts/lib/powershell-destructive-command.js "$js"; do
  [ -e "$f" ] || kept="$kept $f"
done
refs=$(grep -rl "powershell-destructive-command" scripts --include='*.js' | grep -v 'powershell-destructive-command.js' | paste -sd' ' -)
if [ -z "$kept" ]; then
  report e_js_kept ok "JS lib and test kept, still required by: ${refs:-none}"
else
  report e_js_kept bad "deleted:$kept"
fi

if cargo fmt -p ecc-hook --check >"$out/fmt.log" 2>&1; then
  report f_fmt ok "cargo fmt -p ecc-hook --check exit 0"
else
  report f_fmt bad "$(grep -c '^Diff in' "$out/fmt.log") diffs"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report g_clippy ok "clippy -D warnings exit 0"
else
  report g_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook -E 'binary(gateguard_powershell_destructive)' >"$out/nextest.log" 2>&1; then
  report h_nextest_ps ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t10a-nextest.log"
  report h_nextest_ps bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t10a-nextest.log"
fi

if cargo nextest run -p ecc-hook >"$out/nextest-all.log" 2>&1; then
  report i_nextest_all ok "$(grep -E 'Summary' "$out/nextest-all.log" | tail -n 1)"
else
  cp "$out/nextest-all.log" "${TMPDIR:-/tmp}/ecc-t10a-nextest-all.log"
  report i_nextest_all bad "$(grep -E 'Summary' "$out/nextest-all.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t10a-nextest-all.log"
fi

if ECC_TEST_ONLY=lib/powershell-destructive-command node tests/run-all.js >"$out/node.log" 2>&1; then
  report j_js_suite ok "$(grep -E 'Passed|Failed' "$out/node.log" | tail -n 2 | tr '\n' ' ')"
else
  cp "$out/node.log" "${TMPDIR:-/tmp}/ecc-t10a-node.log"
  report j_js_suite bad "$(grep -E 'Passed|Failed' "$out/node.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t10a-node.log"
fi

exit $fail
