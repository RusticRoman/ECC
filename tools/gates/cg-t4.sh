#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=target/cg-t4-gate
mkdir -p "$out"
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

if [ -x bin/ecc-graph ]; then report launcher-exec ok "bin/ecc-graph is executable"; else report launcher-exec bad "bin/ecc-graph missing or not executable"; fi

cargo nextest run -p ecc-graph --test launcher --no-fail-fast >"$out/tests.log" 2>&1
t=launcher_without_binary_prints_hint_and_exits_zero
if grep -Eq "^ *PASS .* ecc-graph::launcher $t\$" "$out/tests.log"; then
  report "$t" ok "nextest PASS"
else
  report "$t" bad "not passing, see $out/tests.log"
fi

plugin="$HOME/.local/share/ecc-plugin"
if [ -x "$plugin/bin/ecc-graph" ] && file "$plugin/target/release/ecc-graph" | grep -q 'Mach-O 64-bit executable arm64'; then
  report install ok "launcher and arm64 binary in $plugin"
else
  report install bad "launcher or arm64 binary missing in $plugin"
fi

if grep -A1 '^\[skills\]' "$HOME/.local/share/ecc-plugin-keep.txt" | grep -qw code-graph; then
  report keep-list ok "code-graph in [skills]"
else
  report keep-list bad "code-graph not in [skills]"
fi

wb="$HOME/source/products/workboard-pilot"
if (cd "$wb" && "$plugin/bin/ecc-graph" defs cost 2>/dev/null) | grep -q 'wb_rules::Prices::cost'; then
  report wb-defs ok "defs cost lists wb_rules::Prices::cost"
else
  report wb-defs bad "defs cost in $wb printed no wb_rules::Prices::cost hit"
fi

exit $fail
