#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t2d-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

src=crates/ecc-hook/src
baseline=8496

if [ -f "$src/common/mod.rs" ] && grep -q '^pub mod common;' "$src/lib.rs"; then
  report a_common_module ok "$src/common/mod.rs present and wired in lib.rs"
else
  report a_common_module bad "common module missing or not declared in lib.rs"
fi

merged="homunculus_dir sha256_hex compute_project_id normalize_remote_url normalize_remote strip_remote_credentials strip_credentials ensure_dir date_parse js_date_parse parse_iso days_from_civil civil_from_days local_offset_ms js_trim is_js_space sanitize_session_id run_git git_output git node_error iso_now utf16_prefix utf16_len utf16_suffix js_parse_int now_ms mtime_ms read_file pick_root_project_id resolve_project_context resolve_project_root main_worktree main_worktree_root is_safe_project_id last_seen entry_id canonical_root canonical_project_root repo_identity project_name hook_session_id resolve_hook_session_id truthy js_truthy env_value non_empty os_home normalize_path strip_ansi"
left=""
for name in $merged; do
  hits=$(grep -lE "^\s*(pub(\([a-z]+\))? )?fn $name\b" "$src"/hooks/*.rs 2>/dev/null | xargs -n1 basename 2>/dev/null | paste -sd, -)
  [ -n "$hits" ] && left="$left $name[$hits]"
done
if [ -z "$left" ]; then
  report b_helpers_moved ok "0 merged helpers still defined under $src/hooks"
else
  report b_helpers_moved bad "still defined in hooks:$left"
fi

dupes=$(python3 - "$src"/hooks/*.rs <<'PY'
import re, sys, collections
seen = collections.defaultdict(set)
for f in sys.argv[1:]:
    lines = open(f).read().split('\n')
    i = 0
    while i < len(lines):
        m = re.match(r'^(\s*)(pub(\([a-z]+\))? )?fn (\w+)', lines[i])
        if m and not lines[i].rstrip().endswith(';'):
            ind, j = m.group(1), i
            while j < len(lines) and lines[j] != ind + '}':
                j += 1
            body = '\n'.join(lines[i:j + 1])
            if j - i + 1 > 2:
                seen[re.sub(r'\s+', '', body[body.find('{'):])].add(f.split('/')[-1] + ':' + m.group(4))
            i = j
        i += 1
print(' '.join('/'.join(sorted(v)) for v in seen.values() if len({x.split(':')[0] for x in v}) > 1))
PY
)
if [ -z "$dupes" ]; then
  report c_no_duplicate_bodies ok "no function body repeated across $src/hooks/*.rs"
else
  report c_no_duplicate_bodies bad "$dupes"
fi

if cargo fmt -p ecc-hook --check >"$out/fmt.log" 2>&1; then
  report d_fmt ok "cargo fmt -p ecc-hook --check exit 0"
else
  report d_fmt bad "$(grep -c '^Diff in' "$out/fmt.log") files need fmt"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report e_clippy ok "clippy -D warnings exit 0"
else
  report e_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report f_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t2d-nextest.log"
  report f_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t2d-nextest.log"
fi

lines=$(find "$src" -name '*.rs' -exec cat {} + | wc -l | tr -d ' ')
if [ "$lines" -lt "$baseline" ]; then
  report g_line_count ok "$src $baseline -> $lines lines ($((lines - baseline)))"
else
  report g_line_count bad "$src $baseline -> $lines lines, not reduced"
fi

exit $fail
