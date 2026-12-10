#!/bin/sh
cd "$(git rev-parse --show-toplevel)" || exit 1
export ECC_GAIN=0
out=target/gain-gates/t7
mkdir -p "$out"
fail=0
report() {
  case "$2" in
    ok) echo "PASS $1: $3" ;;
    *) echo "FAIL $1: $3"; fail=1 ;;
  esac
}

for f in skills/code-graph/SKILL.md skills/rust-health/SKILL.md; do
  n=$(grep -c 'ecc-graph gain' "$f")
  if [ "$n" -ge 1 ]; then
    report "mentions_gain $f" ok "$n lines mention ecc-graph gain"
  else
    report "mentions_gain $f" bad "no mention of ecc-graph gain"
  fi
done

files="skills/code-graph/SKILL.md skills/rust-health/SKILL.md docs/code-graph/NOTES.md"
if npx markdownlint-cli $files >"$out/markdownlint.log" 2>&1; then
  report markdownlint ok "npx markdownlint-cli on 3 files exit 0"
else
  report markdownlint bad "$(wc -l <"$out/markdownlint.log" | tr -d ' ') lines, see $out/markdownlint.log"
fi

exit $fail
