# Code graph pilot runner

How the workboard pilot runs: tool recall (criterion 1) and the agent arms (criterion 2).
Answer key: `docs/code-graph/pilot-key.json`, commit 2169c62a, workboard 14e3d61d. Corrections
found later go in `docs/code-graph/pilot-key-errata.json` (key row schema plus `op: add|remove`)
and are scored both ways.

## Fixed setup

- Working dir: `/Users/romankagan/source/products/workboard-pilot`, clean at 14e3d61d
  (`git status --short` prints nothing; `.ecc-graph/` is in `.git/info/exclude`).
- Index fresh before any run: `ecc-graph index` prints `[ecc-graph] index is fresh`.
- Model: the session default, the same for both arms. No `--model` flag. The scorer reads the
  model from each run's `init` event and warns if runs differ.
- Raw output: `~/work-archive/ECC/code-graph-pilot/{tool,graph,grep}/`.
- If the batch must outlive the session, run it with `heavy -d` and keep a status file at
  `~/.workboard/jobs/code-graph-pilot.json`.

## The key stays unreadable

- The key exists only in the ECC repo and its worktrees. `workboard-pilot` has no copy:
  `git -C ~/source/products/workboard-pilot ls-files | grep -c pilot-key` prints 0.
- Prompts never mention the key, ECC or earlier runs.
- Each run denies reads of the ECC checkouts and the run archive (see the command below).
- The scorer warns when any tool input in a run names `pilot-key`; such a run is void and is
  rerun.

## Arms

| Arm | Plugin dir | `ecc-graph` |
|---|---|---|
| graph | `~/.local/share/ecc-plugin` (the lean copy as installed) | on `PATH` and in the plugin `bin/` |
| grep | `~/.local/share/ecc-plugin-grep` | absent |

Make the grep copy once, from the same lean copy:

```sh
rsync -a --exclude skills/code-graph --exclude bin/ecc-graph --exclude target/release/ecc-graph \
  ~/.local/share/ecc-plugin/ ~/.local/share/ecc-plugin-grep/
sed '/^\[skills\]/,/^\[/ s/ code-graph//' ~/.local/share/ecc-plugin-keep.txt \
  > ~/.local/share/ecc-plugin-grep-keep.txt
```

Both arms disable the user-scope `ecc@ecc` plugin and load their copy with `--plugin-dir`, so
the only difference is the copy. With `--settings '{"enabledPlugins":{"ecc@ecc":false}}'
--plugin-dir <dir>`, the `init` event lists `ecc` from `<dir>` as `ecc@inline` and no other
`ecc` (checked 2026-12-03). The scorer warns when a run's `ecc` plugin path is not its arm's
dir, when a grep run lists a `code-graph` skill, and when a grep run calls `ecc-graph`.

`ecc-graph` is on the user's `PATH` through `~/.local/share/ecc-plugin/bin`, so the grep arm
runs with that dir removed from `PATH`.

## Run command

One run is arm `$arm`, question `$q` (Q1 to Q5), repeat `$n` (1 to 3). Interleave the arms
(Q1 graph r1, Q1 grep r1, Q1 graph r2, ...) so time-of-day effects fall on both.

```sh
cd /Users/romankagan/source/products/workboard-pilot
doc=/Users/romankagan/source/products/ECC-wt/code-graph/docs/code-graph/pilot-runner.md
block() { awk -v h="### $1" '$0==h{f=1;next} f&&/^```/{if(b)exit;b=1;next} f&&b' "$doc"; }
prompt="$(block Preamble)

$(block "$q")"
out=~/work-archive/ECC/code-graph-pilot/$arm/$q-r$n
mkdir -p "$out"
if [ "$arm" = graph ]; then
  plugin=~/.local/share/ecc-plugin; path="$PATH"
else
  plugin=~/.local/share/ecc-plugin-grep
  path=$(printf %s "$PATH" | tr : '\n' | grep -v '/.local/share/ecc-plugin/bin' | paste -sd: -)
fi
PATH="$path" claude -p "$prompt" --output-format stream-json --verbose \
  --settings '{"enabledPlugins":{"ecc@ecc":false}}' --plugin-dir "$plugin" \
  --permission-mode bypassPermissions --no-session-persistence \
  --disallowedTools Edit Write NotebookEdit Agent \
  "Read(//Users/romankagan/source/products/ECC/**)" \
  "Read(//Users/romankagan/source/products/ECC-wt/**)" \
  "Read(//Users/romankagan/work-archive/**)" \
  >"$out/stream.jsonl" 2>"$out/stderr.txt"
jq -r 'select(.type=="result") | .result' "$out/stream.jsonl" >"$out/answer.txt"
```

`Agent` is denied in both arms so every tool call shows in the top-level stream.

## Prompts

Each prompt is the preamble, a blank line, then the question block.

### Preamble

```text
You are in the workboard repo (git root is the current directory, commit 14e3d61d). Do not
edit, create or delete any file. Answer the question below about a planned change.

Your final reply must contain only the answer: one site per line, written as path:line, with
the path relative to the repo root (for example rust/wb/src/main.rs:10) and the
1-based line number. No other text, no headings, no explanations. List each site once.
```

### Q1

```text
Planned change: add a `plan` argument to the trait method `wb_rules::Prices::cost`.

Which impls change, and which call paths reach `cost` through the trait? Report the line of
the trait method declaration, the `fn cost` line of every impl whose signature must change,
and the line of every call to `cost` made through the trait (through a generic bound or
`dyn`).
```

### Q2

```text
Planned change: retire the old read path after the aggregate read switch. Delete `agg::on()`
(rust/server/wb-views/src/agg.rs), the `Source` enum and every old-path branch (55 branches
in 16 wb-views files; `source()` is also used in wbd `main.rs`, `agg_parity.rs` and wb-core
tests).

Which functions are reachable only from the old branches and become dead code? Report the
definition line (the line holding `fn`, `enum` or `static` and the name) of every item the
change deletes or leaves dead: the deleted items themselves, and each function or method whose
every caller lies on the old path or in other dead code. Callers in unit tests do not keep a
function alive.
```

### Q3

```text
Planned change: change the signature of `wb_views::findings::session_items`.

Which callers break? Report the line of every call to this function, in production code and
in tests.
```

### Q4

```text
Planned change: rename `wb_rules::rules::combined`.

List every site that must change, across all Cargo roots in the repo: the definition line and
the line of every call, path or `use` that names this function.
```

### Q5

```text
Planned change: change what `wb_rules::rules::session_items` returns.

Which wbd endpoints and tests are affected, to depth 3? Report the line of every call on a
call path of length up to 3 that ends at this function: each call to it (depth 1), each call
to a depth 1 caller (depth 2), and each call to a depth 2 caller (depth 3). Include tests and
endpoint dispatch lines.
```

## Which line an answer gives

Agent answers and tool output are scored on the same key rows. A reported site matches a row
on exact `path:line`, path relative to the workboard git root; a leading `./` and the prefix
`/Users/romankagan/source/products/workboard-pilot/` are stripped first.

| Q | Required rows point at | Tool queries for `tool/<Q>.json` |
|---|---|---|
| Q1 | trait declaration `fn cost` line, each impl's `fn cost` line, each call through the trait | `defs` and `callers --depth 1` of `wb_rules::Prices::cost` |
| Q2 | definition line of each deleted or dead item | `callees` of each old-path branch function, `callers` of each callee, then `defs` of each item judged dead |
| Q3 | line of each call | `callers --depth 1` of `wb_views::findings::session_items` |
| Q4 | definition line and each call line | `defs` and `refs` of `wb_rules::rules::combined` |
| Q5 | line of each call at depth 1 to 3 | `impact --depth 3` of `wb_rules::rules::session_items` |

`callers` and `refs` print reference sites, never the definition, so Q1 and Q4 add `defs` to
the brief's `callers --depth 1`. For Q2 only the `defs` hits can match Required rows; the call
sites from `callees` and `callers` count as extra hits.

`tool/<Q>.json` holds the `--json` output of that question's queries: one object, a JSON array
of objects, or one object per line. Hits from all of them are pooled; `tool_calls` is the
number of query objects. Save it with, for example:

```sh
cd /Users/romankagan/source/products/workboard-pilot
t=~/work-archive/ECC/code-graph-pilot/tool
{ ecc-graph --json defs wb_rules::Prices::cost
  ecc-graph --json callers --depth 1 wb_rules::Prices::cost; } >"$t/Q1.json"
```

A query that prints `ambiguous:` is not JSON; the scorer skips that line with a warning.

## Scoring

```sh
uv run tools/code-graph/score_pilot.py --key docs/code-graph/pilot-key.json \
  [--errata docs/code-graph/pilot-key-errata.json] --runs ~/work-archive/ECC/code-graph-pilot \
  >target/cg-t5/score.txt 2>&1
```

It writes `docs/code-graph/pilot-results.csv` (and `pilot-results-errata.csv` with `--errata`),
one row per tool question and agent run:

- `arm`: `tool`, `graph` or `grep`; `run`: repeat number, 1 for tool rows.
- `tool_calls`: `tool_use` blocks in `stream.jsonl`, deduplicated by id; for tool rows, the
  number of queries.
- `tokens`: input, output, cache creation and cache read tokens from the last `result` event's
  `usage`. `wall_s`: that event's `duration_ms` in seconds. Both empty for tool rows.
- `required_found` of `required_total`: distinct Required rows matched.
- `exclude_hits`: reported sites that match an Exclude row (for Q3 and Q5, the other
  `session_items`).
- `extra_hits`: reported sites that match no Required or Exclude row, Allowed rows included.

Stdout lists every missed Required site per run and a per-question summary; warnings go to
stderr. `answer.txt` is read for `path:line` tokens; if it is missing, the `result` text is
read instead.

## Criteria and the report

`tools/gates/cg-t5.sh` prints one `PASS criterion N: ...` or `FAIL criterion N: ...` line per
criterion (plus `criterion 1 (errata)` when `pilot-results-errata.csv` exists). Set
`CG_PILOT_RUNS` if the runs are not under `~/work-archive/ECC/code-graph-pilot`.

- 1: every tool row has `required_found` equal to `required_total`, and all five tool files
  exist.
- 2: per arm, the median of the five per-question medians of `tool_calls`; the graph arm's is at
  least 40% below the grep arm's. Per-question medians, tokens and wall time are printed too.
- 3: the installed binary answers `callers wb_rules::Prices::cost` in workboard-pilot in under
  1 s; the rebuild time is the `total (wall)` row in `crates/ecc-graph/NOTES.md`.
- 4: `stale_query_starts_one_rebuild` and `missing_root_reported` pass.

`pilot-workboard.md` carries the key commit 2169c62a and those criterion lines verbatim, one
per line; `tools/gates/code-graph-score.sh` counts them.
