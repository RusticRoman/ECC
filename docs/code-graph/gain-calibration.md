# ecc-graph gain calibration

`crates/ecc-graph/calibration.json` seeds the estimates that `ecc-graph gain` reports: `hooks`
holds the time each Rust hook saves over its Node predecessor, and `graph` holds the tokens one
`ecc-graph` query saves over grep. This file records where each value comes from.

Header: `v` 1, `date` 2026-12-09, `model` `claude-opus-5-5` (the `init` event of every round 3
stream), `source` `docs/code-graph/pilot-results-r3.csv` with the pilot build commit f15324db.

## hooks

Source: `docs/code-graph/gain-bench.json`, written by `tools/gain/bench-hooks.sh` on mac1
(MacBook-Air-4), 2026-12-09. Raw per-run times: `~/work-archive/ECC/ecc-gain/bench/raw.json`.

Method: the old side is a worktree of `edb6096d^`, the parent of the commit that added the Rust
launcher, whose `hooks.json` runs 28 Node commands. Each old entry was mapped to today's
registry id from its script and flag arguments (the dispatchers, `session-start-bootstrap.js`,
the 9 lifecycle-bootstrap entries and the old flag `pre:observe` included). Each pair, the old
Node command and `bin/ecc-hook <id>` from a release build, ran 50 times as whole processes with
the same stdin, a fresh temp `HOME` per run, `ECC_GAIN=0` and `ECC_DRY_RUN` unset. Values are
medians in microseconds, truncated to integers, and `hooks[id] = node_us - rust_us`.

n: 27 timed ids, 1 skipped. `stop:desktop-notify` was skipped: it posts a macOS notification on
every run whatever the stdin says, so it was not looped. `stop:format-typecheck` ran with a stdin
that names no edited files.

Spread: across ids the saving runs from 51585 us (`user-prompt:context-gate`) to 288053 us
(`stop:cost-tracker`), median 102291 us. The p25 to p75 columns are the quartiles of the 50 runs
of each side.

| id | node_us | node p25 to p75 | rust_us | rust p25 to p75 | hooks value (us) |
|---|---:|---:|---:|---:|---:|
| `pre:bash:dispatcher` | 129015 | 122400 to 134365 | 16571 | 15838 to 17251 | 112444 |
| `pre:powershell:gateguard-fact-force` | 69755 | 68120 to 71231 | 16586 | 16128 to 17175 | 53169 |
| `pre:write:doc-file-warning` | 63688 | 62290 to 65237 | 11302 | 10931 to 11874 | 52386 |
| `pre:edit-write:suggest-compact` | 120118 | 115973 to 126319 | 11643 | 11016 to 12793 | 108475 |
| `pre:observe:continuous-learning` | 158791 | 149280 to 195635 | 103709 | 97063 to 135179 | 55082 |
| `pre:governance-capture` | 73668 | 63978 to 79339 | 12317 | 11337 to 13268 | 61351 |
| `pre:config-protection` | 67188 | 65681 to 68003 | 11712 | 11196 to 12395 | 55476 |
| `pre:mcp-health-check` | 129198 | 122023 to 136401 | 12079 | 11295 to 13057 | 117119 |
| `pre:edit-write:gateguard-fact-force` | 78182 | 76151 to 82801 | 14324 | 13514 to 15739 | 63858 |
| `pre:hookify-runtime` | 65016 | 63486 to 68453 | 11538 | 10860 to 12114 | 53478 |
| `prompt:hookify-runtime` | 63626 | 62775 to 65261 | 11404 | 10637 to 11760 | 52222 |
| `user-prompt:context-gate` | 62728 | 62120 to 63894 | 11143 | 10606 to 11636 | 51585 |
| `pre:compact` | 114543 | 113232 to 115557 | 11776 | 11104 to 12163 | 102767 |
| `session:start` | 243732 | 231152 to 256629 | 18989 | 17648 to 20565 | 224743 |
| `session-start:plan-canvas-sessions` | 66301 | 62561 to 70974 | 11625 | 11091 to 12606 | 54676 |
| `post:dispatcher:sync` | 71756 | 71007 to 73376 | 12316 | 11626 to 12533 | 59440 |
| `post:dispatcher:async` | 157327 | 156113 to 158749 | 100030 | 98935 to 101510 | 57297 |
| `post:mcp-health-check` | 116812 | 115095 to 121206 | 12325 | 11638 to 12785 | 104487 |
| `post:skill:track` | 87535 | 77086 to 106753 | 19225 | 16991 to 24008 | 68310 |
| `stop:hookify-runtime` | 120971 | 118574 to 133658 | 12737 | 12230 to 14773 | 108234 |
| `stop:plan-canvas-pending` | 113743 | 111854 to 116389 | 11452 | 10852 to 11848 | 102291 |
| `stop:format-typecheck` | 113844 | 112772 to 115975 | 11268 | 10471 to 11673 | 102576 |
| `stop:check-console-log` | 174024 | 170550 to 182384 | 16701 | 16065 to 17630 | 157323 |
| `stop:session-end` | 205946 | 197072 to 233391 | 35880 | 33521 to 42597 | 170066 |
| `stop:evaluate-session` | 177038 | 162853 to 210583 | 12912 | 11356 to 16403 | 164126 |
| `stop:cost-tracker` | 322288 | 310878 to 332470 | 34235 | 30410 to 36429 | 288053 |
| `stop:desktop-notify` | - | - | - | - | skipped |
| `session:end:marker` | 220421 | 132428 to 241680 | 32847 | 18224 to 41467 | 187574 |

## graph

The `graph` table is empty (`{}`). G is the set of graph-arm runs that called an `ecc-graph`
query and found at least the grep arm's median `required_found`. G has 1 run, and a value
needs 3.

Source rows: `docs/code-graph/pilot-results-r3.csv`, Q2, 3 grep-arm runs and 6 graph-arm runs
(the cap). Grep arm `required_found` 27, 31, 29, median 29.

| arm | run | required_found | graph_calls | input | output | cache_write | cache_read | tokens | wall_s |
|---|---:|---:|---|---:|---:|---:|---:|---:|---:|
| graph | 1 | 31 | `callees:14;callers:16` | 84 | 14036 | 122963 | 3269394 | 3406477 | 680.9 |
| graph | 2 | 30 | - | 86 | 11696 | 119317 | 3657554 | 3788653 | 128.5 |
| graph | 3 | 31 | - | 110 | 23254 | 111069 | 4875995 | 5010428 | 264.5 |
| graph | 4 | 22 | - | 44 | 8109 | 77028 | 1568818 | 1653999 | 83.2 |
| graph | 5 | 27 | - | 114 | 20531 | 100855 | 4763626 | 4885126 | 969.3 |
| graph | 6 | 28 | - | 86 | 12963 | 102355 | 3597242 | 3712646 | 148.9 |
| grep | 1 | 27 | - | 36 | 9497 | 100793 | 1187026 | 1297352 | 95.6 |
| grep | 2 | 31 | - | 108 | 25522 | 99254 | 3634621 | 3759505 | 291.4 |
| grep | 3 | 29 | - | 82 | 23910 | 101164 | 3248062 | 3373218 | 275.3 |

Why G has 1 run: only run 1 of the 6 graph-arm runs called a query subcommand (30 calls). Run
4 ran `ecc-graph unused --help` and then grepped; a `--help` call is not a query, so its
`graph_calls` is empty (it also found 22, below the grep median). Runs 2 to 6 answered with
grep alone although the `code-graph` skill was loaded. That is the pilot's finding from rounds 1 and 2 again: the skill
does not reliably pull the agent to the graph, so there is no stable per-query saving to seed.

Spread, per arm (min, median, max): graph tokens 1653999, 3750649.5, 5010428; grep tokens
1297352, 3373218, 3759505. For background only, run 1, the one run in G, used 3406477 tokens
against a grep-arm mean of 2810025, 596452 more; with n = 1 it is not a calibration value.

All 9 runs: 30887404 tokens.

## Refresh

Repeat Task 4 Steps 3 and 4 of `docs/superpowers/plans/2026-12-09-ecc-gain.md`:

1. Run the pilot with `tools/code-graph/pilot-r3.sh` (the setup, key rules and arms of
   `docs/code-graph/pilot-runner.md`), Q2 only, `ECC_GAIN=0`: 3 grep-arm runs, then graph-arm
   runs until 3 qualify for G, at most 6.
2. Score with `tools/code-graph/score_pilot.py --questions Q2` into a new CSV.
3. With G of 3 or more: for each token kind, saving = mean over grep runs minus mean over G,
   divided by the mean total `ecc-graph` calls per run in G, rounded toward zero, stored under
   every subcommand G used. Negative values are kept. With fewer than 3, `graph` stays `{}`
   and this file records the count.
4. Update `date`, `model` and `source`. `tools/gates/gain-t4.sh` recomputes every value.

The `hooks` values change only when a hook changes: rerun `tools/gain/bench-hooks.sh` on mac1.

## Round 3 setup notes

- Round 3 ran on nuc1, not mac1, against a fresh `workboard-pilot` clone at 14e3d61d
  (`/home/romankagan/source/products/workboard-pilot`), with `ecc-hook` and `ecc-graph` built
  from f15324db, the commit `ecc-gain` branched from. The plugin copies were
  `~/.local/share/ecc-plugin-r3` (graph arm) and `ecc-plugin-r3-grep` (grep arm, without the
  `code-graph` skill or the binary on `PATH`), with auto memory off. `tools/code-graph/pilot-r3.sh`
  holds the setup and `~/work-archive/ECC/code-graph-pilot/r3/driver.log` its log. Scoring sets
  `ECC_PILOT_REPO` to the nuc1 clone; the plugin-path warnings it prints are expected.
- The driver's success check was fixed during the round: `.is_error // true` read a false
  `is_error` as true (jq's `//` treats false as missing), so every run looked failed. It now
  tests `(.is_error != false)`.
- Graph run 5 answered, then a background task woke the session twice, so its stream has 3
  `result` events, each with the usage of its own segment. The scorer and the driver first
  read only the last event (133152 tokens); both now sum every `result` event, giving
  4885126. The driver log therefore reports 26135430 tokens in all, the CSV 30887404.
- The scorer first counted `ecc-graph <subcommand> --help` as a query, which gave run 4
  `unused:1` and run 1 one extra `callers`. Calls with `--help` or `-h` no longer count. The
  driver log still shows the old counts.
- No run was void (`key-in-input` or `key-in-result`). Every run carries `outside-cwd:Bash`
  flags for paths outside the clone, such as scratch files under `/tmp`; none matched key text.
