# Code graph pilot on workboard

Date: 2026-12-03. Workboard at 14e3d61d (`~/source/products/workboard-pilot`).
Answer key: `docs/code-graph/pilot-key.json`, committed in 2169c62a and not edited since.
No errata were filed. Binary: release build of b798108c (installed copy checked with `cmp`).
Runs: `~/work-archive/ECC/code-graph-pilot/`. Per-run table: `docs/code-graph/pilot-results.csv`.

## Criteria (output of `tools/gates/cg-t5.sh`)

```text
FAIL criterion 1: tool recall Q1 ok 5/5 exclude 0, Q2 bad 29/31 exclude 1, Q3 ok 23/23 exclude 0, Q4 ok 3/3 exclude 0, Q5 ok 29/29 exclude 0
FAIL criterion 2: median tool calls graph 5 vs grep 5, 0% fewer (graph/grep per question: Q1 5/5 Q2 23/42 Q3 3/3 Q4 4/4 Q5 6/6); medians graph tokens 223277.0 wall_s 22.1 grep tokens 212188.0 wall_s 19.5
PASS criterion 3: query .537 s on workboard, full rebuild 246.8s (NOTES.md)
PASS criterion 4: stale_query_starts_one_rebuild and missing_root_reported pass
```

## What the numbers say

- **The graph arm used the graph in 3 of 15 runs**, all three on Q2. On Q1 and Q3 to Q5 it
  grepped, although `ecc:code-graph` was in its skill list. Criterion 2 therefore measures
  whether the skill triggers, and on four questions it did not. Those four are small enough that
  grep answered them fully in both arms (3 to 6 calls).
- **Where the graph was used (Q2)**, the graph arm took a median of 23 tool calls against 42,
  45% fewer, and 2.0M tokens against 3.9M. Its wall time was longer (343.5 s against 224.1 s).
- **Tool recall** is complete on Q1, Q3, Q4 and Q5, with no Exclude hits, so the Q3/Q5 name
  clash and the Q4 shared prefix were handled. Q2 misses two rows and has one Exclude hit:
  - `overview.rs:441` (`Window::open_spans`) and `overview.rs:288` (`raw_spans`): their only
    old-path caller `part` guards with `agg::on() && !rolled` (`overview.rs:412`), one of the 12
    `on()` forms the Q2 script does not classify (Ruling 18). Both functions then look live.
  - `spend.rs:203`: the Q2 script looked up a dead function by its bare name `spend` and took
    the live `spend::spend`. This is a defect in `tools/code-graph/q2_recall.py`, not in
    `ecc-graph`. It was not fixed and rerun, because criterion 1 fails on the two misses either way.

## Agent answers per question (Required found, per run)

| Question | Graph arm        | Grep arm          | Graph calls | Grep calls |
|----------|-----------------:|------------------:|------------:|-----------:|
| Q1       | 5/5 5/5 5/5      | 4/5 5/5 5/5       |           5 |          5 |
| Q2       | 30/31 29/31 0/31 | 28/31 28/31 28/31 |          23 |         42 |
| Q3       | 23/23 x3         | 23/23 x3          |           3 |          3 |
| Q4       | 3/3 x3           | 3/3 x3            |           4 |          4 |
| Q5       | 29/29 x3         | 29/29 x3          |           6 |          6 |

Calls are per-question medians. Graph Q2 run 3 answered with bare file names (`lib.rs:70`), so
under the exact `path:line` rule it scores 0; its sites are otherwise close to run 1. Q2 Exclude
hits: graph 2, 2, 0; grep 1, 2, 1.

## Run hygiene

- All 30 runs exited 0. No run read or quoted a key row (`key-in-input`, `key-in-result`: none).
- 282 `outside-cwd` flags were checked by hand. All are harmless: awk regex text such as `/fn`,
  the agent's own `/tmp` files and tool-result spill, `..` inside the repo, and the graph binary
  path (graph arm only). Grep Q2 run 1 wrote a helper script to
  `~/source/products/scratch-dead/`; it was moved into that run's archive folder.
- The grep arm never called `ecc-graph`.

## Disclosures

- Ruling 15: `callers` and `impact` were changed to drop import references after the tool's Q5
  output had been compared with the key (Q5 had Exclude hits on `use` lines). The pilot ran on
  the changed binary. A guard test (`callers_and_impact_keep_item_level_macro_refs`) landed
  afterwards and changed no behaviour.
- Ruling 16: the Q2 prompt states the script's test rule (callers in any test do not keep a
  function alive).
- `q2_recall.py` changed after scoring (b88daa33: hits with no enclosing def are skipped). A rerun
  with that script and the branch-head binary wrote a `tool/Q2.json` byte-identical to the scored
  one, so the tool rows are unchanged. Its diagnostics moved: 13 unclassified `on()` forms instead
  of 12 (`overview.rs:1099` is now enclosed by the library `view`, not its test-target twin) and
  3 lookups unresolved (`wb_views::overview::view` and `wbd::serve` now each match a library def
  and a test-target def with the same display; `wb_views` matches no def).

## Limits

- The 12 unclassified `on()` forms in Q2 (`on() && x`, `on()` as an argument, `on().then`).
  One of them caused both Q2 misses.
- Imports are detected from source lines (`use` through `;`), since rust-analyzer does not set
  the SCIP Import role. A `use` inside a macro or a string that looks like one can be misread.
- Macro-generated references are only as good as rust-analyzer's expansion.
- Three runs per question per arm; the medians on Q1 and Q3 to Q5 rest on runs that never used
  the graph.

## Round 2 (skill trigger rewritten)

After the round-1 results above, the skill's description and When to Use were rewritten to fire
on any "what calls X", "what breaks if X changes", "is X still used" or rename/delete/move
question in Rust, whatever the repo size. The skill text changed after seeing round-1 numbers;
round 2 tests only that wording. Binary, key, prompts, grep arm and tool rows are unchanged.
Round-1 graph runs are kept in `graph-v1/`, round-1 scores in `pilot-results-r1.csv`. A first
round-2 batch ran with a broken SKILL.md frontmatter (no `name:`); its 12 runs are in
`graph-v2-broken-frontmatter/` and are not scored.

| Criterion | Round 1 | Round 2 |
|---|---|---|
| C1 tool recall (key) | FAIL, Q2 29/31, 1 exclude | FAIL, same tool rows |
| C1 with errata | - | FAIL, Q2 29/31, 0 exclude |
| C2 median tool calls graph vs grep | 5 vs 5, FAIL | 5 vs 5, FAIL |
| C2 Q2 graph vs grep | 23 vs 42 | 31 vs 42 |
| Runs that called ecc-graph | 3 of 15 (all Q2) | 2 of 15 (Q2 r2, r3) |
| C3, C4 | PASS | PASS (query 0.52 s) |

Graph-arm Required found per run in round 2: Q1 5/5 5/5 2/5, Q2 27/31 0/31 28/31 (r2 answered
in a form the exact path:line rule cannot match), Q3 to Q5 all runs full.

What it says: the rewrite did not change behaviour. Every run had `ecc:code-graph` in its skill
list, and no run invoked the Skill tool; for Q1 and Q3 to Q5 the agent answered with 2 to 7 grep
calls and never consulted the skill. On questions this small, grep is already as cheap as the
graph, so a description alone does not pull the agent to the tool. Getting graph use on small
questions would need the instruction in an always-loaded place (CLAUDE.md or a rule), which is
a different experiment.

Erratum (`pilot-key-errata.json`): Q2 key row `spend.rs:203` (`spend::spend`) was class
exclude, reasoned as "a different live fn with the same name". Its non-test callers are
`small.rs:254`, after `if agg::on() { return spent_agg(..) }` in `small::spent`, and
`team::old_items`, which is dead. Under the Q2 rule it is dead, so the erratum makes it
allowed. That clears the tool's one exclude hit; the two Q2 misses from the unclassified
`on()` form remain. The earlier note calling this a bare-name lookup bug in `q2_recall.py` was
wrong: the script asks for the exact path.

## Round 3 (gain calibration, Q2 only)

Purpose: seed the `graph` values of `crates/ecc-graph/calibration.json` for `ecc-graph gain`.
Rounds 1 and 2 recorded one token total per run, not which graph queries ran, and predate the
2026-12-07 skill change (f394a612), so Q2 was rerun with the four token kinds and the graph
calls per subcommand recorded. Setup: nuc1, a fresh `workboard-pilot` clone at 14e3d61d,
`ecc-hook` and `ecc-graph` built from f15324db, plugin copies `ecc-plugin-r3` and
`ecc-plugin-r3-grep`, `ECC_GAIN=0`, model `claude-opus-5-5`. Driver
`tools/code-graph/pilot-r3.sh`, log `~/work-archive/ECC/code-graph-pilot/r3/driver.log`, scores
`pilot-results-r3.csv`. Details and the refresh method: `gain-calibration.md`.

| arm | runs | required_found per run | median | runs with graph queries | tokens min, median, max |
|---|---:|---|---:|---|---|
| grep | 3 | 27, 31, 29 | 29 | - | 1297352, 3373218, 3759505 |
| graph | 6 | 31, 30, 31, 22, 27, 28 | 29 | 1 (r1 `callees:14;callers:16`) | 1653999, 3750649.5, 5010428 |

G is the set of graph runs that called a query and found at least the grep median (29). G has
1 run (r1); r4 only ran `ecc-graph unused --help` and found 22. With fewer than 3 runs in G after the 6-run cap, the
`graph` table stays `{}`. All 9 runs used 30887404 tokens.

What it says: with the current skill text, 5 of 6 graph-arm runs answered Q2 with grep alone,
the same trigger gap as rounds 1 and 2. The one run that used the graph found all 31 Required
rows with 3406477 tokens, against a grep-arm mean of 2810025; one run is not a measurement.

Three driver and scorer fixes came out of the round. The driver's success check
`.is_error // true` read a false `is_error` as true and is now `(.is_error != false)`. Graph r5
had 3 `result` events, because a background task woke the session twice after the first
answer; the scorer and driver now sum the usage of every `result` event (4885126 tokens, not
the last segment's 133152), so the driver log's total of 26135430 is lower than the CSV's.
The scorer also stopped counting `ecc-graph <subcommand> --help` as a query; the driver log
shows the earlier counts (r1 `callers:17`, r4 `unused:1`).

## Next

Round 2 answered the trigger question: a stronger description does not get the graph used on
small questions. The refactoring queries (`unused`, `deps`) come next, then the final run.
