#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
export ECC_GAIN=0
out=target/gain-gates/t1
mkdir -p "$out"
fail=0
report() {
  case "$2" in
    ok) echo "PASS $1: $3" ;;
    skip) echo "SKIP $1: $3" ;;
    *) echo "FAIL $1: $3"; fail=1 ;;
  esac
}

if cargo clippy -p ecc-gain -p ecc-hook -p ecc-graph --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report clippy ok "cargo clippy -p ecc-gain -p ecc-hook -p ecc-graph -D warnings exit 0"
else
  report clippy bad "tail: $(tail -n 3 "$out/clippy.log" | tr '\n' ' ')"
fi

cargo nextest run -p ecc-gain --test ledger --no-fail-fast >"$out/tests.log" 2>&1
for t in append_writes_one_line_mode_600 append_rotates_at_max_bytes \
  rotation_race_keeps_rotated_file concurrent_appends_stay_whole read_skips_bad_lines \
  read_skips_unknown_version read_takes_rotated_first ledger_path_rules write_path_rules \
  session_id_order recent_graph_query_window record_routes_hook_events \
  record_error_is_one_stderr_line project_of_resolves_symlink project_of_worktree_is_main_repo \
  project_of_without_git_is_cwd tokens_of_divides_by_four rates_opus55; do
  if grep -Eq "^ *PASS .* ecc-gain::ledger $t\$" "$out/tests.log"; then
    report "$t" ok "nextest PASS"
  else
    report "$t" bad "not passing, see $out/tests.log"
  fi
done

cargo nextest run -p ecc-gain --test ledger --run-ignored only --success-output immediate append_p95_under_1ms >"$out/p95.log" 2>&1
if grep -Eq "^ *PASS .* ecc-gain::ledger append_p95_under_1ms\$" "$out/p95.log"; then
  report append_p95_under_1ms ok "$(grep -Eo 'p95 [0-9]+ us' "$out/p95.log" | head -n 1)"
else
  report append_p95_under_1ms bad "not passing, see $out/p95.log"
fi

if cargo nextest run -p ecc-hook --test cost_tracker --no-fail-fast >"$out/cost_tracker.log" 2>&1; then
  report cost_tracker ok "$(grep -Eo '[0-9]+ tests? run: [0-9]+ passed' "$out/cost_tracker.log" | tail -n 1)"
else
  report cost_tracker bad "see $out/cost_tracker.log"
fi

if grep -Eq '^ECC_GAIN *= *\{ *value *= *"0", *force *= *true *\}' .cargo/config.toml 2>/dev/null; then
  report cargo_config ok ".cargo/config.toml sets ECC_GAIN=0 force"
else
  report cargo_config bad ".cargo/config.toml lacks ECC_GAIN = { value = \"0\", force = true }"
fi

if rustup target list --installed 2>/dev/null | grep -qx x86_64-pc-windows-gnu; then
  if cargo check -p ecc-gain --target x86_64-pc-windows-gnu >"$out/windows.log" 2>&1; then
    report windows_check ok "cargo check -p ecc-gain --target x86_64-pc-windows-gnu exit 0"
  else
    report windows_check bad "tail: $(tail -n 3 "$out/windows.log" | tr '\n' ' ')"
  fi
else
  report windows_check skip "x86_64-pc-windows-gnu not installed on $(hostname -s)"
fi

exit $fail
