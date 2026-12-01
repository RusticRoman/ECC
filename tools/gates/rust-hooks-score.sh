#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
reg=crates/ecc-hook/src/registry.rs
if [ -f "$reg" ]; then
  node_routed=$(grep -c 'Route::Node(' "$reg")
  native_routed=$(grep -c 'Route::Native(' "$reg")
else
  node_routed=$(grep -o 'run-with-flags.js [a-z:-]*\|[a-z-]*-dispatcher.js\|session-start-bootstrap.js' hooks/hooks.json | sort -u | wc -l | tr -d ' ')
  native_routed=0
fi
js_sub_hooks=$(cat crates/ecc-hook/src/hooks/*.rs 2>/dev/null | grep -c 'Runner::Js')
js_hook_lines=$(cat scripts/hooks/*.js 2>/dev/null | wc -l | tr -d ' ')
echo "node_routed=$node_routed native_routed=$native_routed js_sub_hooks=$js_sub_hooks js_hook_lines=$js_hook_lines"
