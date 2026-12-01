#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t7-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

reg=crates/ecc-hook/src/registry.rs
id=pre:bash:dispatcher
if perl -0ne "exit(/id: \"\Q$id\E\",\s*route: Route::Native\(/ ? 0 : 1)" "$reg"; then
  report a_native_route ok "$id is Route::Native"
else
  report a_native_route bad "$id is not Route::Native"
fi
node_bash=$(grep -cE 'Route::Node\("scripts/hooks/(pre-bash-dispatcher|bash-hook-dispatcher)\.js"\)' "$reg")
if [ "$node_bash" -eq 0 ]; then
  report b_no_node_bash_routes ok "0 registry rows route to the bash dispatchers"
else
  report b_no_node_bash_routes bad "$node_bash registry rows still route to the bash dispatchers"
fi

if grep -q "'$id':" scripts/hooks/legacy-route.js; then
  report c_legacy_route_removed bad "$id still in legacy-route.js ROUTES"
else
  report c_legacy_route_removed ok "$id not in legacy-route.js ROUTES"
fi

if [ -e crates/ecc-hook/src/common/shell.rs ]; then
  report d_shell_module ok "crates/ecc-hook/src/common/shell.rs present"
else
  report d_shell_module bad "crates/ecc-hook/src/common/shell.rs missing"
fi

js_status=""
for f in scripts/hooks/pre-bash-dispatcher.js scripts/hooks/bash-hook-dispatcher.js scripts/hooks/block-no-verify.js \
  scripts/hooks/pre-bash-commit-quality.js scripts/hooks/pre-bash-dev-server-block.js scripts/hooks/auto-tmux-dev.js \
  scripts/hooks/pre-bash-tmux-reminder.js scripts/hooks/pre-bash-git-push-reminder.js scripts/hooks/lib/shell-scan.js \
  scripts/lib/dev-command.js scripts/lib/shell-split.js scripts/lib/shell-substitution.js; do
  name=$(basename "$f")
  if [ -e "$f" ]; then
    refs=$(git grep -l "${name%.js}" -- . ':!scripts/hooks/legacy-route.js' ':!tools/gates' ':!crates' ":!$f" ':!docs/rust-hooks' | grep -v '^tests/' | paste -sd, -)
    if [ -n "$refs" ]; then
      js_status="$js_status $name(kept:$refs)"
    else
      report e_js_entry bad "$f unreferenced but still present"
    fi
  else
    js_status="$js_status $name(deleted)"
  fi
done
report e_js_entries ok "$js_status"

missing=""
for t in tests/hooks/block-no-verify.test.js tests/hooks/pre-bash-commit-quality.test.js \
  tests/hooks/pre-bash-dev-server-block.test.js tests/hooks/auto-tmux-dev.test.js tests/hooks/pre-bash-reminders.test.js \
  tests/hooks/pre-bash-tmux-reminder.test.js tests/lib/dev-command.test.js tests/lib/shell-split.test.js tests/lib/shell-substitution.test.js; do
  [ -e "$t" ] && missing="$missing $t"
done
if [ -z "$missing" ]; then
  report f_js_tests_replaced ok "JS suites deleted"
else
  report f_js_tests_replaced bad "still present:$missing"
fi
rust_tests=0
for r in pre_bash block_no_verify pre_bash_commit_quality dev_command shell; do
  f=crates/ecc-hook/tests/$r.rs
  if [ -e "$f" ]; then
    rust_tests=$((rust_tests + $(grep -c '#\[test\]' "$f")))
  else
    report g_rust_tests bad "$f missing"
  fi
done
report g_rust_tests ok "$rust_tests Rust tests across the t7 suites"

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report h_clippy ok "clippy -D warnings exit 0"
else
  report h_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report i_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t7-nextest.log"
  report i_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t7-nextest.log"
fi

if cargo build --release -p ecc-hook >"$out/build.log" 2>&1; then
  pattern='hooks\.json|pre:bash:dispatcher|bash-hook-dispatcher|block-no-verify|commit-quality|dev-server|legacy-route|ecc-hook-command|hook-input'
  files=$(grep -rlE "$pattern" tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
  if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
    report j_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
  else
    cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t7-tests.log"
    report j_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t7-tests.log"
  fi
else
  report j_node_tests bad "release build failed: $(grep -m1 '^error' "$out/build.log")"
fi

exit $fail
