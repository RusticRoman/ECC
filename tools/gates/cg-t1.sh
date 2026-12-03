#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=target/cg-t1-gate
mkdir -p "$out"
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

if cargo clippy -p ecc-graph --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report clippy ok "cargo clippy -p ecc-graph -D warnings exit 0"
else
  report clippy bad "tail: $(tail -n 3 "$out/clippy.log" | tr '\n' ' ')"
fi

cargo nextest run -p ecc-graph --test graph --no-fail-fast >"$out/tests.log" 2>&1
for t in direct_and_trait_calls_resolve nested_fn_and_closure_get_innermost_enclosing \
  same_name_functions_stay_distinct cross_root_ref_shares_symbol \
  owner_is_member_root_not_build_order test_module_defs_marked \
  trait_links_cover_generic_and_foreign_traits shared_file_normalized_and_taken_from_owner; do
  if grep -Eq "^ *PASS .* ecc-graph::graph $t\$" "$out/tests.log"; then
    report "$t" ok "nextest PASS"
  else
    report "$t" bad "not passing, see $out/tests.log"
  fi
done

exit $fail
