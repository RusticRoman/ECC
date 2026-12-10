#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
export ECC_GAIN=0
out=target/gain-gates/t3
mkdir -p "$out"
fail=0
report() {
  case "$2" in
    ok) echo "PASS $1: $3" ;;
    skip) echo "SKIP $1: $3" ;;
    *) echo "FAIL $1: $3"; fail=1 ;;
  esac
}

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report clippy ok "cargo clippy -p ecc-hook -D warnings exit 0"
else
  report clippy bad "tail: $(tail -n 3 "$out/clippy.log" | tr '\n' ' ')"
fi

cargo nextest run -p ecc-hook --test gain --no-fail-fast >"$out/tests.log" 2>&1
for t in miss_logged_for_rg_symbol miss_logged_for_rtk_grep miss_logged_for_typed_rg \
  miss_logged_for_fn_form miss_logged_for_call_form miss_logged_after_cd \
  miss_logged_for_git_grep miss_logged_for_grep_tool \
  no_miss_for_unknown_symbol no_miss_for_short_name no_miss_for_non_rust_target \
  no_miss_for_non_identifier_pattern no_miss_for_piped_grep no_miss_for_truncated_input \
  no_miss_without_index no_miss_without_symbols_file no_miss_when_index_stale \
  no_miss_when_file_deleted no_miss_when_new_file_added no_miss_when_last_failure_set \
  no_miss_after_graph_query_in_session miss_logged_when_graph_query_is_old \
  hook_event_written_per_run deny_counts_as_catch exit_2_counts_as_catch \
  stop_block_is_not_a_catch panic_is_not_a_catch truncated_input_is_not_a_catch \
  session_and_project_from_payload missing_cwd_uses_process_cwd \
  ledger_write_failure_keeps_exit_code ledger_holds_no_command_text \
  gain_disabled_writes_nothing dry_run_records_nothing; do
  if grep -Eq "^ *PASS .* ecc-hook::gain $t\$" "$out/tests.log"; then
    report "$t" ok "nextest PASS"
  else
    report "$t" bad "not passing, see $out/tests.log"
  fi
done

if cargo nextest run -p ecc-hook --test posttooluse_dispatcher --no-fail-fast dry_run_has_no_side_effects >"$out/dry_run.log" 2>&1 \
  && grep -Eq "^ *PASS .* dry_run_has_no_side_effects\$" "$out/dry_run.log"; then
  report dry_run_has_no_side_effects ok "nextest PASS"
else
  report dry_run_has_no_side_effects bad "see $out/dry_run.log"
fi

if cargo nextest run -p ecc-hook --no-fail-fast >"$out/ecc-hook.log" 2>&1; then
  report ecc_hook_suite ok "$(grep -Eo '[0-9]+ tests? run: [0-9]+ passed' "$out/ecc-hook.log" | tail -n 1)"
else
  report ecc_hook_suite bad "$(grep -Eo '[0-9]+ tests? run: [0-9]+ passed.*' "$out/ecc-hook.log" | tail -n 1), see $out/ecc-hook.log"
fi

n=$(grep -c 'ecc_gain::record' crates/ecc-hook/src/dispatch.rs crates/ecc-hook/src/hooks/gain_miss.rs 2>/dev/null | awk -F: '$2 > 0' | wc -l | tr -d ' ')
if [ "$n" = 2 ]; then
  report writers ok "ecc_gain::record in dispatch.rs and gain_miss.rs"
else
  report writers bad "ecc_gain::record found in $n of 2 files"
fi

if grep -q 'sub("post:grep:gain-miss"\|"post:grep:gain-miss",' crates/ecc-hook/src/hooks/posttooluse_dispatcher.rs \
  && grep -q 'ASYNC_HOOKS: \[SubHook; 5\]' crates/ecc-hook/src/hooks/posttooluse_dispatcher.rs; then
  report grep_sub_hook ok "ASYNC_HOOKS has 5 entries including post:grep:gain-miss"
else
  report grep_sub_hook bad "post:grep:gain-miss not registered in ASYNC_HOOKS"
fi

exit $fail
