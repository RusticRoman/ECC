#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t2-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

ids="session:start stop:session-end session:end:marker pre:compact stop:evaluate-session stop:cost-tracker stop:desktop-notify"
reg=crates/ecc-hook/src/registry.rs
native=0
not_native=""
for id in $ids; do
  if perl -0ne "exit(/(id: )?\"\Q$id\E\",\s*(route: )?Route::Native\(/ ? 0 : 1)" "$reg"; then
    native=$((native + 1))
  else
    not_native="$not_native $id"
  fi
done
if [ -z "$not_native" ]; then
  report a_native_routes ok "$native/7 ids are Route::Native"
else
  report a_native_routes bad "$native/7 native, still node:$not_native"
fi

files="session-start-bootstrap.js session-start.js session-end.js session-end-marker.js pre-compact.js evaluate-session.js cost-tracker.js desktop-notify.js"
left=""
for f in $files; do
  [ -e "scripts/hooks/$f" ] && left="$left $f"
done
if [ -z "$left" ]; then
  report b_js_removed ok "0/8 entry files remain in scripts/hooks"
else
  report b_js_removed bad "still present:$left"
fi

if cargo clippy -p ecc-hook --all-targets -- -D warnings >"$out/clippy.log" 2>&1; then
  report c_clippy ok "clippy -D warnings exit 0"
else
  report c_clippy bad "$(grep -c '^error' "$out/clippy.log") errors, first: $(grep -m1 '^error' "$out/clippy.log")"
fi

if cargo nextest run -p ecc-hook >"$out/nextest.log" 2>&1; then
  report d_nextest ok "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1)"
else
  cp "$out/nextest.log" "${TMPDIR:-/tmp}/ecc-t2-nextest.log"
  report d_nextest bad "$(grep -E 'Summary' "$out/nextest.log" | tail -n 1) log: ${TMPDIR:-/tmp}/ecc-t2-nextest.log"
fi

release=target/release/ecc-hook
built_tmp=0
if [ ! -x "$release" ]; then
  cargo build -p ecc-hook >"$out/build.log" 2>&1
  mkdir -p target/release
  cp target/debug/ecc-hook "$release" && built_tmp=1
fi

node tests/hooks/run-with-flags-no-output.test.js >"$out/no-output.log" 2>&1
line=$(grep 'SessionEnd unresolved-root fallback stays silent' "$out/no-output.log")
case $line in
  *PASS*) report e_missing_root ok "$line" ;;
  *) report e_missing_root bad "${line:-test line not found} $(grep -A1 'SessionEnd unresolved-root' "$out/no-output.log" | tail -n 1)" ;;
esac

pattern='hooks\.json|session-start|session-end|pre-compact|evaluate-session|cost-tracker|desktop-notify|legacy-route|ecc-hook-command'
files=$(grep -rlE "$pattern" tests --include='*.test.js' | sed 's#^tests/##' | paste -sd, -)
if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
  report f_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
else
  cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t2-tests.log"
  report f_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t2-tests.log"
fi

cmd=$(node -e "const c=require('./scripts/lib/hooks-config').readHooksConfig('hooks/hooks.json');console.log(c.hooks.PreToolUse.find(e=>e.id==='pre:bash:dispatcher').hooks[0].command)")
big='{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"rm -rf /important/data '"$(printf 'x%.0s' $(seq 1 256))"'"}}'
printf '%s' "$big" | CLAUDE_PLUGIN_ROOT="$(pwd)" ECC_PLUGIN_ROOT="$(pwd)" ECC_HOOK_PROFILE=standard ECC_DISABLED_HOOKS= ECC_DRY_RUN= ECC_HOOK_INPUT_MAX_BYTES=64 sh -c "$cmd" >"$out/trunc.out" 2>"$out/trunc.err"
trunc_exit=$?
trunc_bytes=$(wc -c <"$out/trunc.out" | tr -d ' ')
if [ "$trunc_exit" = 2 ] && [ "$trunc_bytes" = 0 ]; then
  report g_truncated_fail_closed ok "exit=$trunc_exit stdout_bytes=$trunc_bytes"
else
  report g_truncated_fail_closed bad "exit=$trunc_exit stdout_bytes=$trunc_bytes stderr: $(head -c 200 "$out/trunc.err")"
fi

[ "$built_tmp" = 1 ] && rm -f "$release"
exit $fail
