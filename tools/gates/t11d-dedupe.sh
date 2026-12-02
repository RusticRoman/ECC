#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t11d-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

crate=crates/ecc-hook
src=$crate/src
tests=$crate/tests
baseline=34742
skip=gateguard_fact_force

rs() { find "$src" -name '*.rs' -not -path "*/$skip/*"; }

waits=$(rs | grep -v "$src/common/spawn.rs" | xargs grep -lE 'try_wait|fn wait_until|fn spawn_sync|fn run_command' | tr '\n' ' ')
defs=$(rs | xargs grep -hE '^\s*pub fn (run_command|run_captured)\b' | wc -l | tr -d ' ')
if [ -z "$waits" ] && [ "$defs" -eq 2 ]; then
  report a_one_spawn_helper ok "run_command and run_captured only in common/spawn.rs, no other wait loops"
else
  report a_one_spawn_helper bad "other spawn/wait code in: ${waits:-none}; helper defs=$defs"
fi

flagdefs=$(rs | grep -v "$src/common/" | xargs grep -nE 'fn (is_truthy_flag|parse_boolean|is_enabled_env|allow_tracked_rules|truthy_env)\b|"1" \| "true"|"false"[^]]*\]\.contains' | tr '\n' ' ')
if [ -z "$flagdefs" ]; then
  report b_one_env_flag_parser ok "no env truthy/falsy parsing outside common/"
else
  report b_one_env_flag_parser bad "$flagdefs"
fi

segs=$(rs | xargs grep -lE '^\s*pub fn quote_aware_segments\b' | wc -l | tr -d ' ')
basenames=$(rs | xargs grep -nE '^\s*fn (basename|base_name)\b' | tr '\n' ' ')
readers=$(rs | xargs grep -nE '^\s*(pub )?fn read_json\b' | wc -l | tr -d ' ')
if [ "$segs" -eq 1 ] && [ -z "$basenames" ] && [ "$readers" -le 2 ]; then
  report c_one_segmenter_basename_reader ok "quote_aware_segments in $segs file, no local basename fns, read_json defs=$readers"
else
  report c_one_segmenter_basename_reader bad "quote_aware_segments files=$segs basenames=[$basenames] read_json defs=$readers"
fi

dupes=$(rs | python3 -c '
import re, sys, collections
seen = collections.defaultdict(set)
for f in sys.stdin.read().split():
    lines = open(f).read().split("\n")
    i = 0
    while i < len(lines):
        m = re.match(r"^(\s*)(pub(\([a-z]+\))? )?fn (\w+)", lines[i])
        if m and not lines[i].rstrip().endswith(";"):
            ind, j = m.group(1), i
            while j < len(lines) and lines[j] != ind + "}":
                j += 1
            body = "\n".join(lines[i:j + 1])
            if j - i + 1 > 2:
                seen[re.sub(r"\s+", "", body[body.find("{"):])].add(f + ":" + m.group(4))
            i = j
        i += 1
print(" ".join("/".join(sorted(v)) for v in seen.values() if len({x.split(":")[0] for x in v}) > 1))
')
if [ -z "$dupes" ]; then
  report d_no_duplicate_bodies ok "no function body repeated across files in $src (minus $skip)"
else
  report d_no_duplicate_bodies bad "$dupes"
fi

missing=""
for t in \
  "$tests/lock.rs:stale_recovery_guard_is_removed" \
  "$tests/plan_canvas_pending.rs:sessions_file_is_not_rewritten_while_locked" \
  "$tests/observe_runner.rs:hanging_shell_probe_times_out" \
  "$tests/mcp_health_check.rs:post_hook_id_selects_post_failure_path" \
  "$tests/input.rs:lone_surrogate_input_parses_like_json_parse"; do
  file=${t%%:*}; name=${t##*:}
  grep -q "fn $name\b" "$file" 2>/dev/null || missing="$missing $name"
done
if [ -z "$missing" ]; then
  report e_defect_tests_present ok "5 defect regression tests present"
else
  report e_defect_tests_present bad "missing:$missing"
fi

doc=docs/security/ecc-039-powershell-gateguard-plan.md
if ! grep -q 'governance-capture.test.js' "$doc" && grep -q 'cargo nextest run -p ecc-hook --test governance_capture' "$doc"; then
  report f_doc_test_reference ok "$doc points at the Rust governance_capture test"
else
  report f_doc_test_reference bad "$doc still names the deleted JS test or lacks the Rust one"
fi

if cargo fmt -p ecc-hook --check >"$out/fmt.log" 2>&1; then
  report g_fmt ok "cargo fmt -p ecc-hook --check exit 0"
else
  report g_fmt bad "$(grep -c '^Diff in' "$out/fmt.log") files need fmt"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report h_clippy ok "clippy -D warnings exit 0"
else
  report h_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report i_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t11d-nextest.log"
  report i_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t11d-nextest.log"
fi

lines=$(rs | xargs cat | wc -l | tr -d ' ')
if [ "$lines" -lt "$baseline" ]; then
  report j_line_count ok "$src (minus $skip) $baseline -> $lines lines ($((lines - baseline)))"
else
  report j_line_count bad "$src (minus $skip) $baseline -> $lines lines, not reduced"
fi

exit $fail
