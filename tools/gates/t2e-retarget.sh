#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t2e-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

entries="session-start.js session-start-bootstrap.js session-end.js session-end-marker.js evaluate-session.js pre-compact.js cost-tracker.js desktop-notify.js"
present=""
for f in $entries; do
  [ -e "scripts/hooks/$f" ] && present="$present $f"
done
if [ -z "$present" ]; then
  report a_entries_deleted ok "0/8 JS entry files left in scripts/hooks"
else
  report a_entries_deleted bad "still present:$present"
fi

names='session-start(-bootstrap)?\.js|session-end(-marker)?\.js|evaluate-session\.js|pre-compact\.js|cost-tracker\.js|desktop-notify\.js'
git grep -nIE "$names" -- . \
  ':!CHANGELOG*' ':!.pr' ':!docs/security/evidence' ':!docs/stale-pr-salvage-ledger.md' \
  ':!tools/gates' ':!crates' ':!.cursor' ':!scaffolds/cursor' \
  | grep -viE 'cursor' >"$out/refs.txt"
refs=$(wc -l <"$out/refs.txt" | tr -d ' ')
if [ "$refs" = 0 ]; then
  report b_no_live_refs ok "0 live references to deleted entry files"
else
  report b_no_live_refs bad "$refs live references, first: $(head -n 1 "$out/refs.txt" | cut -c1-160)"
fi

adapters=""
for f in .cursor/hooks/stop.js .cursor/hooks/session-start.js .cursor/hooks/session-end.js .cursor/hooks/pre-compact.js .pi/extensions/index.ts hooks/codex-hooks.json hooks/qoder-hooks.json hooks/memory-persistence/hooks.json; do
  grep -qE 'ecc-hook|runNativeHook' "$f" || adapters="$adapters $f"
done
if [ -z "$adapters" ]; then
  report c_adapters_retargeted ok "8/8 harness adapters name bin/ecc-hook"
else
  report c_adapters_retargeted bad "no ecc-hook reference in:$adapters"
fi

libs="instinct-relevance observer-sessions llm-summary project-detect"
orphans=""
for l in $libs; do
  [ -e "scripts/lib/$l.js" ] || continue
  users=$(git grep -lE "lib/$l|\./$l['\"]" -- scripts .cursor .pi .opencode bin ':!crates' | grep -v "scripts/lib/$l.js" | paste -sd, -)
  [ -z "$users" ] && orphans="$orphans $l"
done
if [ -z "$orphans" ]; then
  report d_no_orphan_libs ok "no unreferenced session libs left"
else
  report d_no_orphan_libs bad "unreferenced libs still present:$orphans"
fi

if node scripts/ci/validate-hooks.js >"$out/validate.log" 2>&1; then
  report e_validate_hooks ok "validate-hooks exit 0"
else
  report e_validate_hooks bad "$(tail -n 1 "$out/validate.log")"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  files="hooks/cursor-hook-dispatchers.test.js,hooks/hooks.test.js,hooks/stop-hooks-stdout.test.js,hooks/ecc-metrics-bridge.test.js,integration/hooks.test.js,lib/dry-run.test.js,lib/hook-consent.test.js,lib/serialized-hook-wsl.test.js,pi/pi-extension-adapter.test.js,plugin-manifest.test.js,qoder-plugin.test.js,scripts/install-apply.test.js,scripts/plugin-install-without-node-modules.test.js,scripts/repair.test.js,scripts/harness-audit.test.js,codex-native-hooks.test.js,scripts/codex-hooks.test.js,ci/validators.test.js"
  files=$(printf '%s\n' "$files" | tr ',' '\n' | while read -r f; do [ -f "tests/$f" ] && echo "$f"; done | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report f_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t2e-tests.log"
    report f_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t2e-tests.log"
  fi
else
  report f_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

script=$(node -e 'const s=require("./package.json").scripts||{};process.stdout.write(s["build:opencode"]?"build:opencode":"")')
if [ -z "$script" ]; then
  report g_opencode_build bad "package.json has no build:opencode script"
elif npm run -s "$script" >"$out/opencode.log" 2>&1; then
  report g_opencode_build ok "npm run $script exit 0"
else
  cp "$out/opencode.log" "${TMPDIR:-/tmp}/ecc-t2e-opencode.log"
  report g_opencode_build bad "npm run $script failed, log: ${TMPDIR:-/tmp}/ecc-t2e-opencode.log"
fi

exit $fail
