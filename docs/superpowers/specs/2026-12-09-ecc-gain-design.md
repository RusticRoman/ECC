# ECC gain report - design

Date: 2026-12-09. Status: approved by Roman 2026-12-09. Plan: `docs/superpowers/plans/2026-12-09-ecc-gain.md`.

## Intent

`rtk gain` shows what RTK saved: tokens, percent, time, per command. ECC ships Rust tooling
(`ecc-graph`, `ecc-hook`, the `rust-health` and `code-graph` skills) with no record of whether it
pays off. The code-graph pilot (`docs/code-graph/pilot-workboard.md`) showed the risk: the graph
was called in 3 of 15 round-1 runs and 2 of 15 round-2 runs, and where it was not used the gain was zero. `ecc-graph gain` reports
what ECC's Rust tools saved or cost, from a ledger written as they run, in the same shape as
`rtk gain`.

## Goals

- An append-only ledger of gain events written by `ecc-graph` and `ecc-hook`.
- `ecc-graph gain` printing a summary, a per-tool table and a history, with `--json`,
  `--project`, `--since`, `--history`.
- Every number labeled **measured** or **estimated**, with the estimate's calibration source.
- Misses reported next to gains: Rust relationship questions answered by grep while a fresh
  graph existed.

## Non-goals

- No dashboard or web UI. statusd can read `--json` later.
- No network, no upload, no telemetry. The ledger stays on the machine.
- No gain claims for text-only components (rules, agents, skills). Only events a binary observes.

## Anti-goals

- A flattering number. Estimates never merge into the measured total, and a tool with zero or
  negative net gain shows it.
- Overhead that eats the gain. Ledger writes add under 1 ms to a hook and never block.

## What counts as gain

| Source                     | Event                                    | Unit          | Kind      | Baseline                                   |
|----------------------------|------------------------------------------|---------------|-----------|--------------------------------------------|
| `ecc-graph` query          | `callers/refs/impact/unused/...` run     | tokens, calls | estimated | grep-arm cost per query kind (calibration) |
| `ecc-graph` query          | output size, wall time                   | tokens, ms    | measured  | -                                          |
| `tests-for`, `diff-impact` | tests selected vs tests in the graph     | count         | measured  | -                                          |
| `ecc-hook` runtime         | each hook invocation                     | time          | estimated | Node vs Rust process time, one benchmark   |
| `ecc-hook` catches         | block / deny / exit code 2               | count         | measured  | -                                          |
| miss                       | Rust-symbol grep while graph is fresh    | count, tokens | measured  | -                                          |

Rules per row:

- **Graph queries.** Measured: output bytes / 4 as tokens, wall time. Estimated saving per query
  kind comes from a calibration table (`crates/ecc-graph/calibration.json`) seeded from pilot
  round 3, using the runs that called the graph: grep-arm minus graph-arm session tokens for Q2,
  per token kind (input, output, cache write, cache read), divided by the graph calls per run. A kind the pilot never exercised has no value and shows
  `-`; a kind measured at equal cost is stored as **0**. The report never claims a saving it has
  not observed. The table records its source, date and model.
- **Test selection.** Counts only: tests selected and tests in the graph. No time estimate (see
  the audit addendum).
- **Hook runtime.** The saving per run is the difference between the old Node hook and
  `bin/ecc-hook`, both timed as whole processes on one host, stored per hook id in the
  calibration file. It is an estimate. Hooks with no Node predecessor show `-`.
- **Catches.** Count of `deny`/`block` decisions and exit code 2, per hook id. Counted, not
  priced: a caught bug has no honest token value.
- **Misses.** A `grep`/`rg` (Bash or the Grep tool) for a name the repo's graph holds while the
  index is fresh logs a miss with the output token count, unless the same session ran a graph
  query in the previous 10 minutes. This makes the pilot's failure mode
  visible.

Dollar figures use the rate table now in `cost_tracker.rs` (moved to the shared crate, not
copied), each token kind at its own rate.

## Ledger

- Path: `~/.claude/ecc/gain.jsonl` (graph, miss and catch events) and `gain-hooks.jsonl` (one
  line per hook run), mode 0600, each rotated at 10 MiB under a file lock.
- One JSON object per line:
  `v, ts, tool, kind, project, session_id, measured{tokens,us,calls}, tests, ok`. Estimates are
  not stored; the report computes them from calibration.
- `project` is the git root path. No command text, symbol names or paths inside the repo are stored; kind
  and counts are enough.
- Write failures are ignored (exit 0, one `[ecc-gain]` stderr line), per hook rules.

## Report

`ecc-graph gain`, same layout as `rtk gain` (numbers illustrative):

```text
ECC Gain (Project: ECC, since 2026-12-01, priced at claude-opus-5-5)
════════════════════════════════════════════════════════════════════
Graph queries:      142          Misses (grep, fresh graph):    37
Tokens saved:       1.9M est.    Tokens spent in misses:      410K
Hook time saved:    3m12s est.   Catches:                       19
Est. value:         $0.38        (calibration: <date> pilot round 3, <model>)

By Tool
──────────────────────────────────────────────────────────────────────
  #  Tool                      Count   Measured      Estimated
──────────────────────────────────────────────────────────────────────
 1.  graph impact                 61   tok  120K   tok  1.6M est.
 2.  graph callers                48   tok   40K   tok     0 est.
 3.  graph refs                   11   tok    9K            -
 4.  tests-for                    22   88/2140 tests        -
 5.  hook pre:config-protection 9120        41s    3m12s est.
 6.  catch pre:bash:dispatcher    19          -             -
──────────────────────────────────────────────────────────────────────
```

Flags: `--project <path>` (default current git root; `--all` for global), `--since <date|7d>`,
`--history` (per-day rows), `--json`. Empty ledger: one line saying so, exit 0.

## Constraints

- Rust. Writers in `crates/ecc-hook` and `crates/ecc-graph`; report and calibration in
  `crates/ecc-graph`. One shared event type and writer so both binaries use the same schema.
- Report over 100K events in under 500 ms (streaming read, no index).
- Calibration file is versioned in the repo. Changing it changes estimates retroactively, so the
  report prints the calibration date and the model it was measured on.

## Sub-specs

1. `effort: medium` - shared crate: event type, writer with rotation, project-root rule, rate
   table.
2. `effort: low` - `ecc-graph` query commands emit events.
3. `effort: medium` - `ecc-hook` emits runtime, catch and miss events; miss detection against
   the graph symbol table with a freshness check, in the async post-tool hook.
4. `effort: medium` - calibration file seeded from the pilot and a Node-vs-Rust hook benchmark.
5. `effort: medium` - `ecc-graph gain` report, flags, `--json`.
6. `effort: low` - `code-graph` and `rust-health` skill docs point to `ecc-graph gain`.

## Acceptance

1. A fixture ledger with known events produces exact expected totals; measured and estimated
   stay in separate columns; seeded-zero kinds show 0 estimated saving.
2. A ledger append takes under 1 ms p95, measured in-process over 1000 appends.
3. `rg <symbol>` in a repo with a fresh graph logs one miss; with a stale or absent graph, none.
   A grep of a non-Rust file or for a name under 5 characters logs none.
4. No ledger line contains a raw command, a path inside the repo or a symbol name (checked on
   the fixture run's ledger).
5. A test run or gate run leaves the developer's real ledger unchanged.

## Decisions

- Misses stay a separate line and never subtract from net gain (2026-12-09).
- Calibration is refreshed by rerunning a small pilot whenever the `code-graph` skill or an
  `ecc-graph` query changes. No age warning; the report prints the calibration date and model
  (2026-12-09).

## Addendum 2026-12-09: facts found while planning

- No ECC hook runs rustfmt, clippy or cargo (`quality_gate` covers JS/TS/Go only). Catches are
  therefore `deny`/`block` decisions and exit code 2 from any hook; there is no fmt/clippy count.
- The Node hooks were removed in several commits on 2026-11-30. The runtime baseline comes from a
  one-time benchmark at `edb6096d^` (the last commit before the Rust launcher), run from a
  worktree under `~/work-archive/ECC/`.
- Ledger writes use one `O_APPEND` write per line (lines stay under 1 KiB) and rotate by rename at
  10 MiB under their own `flock`, without the `command_log.rs` lock; the lock lives in ecc-hook's `common/lock.rs` and
  `ecc-graph` cannot depend on ecc-hook. The rate table moves from `cost_tracker.rs` into the
  shared crate.
- The calibration file is JSON (`crates/ecc-graph/calibration.json`): no TOML crate in the
  workspace.
- Misses are detected in `post_bash` alone, which sees the command and its output. Freshness is
  the cheap form: every file in the manifest has an mtime at or before its root's `built_at`.
  `ecc-graph index` writes `.ecc-graph/symbols.txt` (unique non-test definition names) for the
  lookup.
- The ledger does not know the session model. The report prices tokens at `--model` (default
  `claude-opus-5-5`) and prints the model used.
- Test-time estimates need nextest JUnit timings at `target/nextest/default/junit.xml`; ECC has no
  nextest config, so the row shows selected/total test counts and `-` for time unless that file
  exists.

## Addendum 2026-12-09: audit of the plan

Found by an adversarial audit of the plan; the body above was edited to match.

- The pilot numbers in the first draft (2.0M tokens, 23 calls) were round 1. Across both rounds
  the five Q2 graph-arm runs that called the graph have a median of 2337616 session tokens
  against the grep arm's 3911743 (`pilot-results-r1.csv`, `pilot-results.csv`).
- Those rounds cannot seed the calibration: they record one token total per run (input, output,
  cache creation and cache read summed, `pilot-runner.md:229`), not which graph queries ran, and they
  predate the 2026-12-07 skill change (f394a612; pilot binary b798108c). The plan reruns Q2 as
  pilot round 3 with the four token kinds and the graph calls per subcommand recorded, and
  prices each kind at its own rate. Cost about 20M to 30M tokens (estimate).
- The estimate is a whole-session difference that already includes the graph's output, so the
  report has no net column: measured and estimated sit side by side and are never combined.
- Registry hook ids are dispatcher ids (`pre:bash:dispatcher`, `post:dispatcher:async`); events
  and catches use them. A sub-hook such as `block-no-verify` is not visible as its own row.
- Hook time saved compares whole-process time for Node and Rust on one host and is an estimate.
- Hook-run events go to their own ledger file so they cannot rotate away graph, miss and catch
  events.
- The ledger line gained `v` and `tests`; `estimated` and `calib` were dropped (computed at
  report time).
- Test-time estimates are cut: ECC produces no nextest timing file. Counts only.
- The built-in Grep tool is covered for misses, in the post-tool dispatcher.
- `project` is the canonical main-repo root, so a worktree and its repo report together.
- Freshness for misses also walks the repo for `.rs` files newer than the index, so a new
  untracked file reads as stale.
- The shared crate builds on non-unix targets (mode, flags and lock behind `cfg(unix)`).

## Addendum 2026-12-09: second plan audit

Found by a second fresh audit of the rewritten plan (`~/work-archive/ECC/ecc-gain/plan-review-2.md`).

- `ECC_GAIN=0` stops writes only; `ecc-graph gain` still reads and reports past events.
- Calibration uses only graph-arm runs that called the graph and found at least the grep arm's
  median number of required sites. A cheaper run with a worse answer is not a saving.
- The hook benchmark covers all 28 entries of the old `hooks.json`, dispatchers included
  (`pre-bash-dispatcher.js`, `posttooluse-dispatcher.js`, `session-start-bootstrap.js` had Node
  versions), each benchmarked or listed with a reason.
- `symbols.txt` holds non-test functions, methods, structs, enums and traits; no fields or
  modules, so common field names do not turn into misses.
- The no-ship check on the real ledger looks for lines from test fixtures (temp or `target/`
  projects), not for any growth: normal use during the final run writes to it.
