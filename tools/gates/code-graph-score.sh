#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
main=crates/ecc-graph/src/main.rs
report=docs/code-graph/pilot-workboard.md
wired=0
for c in Index Defs Refs Callers Callees Impact; do
  grep -E "Command::$c \{[^}]*\}\)? => " "$main" | grep -Evq 'unreachable|=> (symbol|name),?$' && wired=$((wired + 1))
done
gates=0
for g in cg-t1 cg-t2 cg-t3 cg-t4 cg-t5; do
  [ -x "tools/gates/$g.sh" ] && gates=$((gates + 1))
done
skill=0
[ -f skills/code-graph/SKILL.md ] && skill=1
key=0
passed=0
if [ -f "$report" ]; then
  grep -q 2169c62a "$report" && key=1
  passed=$(grep -Eo '^(- )?PASS criterion [1-4]:' "$report" | grep -Eo '[1-4]' | sort -u | wc -l | tr -d ' ')
fi
echo "subcommands_wired=$wired/6 gates_present=$gates/5 skill=$skill key_commit_recorded=$key criteria_pass=$passed/4"
