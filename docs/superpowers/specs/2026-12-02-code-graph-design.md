# Code graph skill - design

Date: 2026-12-02. Status: approved by Roman 2026-12-03; pilot questions Q1-Q5 confirmed.

## Intent

Coding agents answer "what breaks if I change this?" by grepping and reading files, which costs
many tool calls and still misses callers. A code graph answers it in one query. ECC is where the
concept lives, as a skill plus a small CLI, so every repo that installs ECC can use it.
Workboard (`~/source/products/workboard`) is the first repo it runs on.

## Goals

- `ecc-graph`, a CLI that indexes a repo and answers `defs`, `refs`, `callers`, `callees` and
  `impact` queries from Bash.
- `skills/code-graph/SKILL.md`, telling the agent when to query the graph instead of grepping and
  how far to trust the answer.
- A measured pilot on workboard against a grep baseline.

## Non-goals

- No MCP server. Bash queries cost nothing in sessions that never use them.
- No indexer of our own. Precise indexers already exist; we consume their output.
- No edges from config, JSON or shell (hook ids, launchd plists, `wb` calls in scripts) in v1.
  The skill names them as a blind spot. A string-match pass that marks edges approximate is a
  possible v2.
- No JS/TS in the pilot. The design takes any SCIP file, so `scip-typescript` output works later
  without code changes beyond indexer discovery.
- No editor integration, no visualization.

## Anti-goals

- An answer that looks complete but is not. A stale index or an unindexed workspace must be
  reported in the output, every time.
- Something the agent has to remember to rebuild. The CLI detects staleness itself.

## Constraints

- Rust, in the ECC Cargo workspace as `crates/ecc-graph`, launched by `bin/ecc-graph` in the same
  way `bin/ecc-hook` launches the hook binary (missing binary: one hint line, exit 0).
- No network at query time. Indexing runs local tools only.
- Query latency under 1 s on workboard. Queries never wait for a rebuild. Rebuild time is
  measured and reported, with no hard limit (rust-analyzer reloads the whole root each time).
- The index lives under `<git root>/.ecc-graph/` and is added to `.git/info/exclude`, never to the
  repo's `.gitignore`.
- A repo can hold several Cargo roots that overlap. In workboard only `rust/server` is a
  workspace (9 crates). `rust/wb` and `rust/wb-tray` are standalone packages; `wb` depends on
  `server/wb-rules` and `server/wb-signals` by path, and `wb-tray` depends on `wb`. Each root is
  indexed separately, so server crates appear in more than one index (see Merging).
- Respect a root's toolchain pin (`rust-toolchain.toml`) when present; workboard has none. rust-analyzer is a rustup
  component; it is not installed on this Mac yet (`rustup component add rust-analyzer`).

## Approaches

| Approach | Accuracy | Work | Picked |
|---|---|---|---|
| SCIP from `rust-analyzer scip` + our query CLI | compiler-grade names, traits, macros as RA sees them | small: load protobuf, build maps | yes |
| Own Tree-sitter indexer | name matching only; wrong on traits, re-exports, same-named fns | large, and per language | no |
| Third-party CodeGraph MCP | unknown project; Tree-sitter based; MCP context cost | none to build | no |

Roman picked the first on 2026-12-02.

## Design

### Indexing (`ecc-graph index`)

1. Find the git root. Find Cargo roots under it: every `Cargo.toml` with a `[workspace]`
   table, plus packages that no workspace lists as a member. Skip `target/` and ignored paths.
   Builder may skip a root whose files are all covered by another root's index (in workboard,
   `rust/wb` is covered by `rust/wb-tray`); this is an optimization, not required.
2. For each workspace, run `rust-analyzer scip <dir> --output .ecc-graph/<name>.scip` from that
   directory, so its toolchain pin applies. If rust-analyzer is missing, print the install
   command and exit non-zero.
3. Write `.ecc-graph/manifest.json`: per root, the SCIP path, build time, duration, git HEAD
   and a hash of each indexed source file's content. Hashes are recorded per root, not per
   file: a file shared by several roots has one entry in each, and each root compares its own
   entries against the file on disk, so one root's rebuild never makes another look fresh.
4. `index` rebuilds only roots whose indexed files changed since the manifest. A change to a
   shared crate such as `wb-rules` makes every root that indexed it stale. One rebuilder
   (holding the lock) rebuilds the stale roots one after another, never two rust-analyzer runs
   at once.
5. Write each `.scip` and the manifest to a temp name and rename into place, so a query never
   reads a half-written index.

### Graph model

Load each SCIP file with the `scip` crate. Build, per symbol: its definition (path, line, kind),
its references, and the enclosing definition of each reference. "A calls B" means a reference to
B sits inside A's definition range.

Open risk for the first task: whether rust-analyzer fills SCIP `enclosing_range`. If it does,
use it. If it does not, compute function body ranges with `tree-sitter-rust` for indexed files
only. The task reports which path it took. Task 1 is not done until the chosen path feeds
the graph builder and the fixture test covers a call inside a nested function and a closure.

**Merging.** SCIP symbol strings are stable across indexes (package name, version, path), so
symbols merge by symbol string and occurrences dedupe by (file, range). Each file's occurrences
come from one index, its owner. The owner is the root whose `cargo metadata --no-deps` lists
the file's package as a member (for `rust/server/wb-rules/src/*`, that is `rust/server`, even
though `rust/wb` also indexes it). A file whose package no root lists as a member goes to the
root with the shortest path that indexed it, ties broken by path order, so ownership never
depends on build order.

**Trait methods (my call).** `callers` and `impact` for an impl method return two groups: direct
calls to that impl, and calls through the trait method (generics, `dyn`) marked
`via trait Foo::bar - may dispatch to other impls`. SCIP links impl and trait through its
implementation relationship. Asked about the trait method itself, they return every call through
the trait plus the list of impls. Impact should over-report rather than miss a caller.

Symbol input accepts a bare name (`resolve_tenant`), a qualified path (`wb_core::tenant::resolve`)
or `file:line`. A bare name matching several symbols lists them and asks for one.

### Queries

```
ecc-graph defs <name>
ecc-graph refs <symbol>
ecc-graph callers <symbol> [--depth N]      default 1
ecc-graph callees <symbol>
ecc-graph impact <symbol> [--depth N]       default 3; transitive callers grouped by crate and
                                            file, test functions marked
```

Output is one line per hit, `path:line  enclosing_symbol`, sorted by path. `--json` for scripts.
Every query first prints a status line when something limits the answer:

```
[ecc-graph] stale: 3 files changed since index (run: ecc-graph index)
[ecc-graph] not indexed: rust/wb-tray
```

Queries run against the last good index even when it is stale; they never block on a rebuild.
A query that finds the index stale (or a root missing) starts `ecc-graph index` detached at nice 10, so
queries keep the CPU while it runs, unless one is already running, and says so:

```
[ecc-graph] stale: 3 files changed; rebuild started (last took 48 s), answering from old index
[ecc-graph] stale: rebuild running for 20 s, answering from old index
```

A lock file in `.ecc-graph/` holds the rebuilder's pid; a lock whose pid is dead is taken over.
Roman chose automatic background rebuild on 2026-12-03.

### Skill

`skills/code-graph/SKILL.md` with When to Use, How It Works, Examples:

- Call it as `ecc-graph` if it is on `PATH`, else `~/.local/share/ecc-plugin/bin/ecc-graph`
  (my call; the lean plugin copy gains `target/release/ecc-graph` and `code-graph` joins
  `~/.local/share/ecc-plugin-keep.txt`). The pilot runs against that installed copy.
- Use before renaming, deleting, moving or changing the signature of a symbol, and for "what
  calls X" or "what breaks if". Use grep for text, strings, config and docs.
- A stale line means the answer may miss recent edits; for a change that touches freshly edited
  code, rerun the query once the rebuild line is gone.
- Trust: complete for Rust calls that rust-analyzer resolves. Blind to config, shell, JSON, string
  ids, and calls through `dyn Trait` beyond the trait method itself. Follow up those with grep.

## Pilot and acceptance

Recorded in `docs/code-graph/pilot-workboard.md`.

Method (Roman chose 2026-12-03): five real changes in workboard, at least
one crossing crates in `rust/server` and one involving a trait method. Before `ecc-graph` exists,
a separate agent writes the answer key by hand with grep and reading. Two arms, same model and
plugin, differing only in the code-graph skill; 3 runs per question per arm (30 runs) through
the `agent-eval` skill.

Questions (workboard at 14e3d61d; Q2 and Q3 Roman's, Q1, Q4, Q5 mine; all confirmed 2026-12-03):

- Q1: add a `plan` argument to `wb_rules::Prices::cost`. Which impls change, and which call
  paths reach `cost` through the trait? Crosses `rust/server` and `rust/wb`.
- Q2: retire the old read path after the aggregate read switch (about 2026-12-12): delete
  `agg::on()`, the `Source` enum and every old-path branch (55 branches in 16 wb-views files;
  `source()` also used in wbd `main.rs`, `agg_parity.rs` and wb-core tests). Which functions are
  reachable only from the old branches and become dead code? The key doubles as that task's
  checklist.
- Q3: change the signature of `wb_views::findings::session_items` (stand-in change). Which
  callers break? `wb_rules::session_items`, called from inside it at `findings.rs:119`, must not
  be reported.
- Q4: rename `wb_rules::rules::combined`. Every site, across roots; `combine` shares the prefix.
- Q5: change what `wb_rules::rules::session_items` returns. Which wbd endpoints and tests are
  affected, to depth 3? Q3 and Q5 sit on opposite sides of one name; each key excludes the other.

The raw-table drop is not a pilot question: its references are table names in SQL strings.

1. The graph finds every caller in the answer key for all five questions. The key lists sites
   in two classes. **Required**: direct calls, method calls through a trait bound or `dyn`
   whose target is the asked-about trait method, struct literals and paths that the change
   breaks. **Allowed**: sites that may dispatch to the impl but are not certain to. Recall is
   measured on Required only; Allowed and other extra hits are counted and reported as noise,
   never as failures. For Q3 and Q5, a site of the other `session_items` counts against the
   tool. For Q2, Required is each function whose every caller lies on the old path.
2. The skill arm's median tool calls per question are at least 40% below the grep arm's. Tokens
   and wall time recorded.
3. Query latency under 1 s on workboard; rebuild time reported.
4. A stale index and a missing root each show the status line and start a rebuild (test both).

## Work breakdown (effort tags)

1. `effort: medium` - crate skeleton, graph model and SCIP loading; settle the enclosing-range
   question. New module boundaries and types.
2. `effort: medium` - root discovery, indexer runs, manifest, staleness, background rebuild with
   lock and atomic swap. Process orchestration across several modules.
3. `effort: low` - query commands and output formats against the model from task 1.
4. `effort: low` - `bin/ecc-graph` launcher, copying `bin/ecc-hook`; add the binary and skill to
   the lean plugin copy and keep list.
5. Answer key for Roman's five questions, written before tasks 1-4 start (separate agent).
   The agent's prompt, the key schema (`question, path, line, class, reason`) and the key
   itself are committed as `docs/code-graph/pilot-key.json` first; its commit hash goes in
   the pilot report. Agents building tasks 1-4 do not get the key, and the key is not edited
   after that commit; a mistake found later is recorded as an erratum, scored both ways.
6. Skill file and the pilot runs (not Rust).

## Left to the builder

- SCIP decode per query vs a cached derived graph: decode per query unless it breaks the 1 s
  budget on workboard.
- CLI argument library: `clap` unless ECC already standardizes on something else.
- Test layout under `crates/ecc-graph/tests/`, with a small fixture workspace.

## Addendum 2026-12-03: refactoring queries

Roman approved two queries for dead code and crate splits on 2026-12-03, after the pilot.

### `ecc-graph unused [--crate C]`

Lists `pub` items (functions, methods, structs, enums, traits) with no reference outside their
own definition range and outside test code. Visibility comes from the definition's source line
(`pub`, `pub(crate)`, `pub(super)` count; private items are left to the compiler's dead-code
lint). Trait impl methods are skipped, since a call through the trait reaches them. Output is
`path:line  display` sorted by path, under the header `candidates (check before deleting):`;
`--crate` limits to one crate, `-` read as `_`. Items whose only references are in tests are
included and marked `[tests only]`.

Blind spots, printed as one `[ecc-graph] unused cannot see: ...` status line and listed in the
skill: `main` and binary entry points, handlers registered by macros or attributes, calls
through `dyn Trait` and generic trait impls, serde and other derive-generated use, `extern` and
FFI exports, and callers in config, shell, JSON or other repos. `main` and `#[test]` functions
never appear in the list.

A struct, enum or trait's own references are those inside its definition, inside its members,
and on impl headers whose target is the type, the last two only when the reference sits in the
type's own crate. An impl in another crate counts as a use. Impl headers are read from source:
`impl`, `unsafe impl`, generics with `->`, qualified targets, trailing `//` comments, and a
`for Type` line right after an `impl Trait` line. A dead trait whose only uses are impls is not
listed, since its impl headers count as uses. An unreadable definition file is reported as
`cannot read X; its items are skipped`; an unreadable file that only holds references is read
as plain uses and not reported.

### `ecc-graph deps <module path>`

`<module path>` is a qualified module (`wb_rules::spend`) or a file path; items are every def
whose display starts with the module path (or that sits in the file). Three groups:

- `needs:` external symbols referenced from inside the module, grouped by crate: what a new
  crate built from this module would depend on.
- `used by:` references to the module's items from outside it, grouped by crate, one
  `path:line  enclosing` line each: what would depend on the new crate.
- `cycle:` printed only when some crate appears in both groups (or the module's own crate
  appears in both, which it does whenever the rest of the crate both uses and is used by the
  module). Names each crate and one example edge each way. No `cycle:` line means splitting is
  cycle-free at crate level.

Both commands take `--json` (`{"status": [...], "hits": [...]}`, each hit gains a `group`) and
the usual status lines, exit codes and stale handling.

### Acceptance

Fixture tests in `crates/ecc-graph/tests/`: `unused` lists an uncalled `pub fn`, omits one
called from another crate, marks a test-only one, omits trait impl methods and `main`; `deps`
on a fixture module reports needs and used-by per crate, and a cycle when the module's crate
both calls into it and is called from it. SKILL.md documents both with their blind spots.

Work breakdown: task 7 `effort: low` (`unused`), task 8 `effort: low` (`deps`), both commands
over the existing model.

## Addendum 2026-12-03: Rust inspection

Roman asked on 2026-12-03 for a plan covering three additions: queries over a diff (A), a health
report from cargo tools (B), and reachability queries (C). A fourth item (T) comes from the
verification of the code-graph final run and is a precondition for A and C. Plan:
`docs/superpowers/plans/2026-12-03-rust-inspection.md`.

### T: library and test-target twins

A SCIP symbol is the same string for every target of a package, so `wb_views::filters` names
both the library module and the `filters` module of the test target `tests/tt4_views.rs`. On
workboard at 14e3d61d this gives wrong answers today: `tests/tt4_views/serve.rs:169`
(`wb_views::filters::VIEWS`) is filed under the test-target module, `deps wb_views::filters`
counts the test file's items as module members (2 `needs:` lines under `tests/`), and
`wb_views::overview::view` is ambiguous between the library function and a test helper.

- **Reference target.** For a reference to a symbol defined in more than one file:
  1. the reference file belongs to another package: the library's definition (lowest target rank);
  2. the path text at the reference starts with the package's lib name (`-` read as `_`): the
     library's definition, also when the reference file holds its own copy;
  3. the path starts with `crate`, `self` or `super`: the rule in force today (own file, then the
     closest ancestor dir);
  4. a bare name: the `use` statement in the same file that names it decides by its first
     segment under rules 2 and 3; with no such `use`, rule 3.
  A token on a `use` line is read from the first segment of its `use` statement.
- **Resolve.** A name or path that matches one definition outside test paths and one or more
  inside them resolves to the one outside. The others stay reachable by `path:line`.
- **`deps` members.** When a module path matches definitions both outside and inside test paths,
  only those outside are members.
- **Load filter.** A `.scip` file is loaded only when the manifest holds an entry of that name
  with the same dir.

Limits kept and listed in NOTES.md: a package whose `[lib] name` differs from its package name,
a glob import, and a tie between `src/lib.rs` and `src/main.rs` for a `crate::` path.

Done =

- T1: on workboard-pilot `refs wb_views::filters` exits 0 and lists
  `rust/server/wb-views/tests/tt4_views/serve.rs:169` and
  `rust/server/wb-views/tests/tt4_views/filters.rs:76`.
- T2: `deps wb_views::filters` has no line under a `tests/` dir in its `needs:` group.
- T3: `callers wb_views::overview::view` exits 0 (no `ambiguous:` line). All three under 1 s.

### A: queries over a diff

**Changed set.** `--base REV` (default `HEAD`) is compared with the working tree:
`git diff -U0 <merge-base of REV and HEAD> -- '*.rs'`, plus untracked `.rs` files as whole-file
changes. Per file the index decides which side of the diff its line numbers belong to: the
working file's SHA-256 equals the manifest hash - new-side ranges; else the base blob's SHA-256
equals it - old-side ranges; else the file is unmapped, as is a file the manifest does not list.
A deleted file counts every function the index holds for it. A definition is changed when a changed
line is its own definition line, or lies in its body and in no smaller function body. Modules
and the crate root never count. A hunk with no lines on the mapped side counts
for the smallest function whose body holds both its anchor line and the next one, else as one
line outside any function.

Status lines, in this order after the freshness lines:

- `[ecc-graph] changed: {n} defs in {f} files against {base}`
- `[ecc-graph] unmapped: {path}` once per file whose index is from another version
- `[ecc-graph] {n} changed lines outside any function (types, consts, impl headers, macros): {files}`

**`ecc-graph diff-impact [--base REV] [--depth N]`** (depth default 1). For each changed
definition, its callers whose enclosing definition is not itself changed. Output: one group per
changed definition, header `{display} ({path}:{line}):`, then the usual hit lines. Changed
definitions with no such caller go on one status line
`[ecc-graph] no callers outside the change: {display}, {display}`. No changed definition:
`[ecc-graph] changed: 0 defs in 0 files against {base}`, exit 0.

**`ecc-graph tests-for [--base REV] [--nextest] [SYMBOL...]`.** Test functions that reach the
changed definitions (or the given symbols) through any number of calls, trait dispatch included
as in `impact`. A test function is a function whose attribute lines, directly above its
definition, hold an attribute whose last path segment is `test`, `rstest` or `test_case`.
Output: `path:line  display` of each test function, grouped by package. Targets no test reaches:
`[ecc-graph] no test reaches: {display}, {display}`.

With `--nextest` stdout holds, after the status lines, one line per Cargo root:
`cargo nextest run --manifest-path {root dir}/Cargo.toml -E '{expr}'`, where `{expr}` joins
`(package(={package}) & ({tests}))` with ` | `, `{tests}` joins `test(={name})` with ` | `, and
`{name}` is the display after the first `::`. An `rstest` or `test_case` function is written
`test(/^{name}::/)`. More than 40 tests in a package collapse to `package(={package})`. No test
at all: no command line, exit 0.

Blind spot line for both: `[ecc-graph] diff queries cannot see: callers through macros or
attributes that register handlers, dyn dispatch on traits from other crates, doctests, callers in
other repos`.

`commands/rust-review.md` and `agents/rust-reviewer.md` gain one step that runs `diff-impact`
and `tests-for` and reads the callers the diff did not touch. The Tier 1 line in Roman's global
rules changes only on his word; the proposed text is in the plan.

Done =

- A1: fixture tests for the three hash cases (new side, old side, unmapped), an untracked file,
  and a deleted file pass.
- A2: on workboard-pilot with one function body line edited in
  `rust/server/wb-views/src/spend.rs`, `diff-impact` exits 0 under 1 s and prints a `changed: 1 defs`
  line; `tests-for --nextest` prints one `cargo nextest run` line or the `no test reaches` line.
  The edit is reverted by the gate.
- A3: `rust-review` command and agent name both commands; SKILL.md has both rows.

### B: `ecc-graph health`

`ecc-graph health [--root DIR] [--only compile|robust|speed]... [--report-only] [--runner CMD]`
runs cargo tools on one Cargo root (the root holding the cwd, or `--root`, which may also name a
directory with a `Cargo.toml` that discovery skips, such as a test fixture; with several roots and
none chosen: `[ecc-graph] health needs a Cargo root: cd into one or pass --root (roots: {dirs})`,
exit 2). Collection and report are separate: each step writes `raw/{step}.out`, `raw/{step}.err`
and `raw/{step}.json` (`step, argv, exit, seconds, skipped`) under
`<git root>/.ecc-graph/health/{root name}/`; `report.md` and `health.json` are rendered from those
files, and `--report-only` renders without running anything. `--runner` (or `ECC_HEALTH_RUNNER`)
is a command prefix for the steps that compile (`timings`, `clippy`, `llvm-lines`, `bloat`), with
`{out}` replaced by the health dir relative to the git root (`heavy -p {out} --`). `ECC_HEALTH_CARGO`
names the cargo binary (default `cargo`). Health has no time limit and exits 0 once the report is
written, whatever the steps returned.

| Step | Group | Needs | Command | Report |
|---|---|---|---|---|
| `timings` | compile | cargo | `cargo build --workspace --timings --target-dir target/health` | total seconds, 10 slowest units |
| `dups` | compile | cargo | `cargo tree --workspace -d --prefix depth --format {p}` | packages built in 2+ versions |
| `test-bins` | compile | cargo | `cargo metadata --no-deps --format-version 1` | `test` targets per package, more than 3 flagged |
| `llvm-lines` | compile | `cargo-llvm-lines` | `cargo llvm-lines -p {package} --lib` for the 3 slowest workspace libs | first 15 lines each |
| `machete` | compile | `cargo-machete` | `cargo machete` | output as is |
| `clippy` | robust, speed | cargo | `cargo clippy --workspace --message-format=json -- {lints}` | count per package and lint |
| `audit` | robust | `cargo-audit` | `cargo audit --json` | vulnerability count and ids |
| `unsafe` | robust | - | source scan | lines holding the `unsafe` keyword per package, test paths excluded |
| `bloat` | speed | `cargo-bloat` | `cargo bloat --release --crates -n 15 --message-format json -p {package}` for up to 3 packages with a `bin` target | 15 largest crates each |

Clippy lints, all as `-W`: robust `clippy::unwrap_used`, `clippy::expect_used`,
`clippy::indexing_slicing`, `clippy::panic`, `clippy::await_holding_lock`,
`clippy::await_holding_refcell_ref`; speed `clippy::perf`, `clippy::large_enum_variant`,
`clippy::redundant_clone`, `clippy::needless_collect`. No `--all-targets`, so test code is not
counted. The counts are a report; nothing fails on them.

A tool that is not installed is a skipped step with its install command
(`cargo install --locked cargo-llvm-lines`), listed under `## Skipped`. A step that exits
non-zero without usable output is listed under `## Failed` with its exit code and `.err` path.
The `timings` step copies `cargo-timing.html` to `raw/timings.html` and removes `target/health`. Report sections: `# Rust health: {root dir}`,
`## Compile time`, `## Robustness`, `## Runtime and size`, `## Skipped`, `## Failed`.

Skill `skills/rust-health/SKILL.md` documents the command, the steps and how to read each
section. No new slash command or agent.

Done =

- B1: fixture tests parse a `cargo-timing.html` holding `const UNIT_DATA = [...]`, clippy JSON
  lines, `cargo tree -d` output, `cargo metadata` targets, `cargo audit --json` and
  `cargo bloat` JSON into the `health.json` fields named in the plan.
- B2: with a cargo whose `--list` output lacks `machete`, the report lists `machete` under `## Skipped`
  with `cargo install --locked cargo-machete`, and the exit code is 0.
- B3: on workboard-pilot `health --root rust/server --only compile` writes a `report.md` whose
  `## Compile time` section holds a total and 10 unit lines.
- B4: `skills/rust-health` is registered (install module, stack mapping, triggers, counts).

### C: reachability

**`ecc-graph reaches <from> <to>`.** Shortest call path. `<from>` is a function, or a module
path or file (every function in it, as in `deps`). `<to>` is an indexed symbol, or a path of a
symbol outside the index (`std::thread::sleep`, `Option::unwrap`), matched against the display of
referenced symbols with no definition: the last segments are equal and the other segments of
`<to>` appear in the display in order (`std` also matches `core` and `alloc`), generic arguments
and a trailing `!` ignored. A re-export path such as `std::thread::sleep` names a symbol whose
display is `std::thread::functions::sleep`, so a suffix match would miss it. A step follows a reference inside a function body to a function or method; a trait
method also leads to each of its impls. Output: `[ecc-graph] reaches: {from} -> {to} in {n} calls`,
then one hit line per call site from first to last. No path:
`[ecc-graph] no call path from {from} to {to}`, exit 0. `<to>` matching nothing:
`[ecc-graph] no symbol matches {to}`, exit 2.

**`ecc-graph untested [--crate C] [--all]`.** Functions and methods that no test function
reaches through calls (same steps as `reaches`, starting from every test function as defined in
A). Default: `pub` ones; `--all` adds private ones and trait impl methods. `main`, test code and
test functions are never listed. Status lines `[ecc-graph] {r} of {m} functions reached by tests`
and `[ecc-graph] untested cannot see: handlers registered by macros or attributes, dyn dispatch
on traits from other crates, doctests, tests in other repos; this is the static call graph, not
coverage`. Header `not reached by any test:`, then `path:line  display` lines.

**`ecc-graph rebuild-cost <file>`.** The package that owns the file and every workspace package
that depends on it, directly or through others, across Cargo roots. Per package: seconds from
the `timings` data of the last `health` run (`-` when there is none) and one of `owner`,
`uses this file` (holds a non-import reference to a definition in the file) or `depends only`.
First line `rebuilds: {n} crates, {s} s` (`{s}` is `-` without timings), then
`{package}  {seconds}  {relation}` sorted by seconds descending, then name. Status line without
timings: `[ecc-graph] no timings: run ecc-graph health --only compile`. Under 2 s on workboard.

All three take `--json`; `rebuild-cost` adds a `crates` array and `total_seconds`.

Done =

- C1: fixture tests: a path through a trait method to its impl, a path to `std::thread::sleep`
  and to `Option::unwrap`, no path, a cycle in the call graph, an unknown `<to>`.
- C2: fixture tests: `untested` lists an uncalled `pub fn`, omits one a test reaches through two
  calls, and `--all` adds a private one; the count line is right.
- C3: fixture tests: `rebuild-cost` on a fixture file names the owner and its dependents with
  the right relation, with and without timings.
- C4: on workboard-pilot `reaches rust/server/wbd/src/main.rs std::env::var`, `untested --crate wb-views` and
  `rebuild-cost rust/server/wb-views/src/spend.rs` exit 0, the first two under 1 s, the third
  under 2 s.

Work breakdown: T `effort: medium`; A changed set `medium`, `diff-impact` `low`, `tests-for`
`medium`, review wiring not Rust; B framework `medium`, robust steps `low`, remaining steps and
skill `low`; C `reaches` `medium`, `untested` `low`, `rebuild-cost` `low`.
