#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t9a-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

for m in code_lexer file_context change_profile readonly_shell metrics; do
  src=crates/ecc-hook/src/gateguard/$m.rs
  t=crates/ecc-hook/tests/gateguard_$m.rs
  if [ -f "$src" ]; then report "a_src_$m" ok "$src"; else report "a_src_$m" bad "$src missing"; fi
  if [ -f "$t" ]; then
    report "b_test_$m" ok "$(grep -c '#\[test\]' "$t") tests in $t"
  else
    report "b_test_$m" bad "$t missing"
  fi
  js=scripts/lib/gateguard-$(echo "$m" | tr _ -).js
  if [ -f "$js" ]; then report "c_js_kept_$m" ok "$js kept for task 10"; else report "c_js_kept_$m" bad "$js deleted"; fi
done

if grep -q '^pub mod gateguard;' crates/ecc-hook/src/lib.rs; then
  report d_lib_mod ok "lib.rs exports gateguard"
else
  report d_lib_mod bad "lib.rs lacks pub mod gateguard"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report e_clippy ok "clean"
else
  report e_clippy bad "$(grep -c '^error' "$out/clippy.log") errors"
fi

if cargo nextest run -p ecc-hook -E 'binary(/^gateguard_/)' >"$out/nextest.log" 2>&1; then
  report f_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -1)"
else
  report f_nextest bad "$(grep -E 'Summary|FAIL' "$out/nextest.log" | head -5 | paste -sd';' -)"
fi

exit $fail
