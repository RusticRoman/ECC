#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
reg=crates/ecc-hook/src/registry.rs
node_routed=$(grep -c 'Route::Node(' "$reg")
native_routed=$(grep -c 'Route::Native(' "$reg")
js_sub_hooks=$(cat crates/ecc-hook/src/hooks/*.rs 2>/dev/null | grep -c 'Runner::Js')
js_hook_lines=$(cat scripts/hooks/*.js scripts/hooks/*.sh 2>/dev/null | wc -l | tr -d ' ')
echo "node_routed=$node_routed native_routed=$native_routed js_sub_hooks=$js_sub_hooks js_hook_lines=$js_hook_lines"
