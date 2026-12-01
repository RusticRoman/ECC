#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t11a-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

deleted="auto-tmux-dev bash-hook-dispatcher block-no-verify check-console-log config-protection
design-quality-check doc-file-warning ecc-context-monitor ecc-metrics-bridge governance-capture
hookify-frontmatter hookify-runtime observe-runner post-bash-build-complete post-bash-command-log
post-bash-dispatcher post-bash-pr-created post-edit-accumulator post-edit-console-warn
post-edit-format post-edit-typecheck posttooluse-dispatcher pre-bash-commit-quality
pre-bash-dev-server-block pre-bash-git-push-reminder pre-bash-tmux-reminder pre-write-doc-warn
quality-gate session-activity-tracker skill-run-tracker stop-format-typecheck suggest-compact"

present=""
for f in $deleted; do
  [ -e "scripts/hooks/$f.js" ] && present="$present $f"
done
[ -e scripts/hooks/lib/shell-scan.js ] && present="$present lib/shell-scan"
if [ -z "$present" ]; then
  report a_js_deleted ok "$(echo $deleted | wc -w | tr -d ' ') hook files and lib/shell-scan.js absent"
else
  report a_js_deleted bad "still present:$present"
fi

pattern=$(for f in $deleted; do printf '%s\n' "hooks/$f\\.js|require\\(['\"]\\./$f['\"]"; done | paste -sd'|' -)
harness=".cursor .opencode/plugins .opencode/package.json scripts/hooks scripts/antigravity scripts/dashboard-web.js scripts/observability-readiness.js scripts/harness-audit.js hooks examples .agents skills .kiro manifests"
refs=$(grep -rlIE --exclude-dir=node_modules --exclude-dir=dist "$pattern" $harness 2>/dev/null | grep -v '\.py$' | paste -sd, -)
if [ -z "$refs" ]; then
  report b_no_harness_refs ok "no harness, adapter or manifest file names a deleted hook script"
else
  report b_no_harness_refs bad "[$refs]"
fi

reg=crates/ecc-hook/src/registry.rs
missing=""
for id in pre:bash:block-no-verify pre:bash:dev-server-block post:edit:accumulator post:edit:console-warn post:edit:design-quality-check post:edit:format --list; do
  perl -0ne "exit(/id: \"\Q$id\E\",\s*route: Route::Native\(|\"\Q$id\E\",\s*Route::Native\(/ ? 0 : 1)" "$reg" || missing="$missing $id"
done
nodes=$(grep -c 'Route::Node(' "$reg" | tr -d ' ')
if [ -z "$missing" ] && [ "$nodes" -le 1 ]; then
  report c_native_ids ok "7 new ids are Route::Native; Route::Node uses in registry: $nodes (enum only)"
else
  report c_native_ids bad "missing native:$missing; Route::Node uses: $nodes"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report d_clippy ok "clippy -D warnings exit 0"
else
  report d_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report e_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t11a-nextest.log"
  report e_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t11a-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  if printf '' | sh bin/ecc-hook --list >"$out/list.json" 2>/dev/null \
    && node -e '
      const j = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
      const ids = new Set([...j.hooks.map(h => h.id), ...j.dispatcher.map(h => h.id)]);
      const need = ["post:quality-gate", "post:edit:accumulator", "post:ecc-context-monitor", "pre:bash:dispatcher"];
      const miss = need.filter(id => !ids.has(id));
      if (miss.length) { console.log(miss.join(",")); process.exit(1); }
      console.log(`${j.hooks.length} hooks, ${j.dispatcher.length} dispatcher sub-hooks`);
    ' "$out/list.json" >"$out/list.check" 2>&1; then
    report f_list_json ok "$(cat "$out/list.check")"
  else
    report f_list_json bad "bin/ecc-hook --list: $(head -c 200 "$out/list.check" 2>/dev/null)"
  fi

  pattern='hooks\.json|run-with-flags|hookify|statusline|CLAUDE_CONFIG_DIR|integration/hooks|cursor|antigravity|opencode|dashboard-web|observability-readiness|harness-audit|memory-persistence|ecc-hook|install-apply|dry-run|hook-consent|grok-harness|plugin-hook-bootstrap|module-extension|hooks/hooks\.test'
  files=$(grep -rlE "$pattern" tests --include='*.test.js' | grep -v 'gateguard-' | sed 's#^tests/##' | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report g_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t11a-tests.log"
    report g_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t11a-tests.log"
  fi
else
  report f_list_json bad "cargo build --release failed"
  report g_node_tests bad "cargo build --release failed"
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

echo "--- rust-hooks-score"
sh tools/gates/rust-hooks-score.sh 2>&1 | tail -n 20

exit $fail
