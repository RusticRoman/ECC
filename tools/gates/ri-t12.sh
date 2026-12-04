#!/bin/sh
root="$(git rev-parse --show-toplevel)"
out="$root/target/ri-gates/t12"
mkdir -p "$out"
cd "$root" || exit 1

fail=0
check() {
  name=$1
  shift
  log="$out/$name.log"
  "$@" >"$log" 2>&1
  code=$?
  if [ "$code" -eq 0 ]; then
    echo "PASS B4 $name: exit 0"
  else
    echo "FAIL B4 $name: exit $code, see $log"
    fail=1
  fi
}

check catalog npm run catalog:check
check skill-triggers node tests/scripts/generate-skill-triggers.test.js
check context-selection node tests/lib/context-selection.test.js
check context-profiles node scripts/ci/validate-context-profiles.js
check markdownlint npx markdownlint-cli skills/rust-health/SKILL.md --ignore node_modules
check personal-paths node scripts/ci/validate-no-personal-paths.js

missing=""
grep -q '"skills/rust-health"' manifests/install-modules.json || missing="$missing install-module"
grep -q '"rust-health"' config/project-stack-mappings.json || missing="$missing stack-mapping"
grep -q '"skill:rust-health"' manifests/context-packs/skill-triggers@1.json || missing="$missing triggers"
if [ -z "$missing" ]; then
  echo "PASS B4 registered: install module, stack mapping, triggers"
else
  echo "FAIL B4 registered: missing$missing"
  fail=1
fi

exit $fail
