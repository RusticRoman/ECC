---
name: rust-health
description: Use when asked why a Rust build is slow, what makes a crate fragile, why a binary is large, which dependencies are duplicated, which tests a change needs, or what code no test reaches. Runs ecc-graph health for a compile, robustness and size report from cargo tools, and the ecc-graph diff and reachability queries.
metadata:
  origin: ECC
---

# Rust Health

`ecc-graph health` runs cargo tools on one Cargo root and writes one report on compile time,
robustness and runtime size. The graph queries `diff-impact`, `tests-for`, `reaches`, `untested`
and `rebuild-cost` answer the follow-up questions from the same index. The `code-graph` skill
covers the call graph queries in full.

## When to Use

- "Why is this Rust build slow", "which crate takes longest to compile", "what rebuilds when I
  touch this file".
- "What makes this crate fragile": `unwrap`, `expect`, indexing, `panic!`, locks held across
  `await`, `unsafe`, known vulnerabilities.
- "Why is the binary so big", "which crates take the most space".
- "Do we have duplicate dependencies", "which dependencies are unused", "too many test
  binaries".
- "Which tests does this change need", "what code does no test reach", "does this handler ever
  call `std::thread::sleep`".

## How It Works

Run `ecc-graph` from anywhere inside the repo. With several Cargo roots, `cd` into one or pass
`--root DIR`; otherwise health exits 2 and lists the roots.

```text
ecc-graph health [--root DIR] [--only compile|robust|speed]... [--report-only] [--runner CMD]
```

Each step writes `raw/{step}.out`, `raw/{step}.err` and `raw/{step}.json` under
`.ecc-graph/health/{root name}/`; `report.md` and `health.json` are rendered from those files.
Health has no time limit and exits 0 once the report is written, whatever the steps returned.

| Step | Group | Needs | Report |
|---|---|---|---|
| `timings` | compile | cargo | total seconds, 10 slowest units |
| `dups` | compile | cargo | packages built in 2+ versions |
| `test-bins` | compile | cargo | `test` targets per package, more than 3 flagged |
| `llvm-lines` | compile | `cargo-llvm-lines` | first 15 lines for the 3 slowest workspace libs |
| `machete` | compile | `cargo-machete` | unused dependencies, output as is |
| `clippy` | robust, speed | cargo | count per package and lint |
| `audit` | robust | `cargo-audit` | vulnerability count and ids |
| `unsafe` | robust | - | lines holding `unsafe` per package, test paths excluded |
| `bloat` | speed | `cargo-bloat` | 15 largest crates for up to 3 packages with a `bin` target |

- `--only` picks groups and may repeat; without it every step runs.
- `--runner CMD` (or `ECC_HEALTH_RUNNER`) prefixes the steps that compile (`timings`, `clippy`,
  `llvm-lines`, `bloat`). `{out}` becomes the health dir relative to the git root, so
  `--runner 'heavy -p {out} --'` builds on a remote host and copies the raw files back.
- `--report-only` renders `report.md` again from the raw files without running anything.
- `ECC_HEALTH_CARGO` names the cargo binary (default `cargo`).

### Reading the report

- `## Compile time`: the total and the 10 slowest units from `cargo build --timings`; duplicate
  packages; packages with more than 3 test targets (each one links its own binary); the
  `llvm-lines` heads, where a few generic functions with many copies point at monomorphization
  cost; `machete` output. `ecc-graph rebuild-cost <file>` then uses these timings.
- `## Robustness`: clippy counts per package and lint for `unwrap_used`, `expect_used`,
  `indexing_slicing`, `panic`, `await_holding_lock` and `await_holding_refcell_ref`, then audit
  ids and `unsafe` lines. Test code is not counted.
- `## Runtime and size`: clippy counts for `perf`, `large_enum_variant`, `redundant_clone` and
  `needless_collect`, and the largest crates in each binary.
- `## Skipped`: a tool that is not installed, with its install command, such as
  `cargo install --locked cargo-machete`. Install it and rerun that group.
- `## Failed`: a step that exited non-zero without usable output, with its exit code and `.err`
  path. Read the `.err` file before trusting the other sections of that group.

The lint counts are a report, not a gate: nothing fails on them. Rank the packages by count and
read the sites before changing code.

### Follow-up queries

| Command | Answer |
|---|---|
| `ecc-graph rebuild-cost <file>` | packages that recompile when the file changes, with seconds from the last `health --only compile` run |
| `ecc-graph diff-impact [--base REV] [--depth N]` | callers of each changed definition that the diff did not touch |
| `ecc-graph tests-for [--base REV] [--nextest] [SYMBOL...]` | test functions that reach the change; `--nextest` prints the `cargo nextest run` lines |
| `ecc-graph reaches <from> <to>` | shortest call path, for example from a handler to `std::thread::sleep` |
| `ecc-graph effects <from>` | every fs, net, process, env, stdio, time, thread and panic call a function reaches |
| `ecc-graph untested [--crate C] [--all]` | functions no test reaches; the static call graph, not coverage |

Keep every `[ecc-graph]` status line in a report: it names what the answer cannot see.

### Is it paying off?

Run `ecc-graph gain` for a report of graph queries, hook catches and grep misses, with an estimate of tokens and time saved. The estimates come from the pilot calibration in `docs/code-graph/gain-calibration.md`. A miss is a grep for a name the fresh graph holds. Names under 5 characters never count, and a grep within 10 minutes of a graph query in the same session never counts, whatever it was for. A branch switch that rewrites file times reads as stale, so no misses count until the next index. Set `ECC_GAIN=0` to turn recording off; the report still reads what is already recorded.

## Examples

Compile-time report for one root, built on another host:

```text
ecc-graph health --root rust/server --only compile --runner 'heavy -p {out} --'
```

Render the report again after editing nothing but the raw files:

```text
ecc-graph health --root rust/server --report-only
```

What a change to one file costs in rebuild time:

```text
$ ecc-graph rebuild-cost rust/server/wb-views/src/spend.rs
rebuilds: 3 crates, 41.2 s
wb-views  18.4  owner
wbd  15.1  uses this file
wb-api  7.7  depends only
```
