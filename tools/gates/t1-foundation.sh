#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
out=${TMPDIR:-/tmp}/ecc-t1-gate.$$
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT
fail=0
report() {
  if [ "$2" = ok ]; then echo "PASS $1: $3"; else echo "FAIL $1: $3"; fail=1; fi
}

if cargo build -p ecc-hook >"$out/build.log" 2>&1; then
  report a_cargo_build ok "cargo build -p ecc-hook exit 0"
else
  report a_cargo_build bad "cargo build -p ecc-hook failed, tail: $(tail -n 3 "$out/build.log" | tr '\n' ' ')"
fi

ids=$(node -e "const c=require('./scripts/lib/hooks-config').readHooksConfig('hooks/hooks.json');for(const es of Object.values(c.hooks))for(const e of es)console.log(e.id)")
total=0
missing=""
for id in $ids; do
  total=$((total + 1))
  grep -q "\"$id\"" crates/ecc-hook/src/registry.rs || missing="$missing $id"
done
if [ -z "$missing" ] && [ "$total" -gt 0 ]; then
  report b_registry_ids ok "$total/$total hooks.json ids in registry.rs"
else
  report b_registry_ids bad "missing from registry.rs:${missing:- none, but 0 ids read}"
fi

node_e=$(grep -c 'node -e' hooks/hooks.json)
cmds=$(node -e "const c=require('./hooks/hooks.json');let n=0,b=0;for(const es of Object.values(c.hooks))for(const e of es)for(const h of e.hooks){n++;if(require('./tests/helpers/ecc-hook-command').LAUNCHER_COMMAND.test(h.command))b++}console.log(b+'/'+n)")
if [ "$node_e" -eq 0 ] && [ "${cmds%/*}" = "${cmds#*/}" ]; then
  report c_no_node_e ok "node -e count=0, launcher commands $cmds"
else
  report c_no_node_e bad "node -e count=$node_e, launcher commands $cmds"
fi

sample='{"session_id":"t1","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"ls -la"}}'
root=$(pwd)
old_cmd=$(git show main:hooks/hooks.json | node -e "let d='';process.stdin.on('data',c=>d+=c).on('end',()=>{console.log(JSON.parse(d).hooks.PreToolUse.find(e=>e.matcher==='Bash').hooks[0].command)})")
printf '%s' "$sample" | CLAUDE_PLUGIN_ROOT="$root" sh -c "$old_cmd" >"$out/old.out" 2>/dev/null
old_exit=$?
release=target/release/ecc-hook
stash=""
if [ -f "$release" ]; then stash="$out/ecc-hook.release"; mv "$release" "$stash"; fi
printf '%s' "$sample" | CLAUDE_PLUGIN_ROOT="$root" bin/ecc-hook pre:bash:dispatcher >"$out/node.out" 2>/dev/null
node_exit=$?
mkdir -p target/release
if [ -n "$stash" ]; then mv "$stash" "$release"; else cp target/debug/ecc-hook "$release" 2>/dev/null && built_tmp=1; fi
printf '%s' "$sample" | CLAUDE_PLUGIN_ROOT="$root" bin/ecc-hook pre:bash:dispatcher >"$out/bin.out" 2>/dev/null
bin_exit=$?
[ "${built_tmp:-0}" = 1 ] && rm -f "$release"
if cmp -s "$out/old.out" "$out/node.out" && [ "$old_exit" = "$node_exit" ]; then
  report d_fallback_parity ok "old exit=$old_exit, launcher without binary exit=$node_exit, stdout identical ($(wc -c <"$out/old.out" | tr -d ' ') bytes)"
else
  report d_fallback_parity bad "old exit=$old_exit, launcher without binary exit=$node_exit, stdout cmp=$(cmp -s "$out/old.out" "$out/node.out" && echo same || echo differs)"
fi
if cmp -s "$out/old.out" "$out/bin.out" && [ "$old_exit" = "$bin_exit" ]; then
  report d_binary_parity ok "old exit=$old_exit, launcher with binary exit=$bin_exit, stdout identical"
else
  report d_binary_parity bad "old exit=$old_exit, launcher with binary exit=$bin_exit, stdout cmp=$(cmp -s "$out/old.out" "$out/bin.out" && echo same || echo differs)"
fi

printf '%s' "$sample" | ECC_DISABLED_HOOKS=pre:bash:dispatcher CLAUDE_PLUGIN_ROOT="$root" target/debug/ecc-hook pre:bash:dispatcher >"$out/dis.out" 2>/dev/null
dis_exit=$?
dis_bytes=$(wc -c <"$out/dis.out" | tr -d ' ')
if [ "$dis_exit" = 0 ] && [ "$dis_bytes" = 0 ]; then
  report e_disabled ok "exit=$dis_exit stdout_bytes=$dis_bytes"
else
  report e_disabled bad "exit=$dis_exit stdout_bytes=$dis_bytes"
fi

files=$(grep -rl 'hooks\.json' tests | sed 's#^tests/##' | paste -sd, -)
if ECC_TEST_ONLY="$files" node tests/run-all.js >"$out/tests.log" 2>&1; then
  report f_node_tests ok "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ')"
else
  cp "$out/tests.log" "${TMPDIR:-/tmp}/ecc-t1-tests.log"
  report f_node_tests bad "$(grep -E 'Passed|Failed' "$out/tests.log" | tail -n 2 | tr '\n' ' ') log: ${TMPDIR:-/tmp}/ecc-t1-tests.log"
fi

exit $fail
