#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t3c-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

crate=crates/ecc-hook
src=$crate/src
baseline=16691

if [ ! -e "$src/common/transcript_context.rs" ] && ! grep -q 'transcript_context' -r "$src"; then
  report a_one_transcript_module ok "common/transcript_context.rs gone, no references"
else
  report a_one_transcript_module bad "transcript_context still present or referenced"
fi

merged="format_window_label read_latest_context_tokens resolve_context_window resolve_pct resolve_gate_mode gate_mode is_safe_integer en_us usage_tokens extract_usage_tokens env_number positive_safe_int known_family_match is_known_family_match"
multi=""
for name in $merged; do
  n=$(grep -rhE "^\s*(pub(\([a-z]+\))? )?fn $name\b" "$src" | wc -l | tr -d ' ')
  [ "$n" -gt 1 ] && multi="$multi $name=$n"
done
if [ -z "$multi" ]; then
  report b_merged_defined_once ok "each merged helper defined at most once under $src"
else
  report b_merged_defined_once bad "defined more than once:$multi"
fi

dupes=$(find "$src" -name '*.rs' | python3 -c '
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
  report c_no_duplicate_bodies ok "no function body repeated across files in $src"
else
  report c_no_duplicate_bodies bad "$dupes"
fi

paths=$(grep -l 'support/native.rs' "$crate"/tests/*.rs 2>/dev/null | wc -l | tr -d ' ')
if [ ! -e "$crate/tests/support/native.rs" ] && [ "$paths" -eq 0 ]; then
  report d_one_test_support ok "tests/support/native.rs gone, 0 #[path] lines"
else
  report d_one_test_support bad "native.rs present or $paths files still use #[path]"
fi

if cargo fmt -p ecc-hook --check >"$out/fmt.log" 2>&1; then
  report e_fmt ok "cargo fmt -p ecc-hook --check exit 0"
else
  report e_fmt bad "$(grep -c '^Diff in' "$out/fmt.log") files need fmt"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report f_clippy ok "clippy -D warnings exit 0"
else
  report f_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report g_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t3c-nextest.log"
  report g_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t3c-nextest.log"
fi

lines=$(find "$crate" -name '*.rs' -not -path '*/target/*' -exec cat {} + | wc -l | tr -d ' ')
if [ "$lines" -lt "$baseline" ]; then
  report h_line_count ok "$crate $baseline -> $lines lines ($((lines - baseline)))"
else
  report h_line_count bad "$crate $baseline -> $lines lines, not reduced"
fi

exit $fail
