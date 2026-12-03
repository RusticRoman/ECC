#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=target/cg-t3-gate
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

cargo nextest run -p ecc-graph --test query --no-fail-fast >"$out/tests.log" 2>&1
for t in callers_of_impl_split_direct_and_via_trait callers_of_trait_method_list_impls \
  bare_name_ambiguous_lists_both qualified_path_resolves_one file_line_picks_innermost \
  impact_depth_marks_tests output_lines_sorted_with_two_spaces no_roots_and_not_git_messages \
  json_has_status_and_hits impl_under_two_traits_reaches_callers_through_both \
  impact_depth_two_through_trait_call impact_on_trait_method_lists_impls \
  callers_of_trait_method_skip_impl_call_sites no_index_starts_rebuild_and_exits_2; do
  if grep -Eq "^ *PASS .* ecc-graph::query $t\$" "$out/tests.log"; then
    report "$t" ok "nextest PASS"
  else
    report "$t" bad "not passing, see $out/tests.log"
  fi
done

bin="$PWD/target/release/ecc-graph"
log="$PWD/$out/wb.log"
wb="$HOME/source/products/workboard-pilot"
if cargo build --release -p ecc-graph >"$out/build.log" 2>&1 && [ -d "$wb/.ecc-graph" ]; then
  start=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
  (cd "$wb" && "$bin" callers wb_rules::Prices::cost >"$log" 2>&1)
  code=$?
  end=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
  secs=$(echo "$end - $start" | bc)
  if [ "$code" -eq 0 ] && [ "$(echo "$secs < 1" | bc)" -eq 1 ]; then
    report wb-latency ok "callers wb_rules::Prices::cost in ${secs} s"
  else
    report wb-latency bad "exit $code in ${secs} s, see $out/wb.log"
  fi
else
  report wb-latency bad "build failed or $wb has no .ecc-graph"
fi

exit $fail
