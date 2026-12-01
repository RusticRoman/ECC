#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t11b-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

score=$(sh tools/gates/rust-hooks-score.sh)
case $score in
  node_routed=0\ *\ js_sub_hooks=0\ js_hook_lines=0) report a_score ok "$score" ;;
  *) report a_score bad "$score" ;;
esac

deleted="legacy-route run-with-flags check-hook-enabled plugin-hook-bootstrap lifecycle-hook-bootstrap
hook-input-limits hook-watchdog pretooluse-visible-output context-prompt-suggestions
context-suggestion-clock gateguard-heredoc node_fallback"
pattern=$(printf '%s\n' $deleted | paste -sd'|' -)
pattern="$pattern|gateguard-fact-force\\.js|scripts/hooks/(hook-input|ecc-statusline|insaits-security|cursor-session-env|antigravity-hook-bridge|context-routing-index)"
for lib in change-profile code-lexer file-context metrics readonly-shell search-evidence search-filters state target-class turn-scan; do
  [ -e "scripts/lib/gateguard-$lib.js" ] || pattern="$pattern|lib/gateguard-$lib"
done
present=""
for f in $deleted; do
  for ext in js sh; do
    [ -e "scripts/hooks/$f.$ext" ] && present="$present scripts/hooks/$f.$ext"
  done
done
[ -e crates/ecc-hook/src/node_fallback.rs ] && present="$present node_fallback.rs"
[ -n "$(ls -A scripts/hooks 2>/dev/null)" ] && present="$present scripts/hooks/*"
git grep -lE "$pattern" -- . ':!docs/releases' ':!docs/security/evidence' ':!CHANGELOG*' ':!docs/rust-hooks/PLAN.md' ':!tools/gates/t11b-cleanup.sh' >"$out/refs.txt" 2>/dev/null
refs=$(paste -sd, - <"$out/refs.txt")
if [ -z "$present" ] && [ -z "$refs" ]; then
  report b_no_deleted_refs ok "deleted files absent and unreferenced outside release history"
else
  report b_no_deleted_refs bad "present:[$present] referenced in:[$refs]"
fi

moved=""
for f in ecc-statusline.js insaits-security-wrapper.js insaits-security-monitor.py cursor-session-env.js antigravity-hook-bridge.js context-routing-index.js; do
  [ -f "scripts/tools/$f" ] || moved="$moved $f"
done
if [ -z "$moved" ]; then
  report c_tools_moved ok "6 tools live in scripts/tools"
else
  report c_tools_moved bad "missing in scripts/tools:$moved"
fi

nodes=$(grep -rE 'Route::Node|node_fallback|RUN_WITH_FLAGS' crates/ecc-hook/src | wc -l | tr -d ' ')
if [ "$nodes" -eq 0 ]; then
  report d_no_node_route ok "no Route::Node, node_fallback or RUN_WITH_FLAGS in crates/ecc-hook/src"
else
  report d_no_node_route bad "$nodes matches"
fi

mkdir -p "$out/copy/bin"
cp bin/ecc-hook "$out/copy/bin/ecc-hook"
printf '{}' | env -u CLAUDE_PLUGIN_ROOT sh "$out/copy/bin/ecc-hook" session:start >"$out/launch.out" 2>"$out/launch.err"
code=$?
hint='[ecc-hook] native binary missing; run: cargo build --release -p ecc-hook'
if [ "$code" -eq 0 ] && [ ! -s "$out/launch.out" ] && [ "$(cat "$out/launch.err")" = "$hint" ]; then
  report e_launcher_hint ok "exit 0, empty stdout, one hint line"
else
  report e_launcher_hint bad "exit $code stdout=$(head -c 80 "$out/launch.out") stderr=$(head -c 160 "$out/launch.err")"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report f_clippy ok "clippy -D warnings exit 0"
else
  report f_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report g_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t11b-nextest.log"
  report g_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t11b-nextest.log"
fi

if node scripts/ci/validate-hooks.js >"$out/validate.log" 2>&1; then
  report h_validate_hooks ok "$(tail -n 1 "$out/validate.log")"
else
  report h_validate_hooks bad "$(tail -n 3 "$out/validate.log" | tr '\n' ' ')"
fi

want=$(node -e 'console.log(require("./scripts/lib/context-pack-registry").loadContextRegistry({repoRoot:process.cwd()}).registryDigest)' 2>/dev/null)
have=$(node -e 'console.log(require("./manifests/context-packs/skill-triggers@1.json").registryDigest)' 2>/dev/null)
if [ -n "$want" ] && [ "$want" = "$have" ]; then
  report i_registry_digest ok "$have"
else
  report i_registry_digest bad "manifest $have, computed $want"
fi

bad_gates=""
for g in tools/gates/t*.sh; do
  sh -n "$g" 2>/dev/null || bad_gates="$bad_gates $g"
done
if [ -z "$bad_gates" ]; then
  report j_gates_parse ok "$(ls tools/gates/t*.sh | wc -l | tr -d ' ') gate scripts parse"
else
  report j_gates_parse bad "syntax errors:$bad_gates"
fi

exit $fail
