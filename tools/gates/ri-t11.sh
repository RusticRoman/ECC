#!/bin/sh
root="$(git rev-parse --show-toplevel)"
out="$root/target/ri-gates/t11"
mkdir -p "$out"
cd "$root" || exit 1

fail=0
for f in commands/rust-review.md agents/rust-reviewer.md; do
  di=$(grep -c 'ecc-graph diff-impact' "$f")
  tf=$(grep -c 'ecc-graph tests-for' "$f")
  if [ "$di" -ge 1 ] && [ "$tf" -ge 1 ]; then
    echo "PASS A3 $f: $di diff-impact lines, $tf tests-for lines"
  else
    echo "FAIL A3 $f: $di diff-impact lines, $tf tests-for lines"
    fail=1
  fi
done

skill=skills/code-graph/SKILL.md
missing=""
for c in diff-impact tests-for health reaches untested rebuild-cost; do
  grep -q "^| \`ecc-graph $c" "$skill" || missing="$missing $c"
done
if [ -z "$missing" ]; then
  echo "PASS A3 SKILL.md: rows for all 6 new commands"
else
  echo "FAIL A3 SKILL.md: missing rows:$missing"
  fail=1
fi

log="$out/markdownlint.log"
npx markdownlint-cli commands/rust-review.md agents/rust-reviewer.md "$skill" --ignore node_modules >"$log" 2>&1
code=$?
if [ "$code" -eq 0 ]; then
  echo "PASS markdownlint: 3 files exit 0"
else
  echo "FAIL markdownlint: exit $code, $(grep -c . "$log") lines, see $log"
  fail=1
fi

log="$out/registry.log"
node scripts/ci/generate-command-registry.js --check >"$log" 2>&1
code=$?
if [ "$code" -eq 0 ]; then
  echo "PASS registry: generate-command-registry --check exit 0"
else
  echo "FAIL registry: exit $code, see $log"
  fail=1
fi

exit $fail
