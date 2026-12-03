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

## Limits

- The 12 unclassified `on()` forms in Q2 (`on() && x`, `on()` as an argument, `on().then`).
  One of them caused both Q2 misses.
- Imports are detected from source lines (`use` through `;`), since rust-analyzer does not set
  the SCIP Import role. A `use` inside a macro or a string that looks like one can be misread.
- Macro-generated references are only as good as rust-analyzer's expansion.
- Three runs per question per arm; the medians on Q1 and Q3 to Q5 rest on runs that never used
  the graph.

## Next

The open decision is whether to make the skill trigger on "what calls X / what breaks if X
changes" questions of any size and rerun the graph arm (15 runs, about 10 minutes). Without
that, criterion 2 says nothing about the graph on small questions.
