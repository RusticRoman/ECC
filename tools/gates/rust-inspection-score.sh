#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
main=crates/ecc-graph/src/main.rs
wired=0
for c in DiffImpact TestsFor Health Reaches Untested RebuildCost; do
  grep -E "Command::$c( \{| =>)" "$main" | grep -vq unreachable && wired=$((wired + 1))
done
gates=0
for i in 1 2 3 4 5 6 7 8 9 10 11 12; do
  [ -x "tools/gates/ri-t$i.sh" ] && gates=$((gates + 1))
done
skills=0
[ -f skills/code-graph/SKILL.md ] && skills=$((skills + 1))
[ -f skills/rust-health/SKILL.md ] && skills=$((skills + 1))
logs=${1:-target/ri-gates}
passed=0
if [ -e "$logs" ]; then
  ids='(T[1-3]|A[1-3]|B[1-4]|C[1-4])'
  failed=$(grep -rhEo "^FAIL $ids\b" "$logs" | cut -d' ' -f2 | sort -u)
  passed=$(grep -rhEo "^PASS $ids\b" "$logs" | cut -d' ' -f2 | sort -u | grep -vxF "${failed:-none}" | wc -l | tr -d ' ')
fi
echo "subcommands_wired=$wired/6 gates_present=$gates/12 skills=$skills/2 done_pass=$passed/14"
