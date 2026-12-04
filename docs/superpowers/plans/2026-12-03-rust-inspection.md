# Rust Inspection Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give `ecc-graph` queries over a diff (`diff-impact`, `tests-for`), a health report built
from cargo tools (`health`), and reachability queries (`reaches`, `untested`, `rebuild-cost`),
after fixing how references to library and test-target twins are filed.

**Architecture:** Everything stays in `crates/ecc-graph`. The diff and reachability commands are
new query modules over the loaded `Graph` (`changed.rs`, `testfns.rs`, `reach.rs`), dispatched
from `run_query`. `health` is a separate module tree (`src/health/`) that runs cargo tools,
saves their raw output under `.ecc-graph/health/`, and renders a report from the saved files; it
never loads the graph. `rebuild-cost` joins the graph with `cargo metadata` and the saved timings.

**Tech Stack:** Rust (cargo 1.96.1), existing dependencies only (`scip`, `serde`, `serde_json`,
`thiserror`, `sha2`, `libc`, `clap`), `git`, `cargo`, `cargo-nextest`, `cargo-audit`,
`cargo-bloat`; `cargo-llvm-lines` and `cargo-machete` when installed.

**Spec:** `docs/superpowers/specs/2026-12-02-code-graph-design.md`, section
"Addendum 2026-12-03: Rust inspection" (parts T, A, B, C). Output copy, status lines and
"done =" conditions are there; this plan does not repeat them.

## Global Constraints

- Worktree `~/source/products/ECC-wt/code-graph`, branch `code-graph`. Never `main`, never pushed.
  One local checkpoint commit per task, conventional prefix, no Claude attribution. Never stage
  `yarn.lock` or `.opencode/agents/`; stage files by name.
- No new crate dependencies. `Result` with `thiserror` (`GraphError`), no `unwrap` outside tests.
- No code comments in Rust or tests, except a one-line test docstring naming the requirement.
- Every query except `health` stays under 1 s on workboard-pilot (`rebuild-cost` under 2 s),
  never waits for a rebuild, and makes no network call.
- Status lines start with `[ecc-graph]` and a space. Hit lines are `{path}:{line}  {enclosing_symbol}`, sorted by
  path then line. Each new command has one blind-spot status line, inserted first like
  `UNUSED_BLIND`. `--json` is `{"status":[...],"hits":[...]}` plus the extra keys the spec names.
- A cargo tool that is missing is a skipped step with its install command. Nothing in `health`
  installs a tool.
- Assertions come from the spec addendum or from fixture source read by hand, never from running
  the code. Fixture changes regenerate the `.scip` files with `tests/fixtures/regen.sh`.
- Gate scripts `tools/gates/ri-t<N>.sh` are written from the task's "done =" before the code, one
  PASS/FAIL line per condition with the measured number, exit 0 or 1, in the style of
  `tools/gates/cg-t7.sh` (`cg-time.sh` `fastest`, `ECC_GRAPH_BIN` default
  `target/release/ecc-graph`, workboard-pilot at `$HOME/source/products/workboard-pilot`, logs
  under `target/ri-gates/`). The author of a gate does not run it. Gates leave workboard-pilot's
  tracked files unchanged.
- Test mode `end` (`~/.claude/ref/plan-testing.md`): between tasks only `cargo check -p ecc-graph`,
  `cargo clippy -p ecc-graph --all-targets -- -D warnings`, and a low task's acceptance
  `cargo test`. No suite and no gate until the final run.
- Docs: no home paths (write `~`), markdownlint clean, no em or en dashes.
- Agent briefs: `implementer`, no `model` override, effort from the task's tag; commit and report
  when done, do not start the next task; long output to files, never under `/tmp`; no sleep over
  270 s; end the turn once.

## Review Focus

1. The index predates the diff (a file edited after the last rebuild): changed lines map through
   the old side of the diff and never land on a neighbouring function. Test in Task 2.
2. A diff that holds only an untracked file or only a deleted file still gives a changed set, with
   no error. Test in Task 2.
3. `tests-for --nextest` with tests in two Cargo roots prints one runnable line per root, and a
   package with more than 40 tests collapses to `package(=p)`. Test in Task 3.
4. A cargo tool that is missing, or exits non-zero, during `health`: the report is still written,
   the step is listed under `## Skipped` or `## Failed`, exit 0. Test in Task 4.
5. A cycle in the call graph during forward reach ends, and a `<to>` that matches nothing exits 2
   with `no symbol matches`. Test in Task 5.

## File Structure

| File | Responsibility | Task |
|---|---|---|
| `src/load.rs` | reference target for twins (`Lead`, `Keys::target`), `display_of` | 1, 5 |
| `src/main.rs` | load filter, new `Command` arms | 1 to 10 |
| `src/changed.rs` | diff hunks, side mapping, changed definitions | 2 |
| `src/testfns.rs` | test-function detection, `tests_for`, nextest lines | 3 |
| `src/health/mod.rs`, `collect.rs`, `parse.rs`, `report.rs` | health steps, raw files, parsers, report | 4, 7, 8 |
| `src/reach.rs` | forward reach, `reaches`, `untested` | 5, 9 |
| `src/cost.rs` | `rebuild-cost` | 10 |
| `src/query.rs` | `resolve`, `deps_members`, `diff_impact`; `Sources` and `Walk` become `pub(crate)` | 1, 3, 6 |
| `src/output.rs` | renderers for the new commands | 3, 5, 6, 9, 10 |
| `src/roots.rs` | `packages` (name, dir, path deps per package) | 10 |

All paths above are under `crates/ecc-graph/`. Tests live in `crates/ecc-graph/tests/`
(`graph.rs`, `query.rs`, `index.rs`, new `diff.rs`, `health.rs`, `reach.rs`), with helpers in
`tests/common/mod.rs`. Order: medium tasks first (1 to 5), then low (6 to 10), then the two
tasks that are not Rust.

---

### Task 1: library and test-target twins, load filter (`effort: medium` - two modules, source reading at load)

**Files:** modify `src/load.rs`, `src/query.rs`, `src/main.rs`; tests `tests/graph.rs`,
`tests/query.rs`, `tests/index.rs`; `NOTES.md`; `skills/code-graph/SKILL.md`; create
`tools/gates/ri-t1.sh`.

**Interfaces:**

- Consumes: `Keys { shared }`, `Keys::target(symbol, from)`, `target_rank`, `ancestor_depth`,
  `import_lines`, `Span::from_scip` (start line and column), `Parsed::of(symbol).crate_name`.
- Produces, in `load.rs`:
  - `enum Lead { Lib, Own }`
  - `fn lead(text: &[String], line: u32, col: u32, name: &str, lib: &str) -> Lead` - walks left from
    `col` over `ident::` segments to the first segment; `lib` gives `Lead::Lib`; `crate`, `self`,
    `super` give `Lead::Own`; a token on an import line uses the first segment of its `use`
    statement; a bare `name` uses the first segment of the `use` statement in `text` that holds
    `name` as a whole identifier; anything else `Lead::Own`. A column that is not a char boundary
    gives `Lead::Own`.
  - `Keys::target(&self, symbol: &'a str, from: &str, lead: Lead, same_package: bool) -> Cow<'a, str>` -
    spec rules 1 to 4: `!same_package` or `Lead::Lib` returns the key of the lowest-rank file when
    its rank is 0, else falls through to today's rule.
  - `add_document` computes `same_package` (crate name of the document's own definitions equals
    `Parsed::of(symbol).crate_name`; a document with no definitions counts as the same package)
    and `lead` only for symbols in `keys.shared`. `link_traits` passes `Lead::Own, true`.
- Produces, in `query.rs`: `resolve` returns `Resolved::One` when the matches hold exactly one
  definition with `is_test == false`; `deps_members` drops members with `is_test` when the module
  path also matches a definition outside test paths.
- Produces, in `main.rs`: the load filter uses `is_some_and(|e| e.dir == r.dir)`.

- [ ] Step 1: write `tools/gates/ri-t1.sh` from spec T1 to T3 (do not run): `refs wb_views::filters`
  exit 0 and both `serve.rs:169` and `tt4_views/filters.rs:76` present; `deps wb_views::filters`
  with 0 lines under `tests/` in the `needs:` groups; `callers wb_views::overview::view` exit 0
  and no `ambiguous:`; each under 1 s.
- [ ] Step 2: failing tests in `tests/graph.rs`, synthetic index plus source files on disk in the
  style of `ref_from_module_file_goes_to_closest_target`. Package `p`: `p/src/lib.rs`
  (`pub fn connect() {}`), `p/tests/a.rs` (`fn connect() {}`), one symbol for both.
  - `lib_path_from_test_module_goes_to_lib`: `p/tests/common/mod.rs` calls `p::connect()`;
    `callers` of the lib `connect` holds that line, `callers` of the `tests/a.rs` one is empty.
  - `crate_path_from_test_module_stays_in_test_target`: `p/tests/a/util.rs` calls
    `crate::connect()` with the twin in `p/tests/a.rs`; the hit is under the `tests/a.rs` one.
  - `imported_lib_name_goes_to_lib`: `use p::connect;` then bare `connect()` in
    `p/tests/common/mod.rs`; the call line is under the lib one.
  - `def_file_calling_lib_twin_goes_to_lib`: `p/tests/a.rs` itself calls `p::connect()`; the hit
    is under the lib one.
  - `other_package_ref_goes_to_lib_not_build_script`: `p/build.rs` and `p/src/lib.rs` both define
    `setup`, package `q` at `p/q/src/lib.rs` calls `p::setup()`; the hit is under the lib one.
- [ ] Step 3: failing tests in `tests/query.rs` (synthetic graphs, as `two_trait_graph`):
  `resolve_prefers_library_over_test_twin` (`resolve(g, "p::connect")` is `One` at
  `p/src/lib.rs`; `resolve(g, "p/tests/a.rs:1")` is `One` at the twin) and
  `deps_members_skip_test_twin` (`deps(g, "p::m")` has no `needs` hit whose path is under
  `p/tests/`).
- [ ] Step 4: failing tests in `tests/index.rs`: `scip_without_manifest_entry_is_not_loaded`
  (index the fixture repo, remove the `ws` entry from the manifest and keep its `.scip`; a
  `defs total` run prints no hit under `ws/`) and `manifest_entry_for_other_dir_is_not_loaded`
  (rewrite the `ws` entry's `dir`; same assertion).
- [ ] Step 5: implement. Record in `NOTES.md`: `Document.position_encoding` as rust-analyzer
  writes it, and the limits the spec lists. `cargo check`, `cargo clippy`.
- [ ] Step 6: SKILL.md: one blind-spot sentence on twins (a test-target copy is reached by
  `path:line`). Commit `fix(ecc-graph): file twin references by path lead` including the spec
  addendum and this plan.

### Task 2: changed set (`effort: medium` - new module, git plumbing, three hash cases)

**Files:** create `src/changed.rs`, `tests/diff.rs`, `tools/gates/ri-t2.sh`; modify `src/lib.rs`,
`src/model.rs`.

**Interfaces:**

- Consumes: `roots::git(git_root, args) -> Option<String>`, `Manifest` /
  `RootEntry.files: BTreeMap<String, String>` (path to SHA-256), `manifest::sha256_hex`,
  `manifest::hash_file`, `Def.body`, `Kind`.
- Produces:
  - `model.rs`: `pub fn fn_at(&self, path: &str, line: u32) -> Option<&Def>` on `Graph` - the
    `Function` or `Method` whose definition line is `line`, else the one with the smallest body
    holding `line`.
  - `changed.rs`:

    ```rust
    pub struct Changed {
        pub defs: Vec<String>,
        pub files: usize,
        pub unmapped: Vec<String>,
        pub outside: usize,
        pub outside_files: Vec<String>,
        pub base: String,
    }
    pub fn changed(g: &Graph, git_root: &Path, manifest: &Manifest, base: Option<&str>)
        -> Result<Changed, GraphError>;
    pub fn status_lines(c: &Changed) -> Vec<String>;
    pub(crate) struct Hunk { pub path: String, pub old: (u32, u32), pub new: (u32, u32) }
    pub(crate) fn hunks(diff: &str) -> Vec<Hunk>;
    ```

    `defs` holds symbols (graph keys), sorted and unique. `base` is the short hash of the merge
    base. A `git` failure for an unknown `--base` is `GraphError::Git { message }` (new variant),
    rendered `[ecc-graph] git: {message}`, exit 2.

- [ ] Step 1: `tools/gates/ri-t2.sh` (do not run): `cargo test -p ecc-graph --test diff` exit 0
  with the count of passed tests (spec A1).
- [ ] Step 2: failing unit tests for `hunks` in `changed.rs`: `@@ -10,2 +10,3 @@` gives old
  `(10, 11)`, new `(10, 12)`; `@@ -5,0 +6,2 @@` gives old `(5, 5)`, new `(6, 7)`;
  `@@ -7 +7 @@` gives `(7, 7)` both; a `rename to` header sets `path` to the new path.
- [ ] Step 3: failing tests in `tests/diff.rs` on a copy of the fixture (`copy_dir`, `git_init`,
  fake indexer through `runner`), each asserting on `changed(..)`:
  - `new_side_when_index_is_current`: change one body line of `total` in `ws/alpha/src/lib.rs`
    in place, reindex; `defs` is the symbol of `alpha::total` only.
  - `old_side_when_index_predates_edit` (Review Focus 1): after indexing, insert three lines at
    the top of the file and change one body line of `total`; no reindex; `defs` is `alpha::total`
    only and `unmapped` is empty.
  - `unmapped_when_index_matches_neither`: edit, reindex, edit the same file again; `unmapped`
    holds the path and `defs` is empty.
  - `untracked_file_counts_whole` (Review Focus 2): `ws/beta/src/lib.rs` left out of the commit;
    `defs` holds every function of that file (`never_called` and `only_tested` among them).
  - `deleted_file_counts_its_functions` (Review Focus 2): delete `ws/gamma-tools/src/lib.rs`
    from the working tree; `defs` holds `gamma_dead` and `used_by_integration`.
  - `lines_outside_functions_are_counted`: change the `struct A` line; `defs` empty, `outside` 1.
  - `unknown_base_is_an_error`: `base = Some("no-such-rev")` gives `GraphError::Git`.
- [ ] Step 4: implement, `cargo check`, `cargo clippy`. Commit `feat(ecc-graph): changed set from git diff`.

### Task 3: `ecc-graph tests-for` (`effort: medium` - new module, source attributes, expression building)

**Files:** create `src/testfns.rs`, `tools/gates/ri-t3.sh`; modify `src/query.rs` (`Sources`,
`Walk` to `pub(crate)`), `src/main.rs`, `src/output.rs`, `src/lib.rs`, `tests/query.rs`,
`skills/code-graph/SKILL.md`.

**Interfaces:**

- Consumes: `changed`, `status_lines` (Task 2); `Walk::run(g, d, u32::MAX, true, ..)`;
  `Sources::line`; `RootIndex { name, dir, members }`; `resolve`.
- Produces, in `testfns.rs`:

  ```rust
  pub enum TestKind { Plain, Cases }
  pub(crate) fn test_kind(src: &mut Sources, d: &Def) -> Option<TestKind>;
  pub struct TestFn { pub hit: Hit, pub package: String, pub name: String, pub cases: bool }
  pub struct TestsFor { pub tests: Vec<TestFn>, pub unreached: Vec<String> }
  pub fn tests_for(g: &Graph, targets: &[&Def], root: &Path) -> TestsFor;
  pub fn nextest_lines(tests: &[TestFn], roots: &[RootIndex]) -> Vec<String>;
  ```

  `test_kind` reads the lines above `d.loc.line` while they start with `#[` (blank lines and
  `///` lines skipped): last path segment `test` gives `Plain`, `rstest` or `test_case` gives
  `Cases`. `name` is the display after the first `::`. `package` is `Def.crate_name`. A root owns
  a test when its `dir` is a prefix of the hit path (longest wins).
- Produces, in `main.rs`: `Command::TestsFor { base: Option<String>, nextest: bool, symbols: Vec<String> }`
  and `const DIFF_BLIND` (spec copy). With `symbols`, the changed set is not computed.

- [ ] Step 1: `tools/gates/ri-t3.sh` (do not run), spec A2 second half: in workboard-pilot append
  a space to the first body line of `finite` in `rust/server/wb-views/src/spend.rs`, run
  `tests-for --nextest`, restore the file with `git checkout -- <file>` in a `trap`; PASS when
  exit 0, under 1 s, and stdout holds a `cargo nextest run --manifest-path rust/server/Cargo.toml`
  line or the `no test reaches` line.
- [ ] Step 2: failing tests in `tests/query.rs`:
  - `tests_for_finds_unit_and_integration_tests`: targets `beta::tally::sum` gives the test
    `tallies` in `ws/gamma-tools/tests/it.rs`; targets `beta::only_tested` gives
    `only_tested_is_six`.
  - `tests_for_follows_two_calls`: targets `beta::split::helper` gives `helper_from_test`.
  - `tests_for_lists_unreached`: targets `beta::never_called` gives no test and `unreached` holds
    its display.
  - `nextest_line_per_root` (Review Focus 3): `only_tested_is_six` plus a synthetic `TestFn` at
    `solo/src/lib.rs` give two lines, the first
    `cargo nextest run --manifest-path ws/Cargo.toml -E '(package(=beta) & (test(=tests::only_tested_is_six)))'`.
  - `nextest_collapses_over_forty` (Review Focus 3): 41 synthetic tests in package `p` give
    `-E 'package(=p)'`.
  - `nextest_cases_use_prefix`: a `cases` test named `tests::rate_cases` is written
    `test(/^tests::rate_cases::/)`.
  - `test_kind_reads_attributes`: on the fixture, `Plain` for `total_of_a` and `None` for
    `total`; on a source file written by the test, `#[tokio::test]` gives `Plain`, `#[rstest]`
    and `#[test_case(1)]` give `Cases`, `#[inline]` gives `None`.
- [ ] Step 3: implement, wire the command and `render_tests_for` (text groups by package; JSON
  adds `"nextest": [lines]`). `cargo check`, `cargo clippy`.
- [ ] Step 4: SKILL.md row for `tests-for`. Commit `feat(ecc-graph): tests-for query`.

### Task 4: `ecc-graph health` framework and compile steps (`effort: medium` - new module tree, process handling)

**Files:** create `src/health/mod.rs`, `src/health/collect.rs`, `src/health/parse.rs`,
`src/health/report.rs`, `tests/health.rs`, `tests/fixtures/health/` (`fake-cargo.sh`,
`timings.html`, `tree-d.txt`, `metadata.json`), `tools/gates/ri-t4.sh`; modify `src/main.rs`,
`src/lib.rs`.

**Interfaces:**

- Consumes: `discover`, `git_root`, `RootIndex`, `manifest::INDEX_DIR`.
- Produces:

  ```rust
  pub enum Section { Compile, Robust, Speed }
  pub struct HealthArgs {
      pub root: Option<String>,
      pub only: Vec<Section>,
      pub report_only: bool,
      pub runner: Option<String>,
  }
  pub const CARGO_ENV: &str = "ECC_HEALTH_CARGO";
  pub const RUNNER_ENV: &str = "ECC_HEALTH_RUNNER";
  pub fn health(git_root: &Path, cwd: &Path, roots: &[RootIndex], args: &HealthArgs)
      -> Result<PathBuf, GraphError>;
  ```

  `collect.rs`: `pub(crate) struct StepRun { step, argv: Vec<String>, exit: Option<i32>, seconds: f64, skipped: Option<String> }`
  (serde; `skipped` holds the install command),
  `pub(crate) struct StepSpec { name: &'static str, sections: &'static [Section], needs: Option<&'static str>, compiles: bool, argv: Vec<String> }`
  and `pub(crate) fn run_step(spec: &StepSpec, ctx: &Ctx) -> StepRun` (`Ctx` holds the root dir,
  the raw dir, the cargo binary, the runner and the `cargo --list` names). A tool is present
  when `cargo --list` has a line whose first word is `needs`.
  `parse.rs`: `timings(html) -> Option<Vec<Unit>>` (`Unit { name, version, target, start, seconds }`,
  read from the JSON array after `const UNIT_DATA =`), `dups(text) -> Vec<Dup>`
  (`Dup { name, versions }`), `test_bins(metadata) -> Vec<(String, usize)>`.
  `report.rs`: `pub(crate) fn render(dir: &Path, root_dir: &str) -> Result<(String, serde_json::Value), GraphError>`.
- `health.json` shape (Tasks 7 and 8 fill `robust`, `speed`, `llvm_lines`, `machete`):

  ```json
  {"root": "ws",
   "compile": {"total_seconds": 0.0, "units": [{"name": "", "version": "", "target": "", "seconds": 0.0}],
               "dups": [{"name": "", "versions": [""]}], "test_bins": [{"package": "", "count": 0}],
               "llvm_lines": [{"package": "", "head": [""]}], "machete": [""]},
   "robust": {"lints": [{"package": "", "lint": "", "count": 0}],
              "vulnerabilities": {"count": 0, "ids": [""]}, "unsafe": [{"package": "", "lines": 0}]},
   "speed": {"lints": [{"package": "", "lint": "", "count": 0}],
             "bloat": [{"package": "", "crates": [{"name": "", "size": 0}]}]},
   "skipped": [{"step": "", "install": ""}], "failed": [{"step": "", "exit": 0, "err": ""}]}
  ```

  `total_seconds` is the largest `start + duration`. `units` is sorted by seconds descending.
- `main.rs`: `Command::Health { root, only, report_only, runner }` dispatched before `run_query`
  (no graph load); prints `[ecc-graph] health report: {path}` and exits 0.
- The `timings` argv is one `sh -c` line run in the root dir: build with
  `--timings --target-dir target/health`, copy `target/health/cargo-timings/cargo-timing.html` to
  `raw/timings.html` by a path relative to the root dir, remove `target/health`, exit with the
  build's code. The same line then works under a runner that copies `{out}` back.

- [ ] Step 1: `tools/gates/ri-t4.sh` (do not run), spec B3: `health --root rust/server --only compile`
  in workboard-pilot; PASS when exit 0 and `report.md` has a `total` line and 10 unit lines under
  `## Compile time`; print the wall seconds. No time limit.
- [ ] Step 2: fixtures. `fake-cargo.sh` in the style of `fake-ra.sh`: `--list` prints the names in
  `$FAKE_CARGO_LIST`; any other subcommand copies `$FAKE_CARGO_DIR/{subcommand}.out` to stdout
  and exits with the value of `$FAKE_CARGO_EXIT_{subcommand}` (default 0); for `build` it also
  writes `timings.html` where cargo would. `timings.html` holds `const UNIT_DATA = [...]` with
  three units written by hand: `alpha` 2.5 s starting at 0, `beta` 4.0 s starting at 2.5,
  `serde` 1.0 s starting at 0.
- [ ] Step 3: failing tests in `tests/health.rs`:
  - `timings_parse`: total 6.5, first unit `beta` 4.0.
  - `dups_parse`: a hand-written `tree -d` text with `syn v1.0.109` and `syn v2.0.90` gives
    `syn` with both versions.
  - `test_bins_parse`: metadata with package `gamma-tools` holding four `test` targets gives
    `("gamma-tools", 4)`.
  - `missing_tool_is_skipped` (Review Focus 4, spec B2): a step that needs `machete`, with
    `FAKE_CARGO_LIST` lacking it, gives a `StepRun` whose `skipped` is
    `cargo install --locked cargo-machete`, and `render` lists it under `## Skipped`.
  - `failing_step_is_listed` (Review Focus 4): `FAKE_CARGO_EXIT_tree=101` with empty output;
    `## Failed` holds `dups` with `exit 101` and the `.err` path; `health` returns `Ok`.
  - `report_only_runs_nothing`: after one run, `--report-only` with `ECC_HEALTH_CARGO` set to a
    path that does not exist still writes the same `report.md`.
  - `several_roots_need_a_choice`: cwd at the git root of the two-root fixture and no `--root`
    gives the spec's `health needs a Cargo root` error.
- [ ] Step 4: implement `timings`, `dups`, `test-bins` and the six report headings; the steps of
  Tasks 7 and 8 are not in the step list yet. `cargo check`, `cargo clippy`.
- [ ] Step 5: commit `feat(ecc-graph): health report with compile steps`.

### Task 5: forward reach and `ecc-graph reaches` (`effort: medium` - new module, graph search)

**Files:** create `src/reach.rs`, `tests/reach.rs`, `tools/gates/ri-t5.sh`; modify `src/load.rs`,
`src/query.rs` (`deps_members` to `pub(crate)`), `src/main.rs`, `src/output.rs`, `src/lib.rs`,
fixture `tests/fixtures/mini`, `NOTES.md`, `skills/code-graph/SKILL.md`.

**Interfaces:**

- Consumes: `Graph::refs_in`, `Graph::impls_of`, `Graph::def`, `graph.refs` keys, `Ref.import`,
  `resolve`, `deps_members`, `is_path_module`.
- Produces:
  - `load.rs`: `pub(crate) fn display_of(symbol: &str) -> Option<String>` (`Parsed::display`,
    generic arguments removed).
  - `reach.rs`:

    ```rust
    pub enum Target<'a> { Defs(Vec<&'a Def>), External(Vec<&'a str>) }
    pub fn target<'a>(g: &'a Graph, input: &str) -> Option<Target<'a>>;
    pub fn sources<'a>(g: &'a Graph, input: &str) -> Vec<&'a Def>;
    pub fn reaches(g: &Graph, from: &[&Def], to: &Target) -> Option<Vec<Hit>>;
    pub(crate) fn reached<'a>(g: &'a Graph, from: &[&'a Def]) -> HashSet<&'a str>;
    ```

    Breadth-first from `from`; a step is a non-import reference in a function body to a
    `Function` or `Method`, or to an external symbol in `to`; a trait method also queues its
    impls, and the hit that enters an impl has `via: Some("impl".into())`. Each symbol is queued
    once. `reaches` returns the call-site hits of the shortest path in order; `reached` returns
    every symbol visited.
  - `main.rs`: `Command::Reaches { from: String, to: String }`; `const REACH_BLIND` with the
    same list as the `untested` line in the spec, starting `[ecc-graph] reaches cannot see:`.

- [ ] Step 1: `tools/gates/ri-t5.sh` (do not run), spec C4 first item:
  `reaches rust/server/wbd/src/main.rs std::env::var` exit 0 under 1 s with a `reaches:` line.
- [ ] Step 2: fixture, in `ws/beta/src/lib.rs`: `pub fn naps()` calling `std::thread::sleep`,
  `pub fn waits()` calling `naps`, `pub fn opens(x: Option<u32>) -> u32` calling `x.unwrap()`,
  `pub fn ping()` and `pub fn pong()` calling each other; regenerate. Record in `NOTES.md` the
  SCIP symbols for `unwrap`, `sleep` and `panic!` as indexed.
- [ ] Step 3: failing tests in `tests/reach.rs`:
  - `path_through_trait_method_to_impl`: from `alpha::dyn_total` to the `Prices` impl method on
    `B`; the last hit has `via` `impl`.
  - `path_to_external_sleep`: from `beta::waits` to `std::thread::sleep` is two hits, at the
    `naps()` call line and the `sleep` call line.
  - `path_to_option_unwrap`: from `beta::opens` to `Option::unwrap` is one hit.
  - `no_path`: from `beta::never_called` to `std::thread::sleep` is `None`.
  - `cycle_ends` (Review Focus 5): from `beta::ping` to `std::thread::sleep` is `None`.
  - `unknown_target_exits_two` (Review Focus 5): the binary run with `reaches beta::waits no::such`
    exits 2 and prints `[ecc-graph] no symbol matches no::such`.
  - `module_as_source`: `sources(g, "beta::tally")` holds `beta::tally::sum`.
- [ ] Step 4: implement, wire, `render_reaches`. `cargo check`, `cargo clippy`.
- [ ] Step 5: SKILL.md row for `reaches`. Commit `feat(ecc-graph): reaches query`.

### Task 6: `ecc-graph diff-impact` (`effort: low` - one command over `changed` and `callers`)

**Files:** modify `src/query.rs`, `src/main.rs`, `src/output.rs` if needed, `src/lib.rs`,
`tests/diff.rs`, `skills/code-graph/SKILL.md`; create `tools/gates/ri-t6.sh`.

**Interfaces:**

- Consumes: `Changed.defs`, `status_lines` (Task 2), `callers(g, d, depth)`, `DIFF_BLIND` (Task 3).
- Produces: `Group::Changed(String)` (displays its string),
  `pub struct DiffImpact { pub hits: Vec<Hit>, pub lone: Vec<String> }`,
  `pub fn diff_impact(g: &Graph, changed: &[String], depth: u32) -> DiffImpact` - hits grouped
  `Group::Changed("{display} ({path}:{line})")`; a caller whose enclosing definition is in
  `changed` is dropped; `lone` holds displays with no remaining caller.
  `Command::DiffImpact { base: Option<String>, depth: u32 }`, depth default 1.

- [ ] Step 1: `tools/gates/ri-t6.sh` (do not run), spec A2 first half: same edit and `trap` as
  `ri-t3.sh`; PASS when `diff-impact` exits 0 under 1 s and prints `changed: 1 defs in 1 files`.
- [ ] Step 2: failing tests in `tests/diff.rs`: `diff_impact_lists_untouched_callers` (edit
  `total`: hits hold the call line in `solo/src/lib.rs` under the group for `alpha::total`),
  `diff_impact_drops_changed_callers` (edit `beta::split::helper` and `uses_split`: no hit
  enclosed by `uses_split`), `diff_impact_lone` (edit `never_called`: `lone` holds its display),
  `diff_impact_no_change_prints_zero` (clean tree: the binary prints
  `changed: 0 defs in 0 files` and exits 0).
- [ ] Step 3: implement; acceptance `cargo test -p ecc-graph --test diff diff_impact`.
- [ ] Step 4: SKILL.md row. Commit `feat(ecc-graph): diff-impact query`.

### Task 7: health robust steps (`effort: low` - three steps in the Task 4 pattern)

**Files:** modify `src/health/mod.rs`, `src/health/parse.rs`, `src/health/report.rs`,
`tests/health.rs`; create `tests/fixtures/health/clippy.out`, `audit.out`, `tools/gates/ri-t7.sh`.

**Interfaces:**

- Consumes: `StepSpec`, `run_step`, `render`, the `test-bins` metadata (package id to name),
  `roots::rust_files_under`, `load::is_test_path`.
- Produces, in `parse.rs`: `lints(clippy_json_lines, metadata) -> Vec<Lint>`
  (`Lint { package, lint, count }`; a line counts when `reason` is `compiler-message` and
  `message.code.code` starts with `clippy::`; an unknown `package_id` keeps its text),
  `audit(json) -> Option<(usize, Vec<String>)>` (`vulnerabilities.count`,
  `vulnerabilities.list[].advisory.id`), `unsafe_lines(text) -> usize` (lines holding the word
  `unsafe` outside a `//` comment). Steps `clippy` (robust lint list from the spec, in
  `ROBUST_LINTS: &[&str]`), `audit`, `unsafe`.

- [ ] Step 1: `tools/gates/ri-t7.sh` (do not run): `cargo test -p ecc-graph --test health robust`
  exit 0 with the passed count.
- [ ] Step 2: failing tests: `robust_lints_count` (hand-written JSON lines: two
  `clippy::unwrap_used` and one `clippy::expect_used` in package `alpha`, one `rustc` warning
  with no clippy code; the result is `("alpha", "clippy::unwrap_used", 2)` and
  `("alpha", "clippy::expect_used", 1)`), `robust_audit_parse` (count 1, id `RUSTSEC-2099-0001`,
  and exit code 1 from the fake cargo still lands in `robust.vulnerabilities`, not in `failed`),
  `robust_unsafe_lines` (`unsafe {`, `unsafe fn`, `// unsafe` and `"unsafely"` give 2).
- [ ] Step 3: implement; acceptance `cargo test -p ecc-graph --test health robust`.
- [ ] Step 4: commit `feat(ecc-graph): health robustness steps`.

### Task 8: health remaining steps (`effort: low` - four steps in the Task 4 pattern)

**Files:** modify `src/health/mod.rs`, `src/health/parse.rs`, `src/health/report.rs`,
`tests/health.rs`; create `tests/fixtures/health/bloat.out`, `tools/gates/ri-t8.sh`.

**Interfaces:**

- Consumes: Task 4 and Task 7 items; the `Unit` list (slowest workspace libs for `llvm-lines`).
- Produces: steps `llvm-lines` (needs `llvm-lines`, install `cargo install --locked cargo-llvm-lines`),
  `machete` (needs `machete`), `bloat` (needs `bloat`), and the speed lint list `SPEED_LINTS`
  passed in the same `clippy` run as the robust ones (one clippy run, counts split by list).
  `parse.rs`: `bloat(json) -> Option<Vec<(String, u64)>>` (`crates[].name`, `crates[].size`).
  `llvm-lines` and `machete` have no parser: the report holds the first 15 lines, or all lines
  for `machete`.

- [ ] Step 1: `tools/gates/ri-t8.sh` (do not run): `cargo test -p ecc-graph --test health speed`
  exit 0 with the passed count, and `health --root crates/ecc-graph/tests/fixtures/mini/ws` in
  this repo writes a report with all six section headings.
- [ ] Step 2: failing tests: `speed_bloat_parse` (hand-written JSON with `std` 300000 and
  `alpha` 1200 gives both in order), `speed_lints_split` (one `clippy::redundant_clone` line
  lands in `speed.lints` and not in `robust.lints`), `speed_llvm_lines_head` (a 40-line fake
  output gives 15 lines in the report), `speed_only_skips_compile` (`--only speed` runs neither
  `timings` nor `dups`: their raw files are absent).
- [ ] Step 3: implement; acceptance `cargo test -p ecc-graph --test health speed`.
- [ ] Step 4: commit `feat(ecc-graph): health size and lint steps`.

### Task 9: `ecc-graph untested` (`effort: low` - one command over `reached` and `test_kind`)

**Files:** modify `src/reach.rs`, `src/main.rs`, `src/output.rs`, `src/lib.rs`, fixture
`tests/fixtures/mini`, `tests/reach.rs`, `skills/code-graph/SKILL.md`; create
`tools/gates/ri-t9.sh`.

**Interfaces:**

- Consumes: `reached` (Task 5), `test_kind` (Task 3), `Sources`, `crate_main`, the `pub` check
  `unused` uses, `Graph::traits_of`.
- Produces:
  `pub struct Untested { pub hits: Vec<Hit>, pub reached: usize, pub total: usize, pub unreadable: Vec<String> }`,
  `pub fn untested(g: &Graph, crate_filter: Option<&str>, all: bool, root: &Path) -> Option<Untested>`
  (`None` when no crate matches, as `unused`). Candidates: `Function` and `Method` definitions
  with `is_test == false`, not `main`, not test functions; without `all`, only `pub` ones that
  are not trait impl methods. `total` counts candidates, `reached` those in the reached set.
  `Command::Untested { crate_name: Option<String>, all: bool }`, `const UNTESTED_BLIND` (spec copy).

- [ ] Step 1: `tools/gates/ri-t9.sh` (do not run), spec C4 second item:
  `untested --crate wb-views` exit 0 under 1 s with the `functions reached by tests` line.
- [ ] Step 2: fixture: `pub fn two_deep() -> u32` in `ws/beta/src/lib.rs`, called by
  `only_tested`; regenerate.
- [ ] Step 3: failing tests in `tests/reach.rs`: `untested_lists_uncalled_pub_fn`
  (`never_called` listed), `untested_omits_fn_reached_through_two_calls` (`two_deep` and
  `only_tested` absent), `untested_all_adds_private` (`never_called_private` absent by default,
  listed with `all`), `untested_count_line` (`total - reached` equals the number of hits, and
  the rendered status holds `{reached} of {total} functions reached by tests`),
  `untested_unknown_crate` (`None`).
- [ ] Step 4: implement; acceptance `cargo test -p ecc-graph --test reach untested`.
- [ ] Step 5: SKILL.md row. Commit `feat(ecc-graph): untested query`.

### Task 10: `ecc-graph rebuild-cost` (`effort: low` - one command, metadata join)

**Files:** create `src/cost.rs`, `tools/gates/ri-t10.sh`; modify `src/roots.rs`, `src/main.rs`,
`src/output.rs`, `src/lib.rs`, `tests/reach.rs`, `skills/code-graph/SKILL.md`.

**Interfaces:**

- Consumes: `discover`, `owner_of`, `health.json` `compile.units` (Task 4) at
  `.ecc-graph/health/{root name}/health.json`, `Graph::refs_to`, `Ref.import`, `repo_path`.
- Produces:
  - `roots.rs`: `pub(crate) struct Pkg { pub name: String, pub dir: String, pub deps: Vec<String> }`
    (`deps` are git-root-relative dirs of path dependencies of any kind),
    `pub(crate) fn packages(git_root: &Path, dir: &str) -> Result<Vec<Pkg>, GraphError>`
    (the existing `cargo metadata --no-deps` call; serde `Package` gains `name`).
  - `cost.rs`:

    ```rust
    pub enum Relation { Owner, Uses, DependsOnly }
    pub struct CrateCost { pub name: String, pub seconds: Option<f64>, pub relation: Relation }
    pub struct RebuildCost { pub crates: Vec<CrateCost>, pub total_seconds: Option<f64> }
    pub fn rebuild_cost(g: &Graph, git_root: &Path, roots: &[RootIndex], file: &str)
        -> Result<Option<RebuildCost>, GraphError>;
    ```

    `None` when no package owns the file (`[ecc-graph] no crate owns {file}`, exit 2). Seconds
    per package are the sum of its units; `total_seconds` is `None` when no package has seconds.
    Seconds print with one decimal.
  - `Command::RebuildCost { file: String }`.

- [ ] Step 1: `tools/gates/ri-t10.sh` (do not run), spec C4 third item:
  `rebuild-cost rust/server/wb-views/src/spend.rs` exit 0 under 2 s with a `rebuilds:` line.
- [ ] Step 2: failing tests in `tests/reach.rs` on the fixture repo:
  `rebuild_cost_names_owner_and_dependents` (`ws/alpha/src/lib.rs`: `alpha` is `Owner`, `solo`
  is `Uses`; the listed names equal the packages whose fixture `Cargo.toml` files reach `alpha`
  by path dependencies, read by hand), `rebuild_cost_without_timings` (`total_seconds` `None`,
  rendered first line ends `- s`, status holds the `no timings` line),
  `rebuild_cost_with_timings` (a `health.json` with `alpha` 2.5 gives the rendered line
  `alpha  2.5  owner` and `total_seconds` at least 2.5), `rebuild_cost_unknown_file` (`None`).
- [ ] Step 3: implement; acceptance `cargo test -p ecc-graph --test reach rebuild_cost`.
- [ ] Step 4: SKILL.md row. Commit `feat(ecc-graph): rebuild-cost query`.

### Task 11: review wiring (not Rust)

**Files:** modify `commands/rust-review.md`, `agents/rust-reviewer.md`,
`skills/code-graph/SKILL.md`; mirrors only where a test or validator names them
(`.opencode/commands/rust-review.md`, `docs/COMMAND-REGISTRY.json` through
`node scripts/ci/generate-command-registry.js --write`); create `tools/gates/ri-t11.sh`.

- [ ] Step 1: `tools/gates/ri-t11.sh` (do not run), spec A3: both files hold `diff-impact` and
  `tests-for`; SKILL.md holds a row for each of the six new commands;
  `npx markdownlint-cli` on the three files exits 0; the command registry check exits 0.
- [ ] Step 2: `commands/rust-review.md`: after step 2 ("identify Rust changes") add a step:
  run `ecc-graph diff-impact --base main` and `ecc-graph tests-for --base main --nextest` when
  `ecc-graph` is available; review each caller the diff did not touch; run the printed nextest
  line; a missing binary or index is a skipped step, not a failure. Renumber the steps.
  `agents/rust-reviewer.md`: the same as one step under "When invoked".
- [ ] Step 3: SKILL.md: check the six rows, add a short "Before a commit" example with
  `tests-for --nextest`. If the description line changed, refresh `triggersDigest` in
  `manifests/context-packs/skill-triggers@1.json` by hand (`digestObject(triggers)`).
- [ ] Step 4: commit `docs(rust-review): use diff-impact and tests-for`.

### Task 12: `rust-health` skill (not Rust)

**Files:** create `skills/rust-health/SKILL.md`, `tools/gates/ri-t12.sh`,
`tools/gates/rust-inspection-score.sh`; modify `manifests/install-modules.json`
(`"skills/rust-health",` next to `skills/code-graph`), `config/project-stack-mappings.json`
(`"rust-health",` in the Rust stack), `manifests/context-packs/skill-triggers@1.json`
(`"skill:rust-health"` phrases, counts `skills` and `withTriggers` plus one, both digests), the
count files `node scripts/ci/catalog.js --write --text` rewrites, `docs/tr/AGENTS.md` by hand
(329 to 330).

- [ ] Step 1: `tools/gates/ri-t12.sh` (do not run), spec B4: `npm run catalog:check` exits 0;
  `node tests/scripts/generate-skill-triggers.test.js`, `node tests/lib/context-selection.test.js`
  and `node scripts/ci/validate-context-profiles.js` exit 0; `markdownlint` on the skill exits 0;
  `node scripts/ci/validate-no-personal-paths.js` exits 0.
- [ ] Step 2: write the skill: frontmatter `name: rust-health`, a description that fires on
  "why is this Rust build slow", "what makes this crate fragile", "binary size", "duplicate
  dependencies"; sections When to Use, How It Works (the step table from the spec, how to read
  each report section, `--runner` with `heavy -p {out} --`, `--report-only`), Examples (three
  commands). State that the lint counts are a report and that skipped tools are listed with
  their install command.
- [ ] Step 3: register, run `node scripts/ci/catalog.js --write --text`, fix `docs/tr/AGENTS.md`.
- [ ] Step 4: `tools/gates/rust-inspection-score.sh` in the style of `code-graph-score.sh`:
  `subcommands_wired=N/6 gates_present=N/12 skills=N/2 done_pass=N/14` (six new `Command` arms;
  the 14 "done =" lines of the spec addendum, read from the gate logs under `target/ri-gates/`).
- [ ] Step 5: commit `feat(skills): rust-health`.

---

## Proposed, not applied

Roman's global rules change only on his word. Proposed replacement for the Tier 1 test item in
`~/.claude/CLAUDE.md` once Task 3 is in the installed binary:

> `cargo nextest run -p <crate>`, or in a repo with an `ecc-graph` index the line printed by
> `ecc-graph tests-for --nextest` (fall back to `-p <crate>` when it prints none or reports
> `unmapped`)

The lean plugin keep list (`~/.local/share/ecc-plugin-keep.txt`, line 2) gains `rust-health` when
the plugin copy is next rebuilt.

## Final run

Read `~/.claude/ref/plan-testing.md` first. One run, after Task 12:

1. `/simplify` on `git diff <BASE>..HEAD` (BASE is the `code-graph` head before Task 1), then an
   adversarial pass over the five Review Focus lines and: a file with CRLF line ends in the diff,
   a rename in the diff, a `use` statement spanning lines in Task 1's lead reading, a root with a
   virtual manifest in `health`.
2. `cargo build --release -p ecc-graph` locally (the gates use the macOS binary), then with
   output to files under `.superpowers/sdd/2026-12-03-rust-inspection/final/`:
   `cargo fmt --all --check`; `cargo clippy -p ecc-graph --all-targets -- -D warnings`;
   one `heavy -- cargo nextest run --workspace --no-fail-fast`; the Node suite as CLAUDE.md
   describes it (time-budget suites after the pool, one at a time); `ri-t1.sh` to `ri-t12.sh`
   and the code-graph gates `cg-t1.sh` to `cg-t8.sh` one after another, not while nextest runs
   on this host.
3. Guard check for Task 1: revert the `Keys::target` change once, watch
   `lib_path_from_test_module_goes_to_lib` fail, restore.
4. Read back failures and the score line. For each failed gate, check out that task's checkpoint
   commit and run the gate there to measure `late`. Append the `testruns.jsonl` line
   (`date, plan, mode, tasks, failures, late, caught_between, fix_minutes, next_mode`).
5. After a green run, one fresh verifier reads Tasks 1 and 2 against the spec (twins and side
   mapping are where a wrong answer looks right).
6. Reinstall the release binary to the plugin copy and check it with `cmp`; delete this
   worktree's `target/` once nothing else is planned on the branch.
