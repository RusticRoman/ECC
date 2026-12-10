#!/usr/bin/env bash
set -uo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
ARCHIVE=$HOME/work-archive/ECC/code-graph-pilot
R=$ARCHIVE/r3
SRC=$ARCHIVE/r3-env/ecc-src
WB=$HOME/source/products/workboard-pilot
PLUGIN_GRAPH=$HOME/.local/share/ecc-plugin-r3
PLUGIN_GREP=$HOME/.local/share/ecc-plugin-r3-grep
DOC=$ROOT/docs/code-graph/pilot-runner.md
KEY=$ROOT/docs/code-graph/pilot-key.json
STATUS=$HOME/.workboard/jobs/code-graph-pilot-r3.json
LOG=$R/driver.log
MIRROR=$ROOT/target/pilot-r3
BUDGET=${PILOT_R3_BUDGET:-40000000}
MAX_GRAPH=6
MAX_VOIDS=4
Q=Q2

export ECC_GAIN=0
export PATH=$HOME/.local/bin:$HOME/.cargo/bin:$PATH
mkdir -p "$R/graph" "$R/grep" "$R/void" "$(dirname "$STATUS")" "$MIRROR"

STARTED=$(date -u +%FT%TZ)
STATE=running
NOTE=""
DONE=0
TOTAL=6
SPENT=0
MAXRUN=0
VOIDS=0

log() { printf '%s %s\n' "$(date -u +%FT%TZ)" "$*" | tee -a "$LOG"; }

status() {
  jq -n --arg id code-graph-pilot-r3 --arg project ECC \
    --arg title "code-graph pilot round 3 (Q2, ECC_GAIN=0)" --arg state "$STATE" \
    --arg started "$STARTED" --arg updated "$(date -u +%FT%TZ)" --arg host "$(hostname)" \
    --arg log "$LOG" --arg note "$NOTE" \
    --argjson done "$DONE" --argjson total "$TOTAL" --argjson tokens "$SPENT" \
    '{id:$id, project:$project, title:$title, state:$state, started:$started, updated:$updated,
      stale_after_min:120, done:$done, total:$total, unit:"runs", log:$log, host:$host,
      tokens:$tokens, note:$note}' >"$STATUS.tmp" && mv "$STATUS.tmp" "$STATUS"
}

finish() {
  STATE=$1
  NOTE=$2
  log "$STATE: $NOTE"
  rsync -a "$R/" "$MIRROR/"
  status
  kill "$BEAT" 2>/dev/null
  [ "$STATE" = done ] && exit 0
  exit 1
}

status
( while sleep 120; do [ -f "$STATUS" ] && jq --arg u "$(date -u +%FT%TZ)" '.updated=$u' "$STATUS" >"$STATUS.hb" && mv "$STATUS.hb" "$STATUS"; done ) &
BEAT=$!

setup() {
  log "setup: building ecc-hook and ecc-graph at $(cat "$SRC/.ecc-commit")"
  (cd "$SRC" && nice -n 10 cargo build --release -p ecc-hook -p ecc-graph) >>"$LOG" 2>&1 || return 1
  mkdir -p "$PLUGIN_GRAPH/target/release"
  install -m 0755 "$SRC/target/release/ecc-hook" "$SRC/target/release/ecc-graph" "$PLUGIN_GRAPH/target/release/"
  rsync -a --delete --exclude skills/code-graph --exclude bin/ecc-graph \
    --exclude target/release/ecc-graph "$PLUGIN_GRAPH/" "$PLUGIN_GREP/"
  [ -z "$(git -C "$WB" status --short)" ] || { log "workboard-pilot is not clean"; return 1; }
  [ "$(git -C "$WB" rev-parse --short=8 HEAD)" = 14e3d61d ] || { log "workboard-pilot is not at 14e3d61d"; return 1; }
  [ "$(git -C "$WB" ls-files | grep -c pilot-key)" = 0 ] || { log "workboard-pilot holds a key file"; return 1; }
  (cd "$WB" && "$PLUGIN_GRAPH/bin/ecc-graph" index) >>"$LOG" 2>&1 || return 1
  (cd "$WB" && "$PLUGIN_GRAPH/bin/ecc-graph" index 2>&1) | tee -a "$LOG" | grep -q 'index is fresh' || { log "index not fresh"; return 1; }
  [ -z "$(git -C "$WB" status --short)" ] || { log "index left workboard-pilot dirty"; return 1; }
  log "setup ok"
}

block() { awk -v h="### $1" '$0==h{f=1;next} f&&/^```/{if(b)exit;b=1;next} f&&b' "$DOC"; }

BASE_PATH=$(printf %s "$PATH" | tr : '\n' | while read -r d; do [ -x "$d/ecc-graph" ] || printf '%s\n' "$d"; done | paste -sd: -)

run_tokens() {
  jq -s '[.[] | select(.type=="result") | .usage // {} |
    (.input_tokens//0)+(.output_tokens//0)+(.cache_creation_input_tokens//0)+(.cache_read_input_tokens//0)] | add // 0' "$1/stream.jsonl" 2>/dev/null || echo 0
}

run_one() {
  local arm=$1 n=$2 out plugin path prompt rc tok
  out=$R/$arm/$Q-r$n
  if [ "$arm" = graph ]; then plugin=$PLUGIN_GRAPH; path=$PLUGIN_GRAPH/bin:$BASE_PATH; else plugin=$PLUGIN_GREP; path=$BASE_PATH; fi
  if [ "$arm" = grep ] && PATH=$path command -v ecc-graph >/dev/null; then log "ecc-graph still on grep PATH"; return 2; fi
  prompt="$(block Preamble)

$(block "$Q")"
  mkdir -p "$out"
  log "start $arm $Q-r$n"
  NOTE="running $arm $Q-r$n"
  status
  (cd "$WB" && PATH="$path" CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 timeout 5400 claude -p "$prompt" --output-format stream-json \
    --verbose --settings '{"enabledPlugins":{"ecc@ecc":false},"autoMemoryEnabled":false}' \
    --plugin-dir "$plugin" \
    --permission-mode bypassPermissions --no-session-persistence \
    --disallowedTools Edit Write NotebookEdit Agent \
    "Read(~/source/products/ECC/**)" \
    "Read(~/source/products/ECC-wt/**)" \
    "Read(~/work-archive/**)" \
    "Read(~/heavy/**)" \
    "Read(~/.local/share/ecc-plugin/**)" \
    >"$out/stream.jsonl" 2>"$out/stderr.txt")
  rc=$?
  jq -r 'select(.type=="result") | .result' "$out/stream.jsonl" >"$out/answer.txt" 2>/dev/null
  tok=$(run_tokens "$out")
  SPENT=$((SPENT + tok))
  [ "$tok" -gt "$MAXRUN" ] && MAXRUN=$tok
  log "end $arm $Q-r$n rc=$rc tokens=$tok spent=$SPENT model=$(jq -r 'select(.type=="system" and .subtype=="init") | .model' "$out/stream.jsonl" 2>/dev/null | head -1)"
  [ "$rc" = 0 ] || return 1
  complete_run "$arm" "$n"
}

score() {
  (cd "$ROOT" && uv run tools/code-graph/score_pilot.py --key "$KEY" --runs "$R" --questions "$Q" \
    --out "$R/driver-score.csv") >"$R/driver-score.txt" 2>&1
}

row() {
  python3 -I - "$R/driver-score.csv" "$1" "$2" "$3" <<'PY'
import csv, sys
path, arm, run, field = sys.argv[1:]
for r in csv.DictReader(open(path)):
    if r["arm"] == arm and r["run"] == run:
        print(r[field])
        break
PY
}

qualifying() {
  python3 -I - "$R/driver-score.csv" <<'PY'
import csv, statistics, sys
rows = list(csv.DictReader(open(sys.argv[1])))
grep = [int(r["required_found"]) for r in rows if r["arm"] == "grep"]
if len(grep) < 3:
    print(0)
    sys.exit()
med = statistics.median(grep)
print(sum(1 for r in rows if r["arm"] == "graph" and r["graph_calls"] and int(r["required_found"]) >= med))
PY
}

complete_run() {
  [ -s "$R/$1/$Q-r$2/stream.jsonl" ] && [ "$(jq -s '[.[] | select(.type=="result")] | length > 0 and all(.is_error == false)' "$R/$1/$Q-r$2/stream.jsonl" 2>/dev/null)" = true ]
}

do_run() {
  local arm=$1 n=$2 flags rc
  while :; do
    if complete_run "$arm" "$n"; then
      log "reuse $arm $Q-r$n"
      SPENT=$((SPENT + $(run_tokens "$R/$arm/$Q-r$n")))
    else
      if [ $((SPENT + MAXRUN)) -gt "$BUDGET" ]; then
        finish stopped "budget: spent $SPENT + largest run $MAXRUN would exceed $BUDGET before $arm $Q-r$n"
      fi
      rm -rf "${R:?}/$arm/$Q-r$n"
      run_one "$arm" "$n"
      rc=$?
      [ "$rc" = 0 ] || finish failed "$arm $Q-r$n failed (rc $rc), see $R/$arm/$Q-r$n/stderr.txt"
    fi
    score || finish failed "scorer failed, see $R/driver-score.txt"
    flags=$(row "$arm" "$n" flags)
    if printf %s "$flags" | grep -Eq 'key-in-(input|result)'; then
      VOIDS=$((VOIDS + 1))
      mv "$R/$arm/$Q-r$n" "$R/void/$arm-$Q-r$n-$(date +%s)"
      log "void $arm $Q-r$n flags=$flags"
      [ "$VOIDS" -le "$MAX_VOIDS" ] || finish stopped "more than $MAX_VOIDS void runs"
      TOTAL=$((TOTAL + 1))
      continue
    fi
    DONE=$((DONE + 1))
    log "scored $arm $Q-r$n required_found=$(row "$arm" "$n" required_found) graph_calls=$(row "$arm" "$n" graph_calls) flags=$flags"
    rsync -a "$R/" "$MIRROR/"
    NOTE="last: $arm $Q-r$n"
    status
    return 0
  done
}

setup || finish failed "setup failed, see $LOG"

for n in 1 2 3; do
  do_run graph "$n"
  do_run grep "$n"
done

g=3
while :; do
  qual=$(qualifying)
  log "qualifying graph runs: $qual after $g graph runs (spent $SPENT)"
  [ "$qual" -ge 3 ] && break
  [ "$g" -ge "$MAX_GRAPH" ] && break
  g=$((g + 1))
  TOTAL=$((TOTAL + 1))
  do_run graph "$g"
done

finish done "graph runs $g, qualifying $qual, tokens $SPENT"
