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
A query that finds the index stale (or a root missing) starts `ecc-graph index` detached, unless
one is already running, and says so:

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
