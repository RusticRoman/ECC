#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=target/cg-t2-gate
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

if [ -x crates/ecc-graph/tests/fixtures/fake-ra.sh ]; then
  report fake-ra ok "stub indexer is executable"
else
  report fake-ra bad "crates/ecc-graph/tests/fixtures/fake-ra.sh missing or not executable"
fi

cargo nextest run -p ecc-graph --test index --no-fail-fast >"$out/tests.log" 2>&1
for t in discover_finds_workspace_and_standalone index_writes_manifest_and_exclude \
  shared_file_edit_makes_every_indexing_root_stale new_and_deleted_files_make_root_stale \
  stale_query_starts_one_rebuild dead_pid_lock_taken_over \
  racing_takeover_of_dead_lock_starts_one_rebuild \
  failed_rebuild_keeps_old_index_and_backs_off missing_root_reported; do
  if grep -Eq "^ *PASS .* ecc-graph::index $t\$" "$out/tests.log"; then
    report "$t" ok "nextest PASS"
  else
    report "$t" bad "not passing, see $out/tests.log"
  fi
done

if grep -q "path-dependency" crates/ecc-graph/NOTES.md; then
  report notes ok "NOTES.md records the path-dependency manifest rule"
else
  report notes bad "NOTES.md lacks the path-dependency manifest rule"
fi

exit $fail
