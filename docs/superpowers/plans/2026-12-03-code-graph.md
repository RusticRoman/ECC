# Code Graph Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build `ecc-graph`, a Rust CLI that indexes a repo with `rust-analyzer scip` and answers `defs`, `refs`, `callers`, `callees` and `impact` from Bash, plus the `code-graph` skill, and measure it on workboard against a grep baseline.

**Architecture:** One crate, `crates/ecc-graph`, in the ECC workspace. Indexing runs rust-analyzer once per Cargo root and writes `.scip` files and a manifest under `<git root>/.ecc-graph/`. A query loads every `.scip`, merges them into one in-memory graph and answers. Freshness is checked on every query; a stale or missing root starts one detached rebuild under a pid lock, and the query answers from the last good index.

**Tech Stack:** Rust 1.96 (ECC pin), `scip` 0.10 (protobuf), `clap` 4 derive, `serde`/`serde_json`, `sha2`, `thiserror`, `libc`; `tree-sitter-rust` only if Task 1 finds SCIP enclosing ranges missing. Pilot: `agent-eval` skill, Python via `uv run` for scoring.

**Spec:** `docs/superpowers/specs/2026-12-02-code-graph-design.md` (approved 2026-12-03). Read it with this plan.

## Global Constraints

- Work branch `code-graph`, cut from `rust-hooks` at its current HEAD. Worktrees under `~/source/products/ECC-wt/`, never `/tmp`. One local checkpoint commit per task; never push, never main.
- Answer key branch `code-graph-key`, cut from `code-graph` before Task 1. Builders of Tasks 1-4 work on `code-graph` and never check out, read or merge `code-graph-key`. It merges into `code-graph` at Task 5.
- Workboard pinned at `14e3d61d` for the key and the pilot. Pilot checkout: `git -C ~/source/products/workboard worktree add ~/source/products/workboard-pilot 14e3d61d`.
- No code comments in Rust, Python or tests. Test names state the requirement.
- Writing rules from `~/.claude/CLAUDE.md` apply to every file and message: no em or en dashes, no banned words.
- Library code returns `Result` with `thiserror` enums; no panics on bad input.
- No network at query time. Queries never wait for a rebuild. Query latency under 1 s on workboard.
- Index dir `<git root>/.ecc-graph/`, added to `.git/info/exclude` (never `.gitignore`).
- Status line copy, fixed by the spec:
  - `[ecc-graph] stale: {n} files changed; rebuild started (last took {s} s), answering from old index`
  - `[ecc-graph] stale: rebuild running for {s} s, answering from old index`
  - `[ecc-graph] not indexed: {root dir}`
- Trait group label: `via trait {Trait}::{method} - may dispatch to other impls`.
- Output line: `{path}:{line}  {enclosing_symbol}` (two spaces), sorted by path then line; paths relative to the git root.
- Launcher with no binary: one hint line, exit 0. `index` with no rust-analyzer: `[ecc-graph] rust-analyzer missing; run: rustup component add rust-analyzer`, exit 1.
- Test mode `end`: `testruns.jsonl` has one line, so no switch rule applies. Gates are written per task and run by the main session in the final run only.
- Every agent brief: commit and report when done, do not start the next task, write long output to files, no tests or gates (Rust low tasks run their acceptance `cargo test <name>`), no code comments, write the gate first and do not run it, results never in `/tmp` (large ones to `~/work-archive/ECC/code-graph/`), no Claude attribution in commits, end the turn once.

## Review Focus

1. A standalone root that path-depends on another root's crate (`rust/wb` on `../server/wb-rules`): SCIP paths with `..` must normalize to git-root paths, or one file appears twice and owners clash. Test in Task 1.
2. Files added or deleted since the index: a new `.rs` file under a root, or a deleted indexed file, makes that root stale without an error. Test in Task 2.
3. A rebuild that fails (broken build mid-refactor, rust-analyzer crash): the old index stays, the query says `[ecc-graph] last rebuild failed, see .ecc-graph/rebuild.log`, and no new rebuild starts until a file changes again, so a broken tree does not spawn a rebuild per query. Test in Task 2.
4. A lock left by a killed rebuilder: a lock whose pid is dead is taken over. Test in Task 2.
5. A repo with no Cargo root, or a query outside a git repo: one line `[ecc-graph] no Cargo roots under {git root}` or `[ecc-graph] not in a git repo`, exit 2, nothing spawned. Test in Task 3.

---

### Task 0: Answer key (not Rust; separate agent; before any code)

Spec Work breakdown item 5. Branch `code-graph-key`. Agent: `implementer`, inherited model, default effort.

**Files:**
- Create: `docs/code-graph/pilot-key-prompt.md` (the exact brief this agent got, copied first)
- Create: `docs/code-graph/pilot-key.schema.json`
- Create: `docs/code-graph/pilot-key.json`

**Interfaces:**
- Produces: `pilot-key.json`, an array of `{ "question": "Q1".."Q5", "path": "<workboard-relative>", "line": <u32>, "class": "required"|"allowed"|"exclude", "reason": "<one line>" }`. `exclude` marks sites a correct tool must not report (the other `session_items` for Q3 and Q5, `combine` for Q4). Task 5 scores against it.

- [ ] **Step 1:** Copy the brief into `pilot-key-prompt.md`; write the JSON Schema for the record above (`additionalProperties: false`, all five fields required).
- [ ] **Step 2:** For each question in the spec's Questions list, work in `~/source/products/workboard-pilot` (14e3d61d) with grep and reading only. Apply the spec's class rules: Required = direct calls, calls through a trait bound or `dyn` to the asked-about trait method, struct literals and paths the change breaks; Allowed = may dispatch but not certain; Q2 Required = each function whose every caller lies on the old read path, at its definition line; Q3 and Q5 list the other `session_items` sites as `exclude`; Q4 lists `combine` sites as `exclude`; Q5 goes to depth 3 and names test functions in `reason`.
- [ ] **Step 3:** Validate: `uv run --with jsonschema python3 -c "import json,jsonschema;jsonschema.validate(json.load(open('docs/code-graph/pilot-key.json')),json.load(open('docs/code-graph/pilot-key.schema.json')))"` prints nothing, and every question has at least one `required` row.
- [ ] **Step 4:** Commit on `code-graph-key`: `docs: code-graph pilot answer key (workboard 14e3d61d)`. Report the hash and per-question counts by class.

Main session after Task 0: add `key commit <hash>` to `docs/code-graph/NOTES.md` on `code-graph`. The key is never edited after this commit; later mistakes go to `docs/code-graph/pilot-key-errata.json` (same record plus `"fix": "drop"|"add"|"reclass:<class>"`).

---

### Task 1: Crate, graph model, SCIP loading (`effort: medium` - new module boundaries and types)

**Files:**
- Modify: `Cargo.toml` (workspace `members` gains `"crates/ecc-graph"`)
- Create: `crates/ecc-graph/Cargo.toml` (lib `ecc_graph`, bin `ecc-graph`; deps `scip = "0.10"`, the `protobuf` version scip uses, `serde`, `serde_json`, `thiserror`, `sha2`, `libc`, `clap = { version = "4", features = ["derive"] }`)
- Create: `crates/ecc-graph/src/lib.rs`, `src/model.rs`, `src/load.rs`, `src/ranges.rs`, `src/main.rs` (clap skeleton; unimplemented subcommands exit 2)
- Create: `crates/ecc-graph/tests/fixtures/mini/`, `tests/fixtures/regen.sh`, committed `tests/fixtures/mini-ws.scip` and `mini-solo.scip`
- Create: `crates/ecc-graph/NOTES.md`
- Test: `crates/ecc-graph/tests/graph.rs`
- Create: `tools/gates/cg-t1.sh`

Fixture `mini/` (tests treat it as a git root):
- `ws/` workspace with crates `alpha` and `beta`. `alpha`: `pub trait Prices { fn cost(&self) -> u32; }`, impls for `A` and `B`, `pub fn total<P: Prices>(p: &P)` calling `p.cost()`, `pub fn dyn_total(p: &dyn Prices)`, `pub fn session_items()`, `pub struct Config { pub a: u32 }` with `impl Default`, `#[cfg(test)] mod tests` calling `total`. `beta`: its own `pub fn session_items()` calling `alpha::session_items()`; `pub fn outer()` with a nested `fn inner()` calling `alpha::total`, and a closure calling `A.cost()`.
- `solo/` standalone package depending on `../ws/alpha` by path, `pub fn run()` calling `alpha::total`.
- `regen.sh`: `rust-analyzer scip mini/ws --output mini-ws.scip` and the same for `solo`.

**Interfaces:**
- Produces (in `ecc_graph`):
  - `pub struct Loc { pub path: String, pub line: u32 }` (git-root-relative, 1-based)
  - `pub enum Kind { Function, Method, Struct, Enum, Trait, Field, Module, Other }`
  - `pub struct Def { pub symbol: String, pub name: String, pub display: String, pub crate_name: String, pub kind: Kind, pub loc: Loc, pub body: Option<(u32, u32)>, pub is_test: bool }`, `display` being the Rust path such as `alpha::Prices::cost`
  - `pub struct Ref { pub symbol: String, pub loc: Loc, pub enclosing: Option<String> }` (`enclosing` = symbol of the innermost def whose body contains it)
  - `pub struct RootIndex { pub name: String, pub dir: String, pub scip: PathBuf, pub members: Vec<String> }` (`dir` and `members` git-root-relative)
  - `pub struct Graph` with `pub fn load(git_root: &Path, roots: &[RootIndex]) -> Result<Graph, GraphError>`, `def(&self, symbol: &str) -> Option<&Def>`, `defs(&self) -> impl Iterator<Item = &Def>`, `refs_to(&self, symbol: &str) -> &[Ref]`, `refs_in(&self, symbol: &str) -> Vec<&Ref>`, `impls_of(&self, trait_method: &str) -> &[String]`, `trait_of(&self, impl_method: &str) -> Option<&str>`
  - `pub fn owner_of<'a>(file: &str, roots: &'a [RootIndex]) -> Option<&'a RootIndex>`: member root first, else the shortest `dir` that indexed it, ties by `dir` order
  - `pub enum GraphError` (`thiserror`): `Io`, `Decode { path }`, `NoIndex` (Task 2 adds variants)

- [ ] **Step 1: Write the fixture, run `regen.sh`, settle the two open questions**

Run: `cd crates/ecc-graph/tests/fixtures && sh regen.sh && ls -l mini-*.scip`. Decide and record in `NOTES.md`: does rust-analyzer fill `Occurrence.enclosing_range` on function definitions, and does `SymbolInformation.relationships` carry `is_implementation` from impl method to trait method? No enclosing ranges: `ranges.rs` computes bodies with `tree-sitter-rust` over indexed files only. No relationships: derive trait links from rust-analyzer's `impl#[Type][Trait]method().` descriptor.

- [ ] **Step 2: Write the failing tests in `tests/graph.rs`** (look symbols up through `defs()` by `display`, never by hard-coded SCIP strings)

```rust
#[test] fn direct_and_trait_calls_resolve() { /* refs_to(A::cost) has the closure site in beta; trait_of(A::cost) == Prices::cost; impls_of(Prices::cost) == {A::cost, B::cost} */ }
#[test] fn nested_fn_and_closure_get_innermost_enclosing() { /* call in inner() -> enclosing inner; closure call -> enclosing outer */ }
#[test] fn same_name_functions_stay_distinct() { /* two defs named session_items, crates alpha and beta; refs_to(alpha::session_items) == [the call inside beta::session_items] */ }
#[test] fn merge_dedupes_shared_file_across_roots() { /* load ws + solo: refs to alpha::total unique by (path, line); alpha paths start "ws/alpha/", none contain ".." */ }
#[test] fn owner_is_member_root_not_build_order() { /* owner_of("ws/alpha/src/lib.rs", [solo, ws]) and [ws, solo] both give dir "ws" */ }
#[test] fn test_module_defs_marked() { /* fn in alpha mod tests is_test; total is not */ }
```

- [ ] **Step 3: `cargo nextest run -p ecc-graph --test graph`; expect compile failure**
- [ ] **Step 4: Implement `model.rs`, `load.rs`, `ranges.rs`**

`load` reads each root's `.scip`, joins `document.relative_path` to the root `dir` and collapses `..` into a git-root path, keeps a document only from its `owner_of` root, merges symbols by SCIP symbol string, dedupes refs by `(path, line, symbol)`. `is_test`: path has a `tests/` segment or ends in `tests.rs`, or the symbol's descriptors pass through a module named `tests`.

- [ ] **Step 5: `cargo nextest run -p ecc-graph --test graph`; all six pass.** Compile loop throughout: `cargo check -p ecc-graph`, `cargo clippy -p ecc-graph --all-targets -- -D warnings`.
- [ ] **Step 6: Write `tools/gates/cg-t1.sh`** (do not run): one PASS/FAIL line per test plus clippy, exit 0/1.
- [ ] **Step 7: Commit** `feat(ecc-graph): crate, graph model and SCIP loading`

---

### Task 2: Roots, indexing, manifest, freshness, background rebuild (`effort: medium` - process orchestration across modules)

**Files:**
- Create: `crates/ecc-graph/src/roots.rs`, `src/manifest.rs`, `src/index.rs`, `src/fresh.rs`
- Modify: `src/main.rs` (`index` subcommand, hidden `--background` flag)
- Test: `crates/ecc-graph/tests/index.rs`; stub indexer `tests/fixtures/fake-ra.sh`
- Create: `tools/gates/cg-t2.sh`

**Interfaces:**
- Consumes: `RootIndex`, `Graph::load`, `GraphError` (Task 1).
- Produces:
  - `pub fn git_root(cwd: &Path) -> Result<PathBuf, GraphError>` (variant `NotGitRepo`)
  - `pub fn discover(git_root: &Path) -> Result<Vec<RootIndex>, GraphError>`: every `Cargo.toml` with `[workspace]`, plus packages no workspace lists as a member; skips `target/` and ignored paths; members from `cargo metadata --no-deps --format-version 1`; `name` = `dir` with `/` as `-` (`rust/server` -> `rust-server`); variant `NoRoots`
  - `pub struct Manifest { pub roots: BTreeMap<String, RootEntry>, pub last_failure: Option<Failure> }`, `pub struct RootEntry { pub dir: String, pub scip: String, pub built_at: u64, pub duration_ms: u64, pub head: String, pub files: BTreeMap<String, String> }` (path to sha256 hex), `pub struct Failure { pub at: u64, pub fingerprint: String }`; `Manifest::read(dir: &Path) -> Result<Option<Manifest>, GraphError>`, `Manifest::write_atomic(&self, dir: &Path) -> Result<(), GraphError>` (temp then rename)
  - `pub struct Freshness { pub changed: BTreeMap<String, usize>, pub missing: Vec<String>, pub fingerprint: String }` and `pub fn check(git_root: &Path, roots: &[RootIndex], m: Option<&Manifest>) -> Freshness`. Per root, changed = files whose hash differs + indexed files now deleted + `.rs` files under its `dir` (tracked, or untracked and not ignored) missing from its entry. `fingerprint` = sha256 over the sorted (path, hash) list of changed files.
  - `pub fn index(git_root: &Path, only_stale: bool) -> Result<IndexReport, GraphError>`: takes the lock, rebuilds stale or missing roots one after another, each `.scip` to a temp name then renamed, manifest last; on a root failure records `last_failure` with the current fingerprint and keeps the old files. Indexer binary from env `ECC_GRAPH_INDEXER`, default `rust-analyzer`, run as `<indexer> scip . --output <tmp>` with cwd `<git root>/<dir>`. Adds `.ecc-graph/` to `.git/info/exclude` once.
  - `pub enum Rebuild { Started, Running { secs: u64 }, Backoff, None }` and `pub fn ensure_rebuild(git_root: &Path, f: &Freshness, m: Option<&Manifest>) -> Rebuild`: `None` when fresh; `Running` when `.ecc-graph/rebuild.lock` holds a live pid (`libc::kill(pid, 0) == 0`); `Backoff` when `last_failure.fingerprint == f.fingerprint`; else spawns `current_exe() index --background` with null stdin, output to `.ecc-graph/rebuild.log`, `process_group(0)`, and returns `Started`. A lock with a dead pid is removed and taken over.
  - `pub fn status_lines(f: &Freshness, r: &Rebuild, m: Option<&Manifest>) -> Vec<String>`: the Global Constraints copy, plus `[ecc-graph] last rebuild failed, see .ecc-graph/rebuild.log` for `Backoff`. `(last took {s} s)` uses the largest `duration_ms` in the manifest, rounded to seconds, and is left out when there is none.

`fake-ra.sh`: after `sleep ${FAKE_SLEEP:-0}`, copies `$FAKE_SCIP_DIR/mini-<basename of cwd>.scip` to the `--output` path and exits `${FAKE_EXIT:-0}`.

- [ ] **Step 1: Write the failing tests in `tests/index.rs`** (each copies `fixtures/mini` into a fresh git repo under `env!("CARGO_TARGET_TMPDIR")` and sets `ECC_GRAPH_INDEXER` to `fake-ra.sh`)

```rust
#[test] fn discover_finds_workspace_and_standalone() { /* names == ["solo", "ws"]; ws members == ["ws/alpha", "ws/beta"] */ }
#[test] fn index_writes_manifest_and_exclude() { /* both roots have non-empty files; ".ecc-graph/" appears once in .git/info/exclude after two runs */ }
#[test] fn shared_file_edit_makes_every_indexing_root_stale() { /* edit ws/alpha/src/lib.rs: changed has "ws" and "solo" */ }
#[test] fn new_and_deleted_files_make_root_stale() { /* add ws/beta/src/extra.rs -> ws stale; delete an indexed file -> stale; no panic */ }
#[test] fn stale_query_starts_one_rebuild() { /* FAKE_SLEEP=3: first ensure_rebuild Started, second Running; status lines match the two spec strings */ }
#[test] fn dead_pid_lock_taken_over() { /* lock holds the pid of an exited child: Started */ }
#[test] fn failed_rebuild_keeps_old_index_and_backs_off() { /* edit, FAKE_EXIT=1 index: old .scip bytes unchanged, last_failure set; ensure_rebuild Backoff with the rebuild.log line; edit another file -> Started */ }
#[test] fn missing_root_reported() { /* manifest without solo: missing == ["solo"], line "[ecc-graph] not indexed: solo" */ }
```

- [ ] **Step 2: `cargo nextest run -p ecc-graph --test index`; expect compile failure**
- [ ] **Step 3: Implement `roots.rs`, `manifest.rs`, `index.rs`, `fresh.rs` and the `index` subcommand**
- [ ] **Step 4: `cargo nextest run -p ecc-graph --test index`; all eight pass.** Compile loop as in Task 1.
- [ ] **Step 5: One real run, no assertions:** in `~/source/products/workboard-pilot`, `cargo run -q --manifest-path ~/source/products/ECC-wt/code-graph/Cargo.toml -p ecc-graph -- index`; record per-root duration in `crates/ecc-graph/NOTES.md`. Over about a minute: run it with `heavy -d` and record the job name.
- [ ] **Step 6: Write `tools/gates/cg-t2.sh`** (do not run)
- [ ] **Step 7: Commit** `feat(ecc-graph): root discovery, manifest, staleness and background rebuild`

---

### Task 3: Queries and output (`effort: low` - commands over fixed Task 1/2 types)

**Files:**
- Create: `crates/ecc-graph/src/query.rs`, `src/output.rs`
- Modify: `src/main.rs` (subcommands `defs <name>`, `refs <symbol>`, `callers <symbol> [--depth N]` default 1, `callees <symbol>`, `impact <symbol> [--depth N]` default 3; global `--json`)
- Test: `crates/ecc-graph/tests/query.rs`
- Create: `tools/gates/cg-t3.sh`

**Interfaces:**
- Consumes: `Graph` (Task 1); `git_root`, `discover`, `Manifest::read`, `check`, `ensure_rebuild`, `status_lines` (Task 2).
- Produces:
  - `pub enum Resolved<'a> { One(&'a Def), Many(Vec<&'a Def>), None }`, `pub fn resolve<'a>(g: &'a Graph, input: &str) -> Resolved<'a>`: `path:line` picks the innermost def whose body holds the line; input containing `::` matches `display` ending with it (`-` in crate names read as `_`); else exact `name`.
  - `pub struct Hit { pub path: String, pub line: u32, pub enclosing: String, pub group: Option<String>, pub depth: u32, pub crate_name: String, pub is_test: bool }`
  - `pub fn refs(g: &Graph, d: &Def) -> Vec<Hit>`, `callers(g, d, depth: u32)`, `callees(g, d)`, `impact(g, d, depth: u32)`, all `-> Vec<Hit>`. `callers` of an impl method: direct refs with `group: None`, plus refs to its trait method with the via-trait label. Of a trait method: all refs plus one hit per impl with `group: Some("impl")`. `impact`: breadth-first over all refs (calls, struct literals, paths) up to `depth`, dedup by (path, line).
  - `pub fn render(hits: &[Hit], status: &[String], json: bool) -> String`: text = status lines, then hits sorted by path and line, under a `{group}:` header when set; `impact` groups by crate then file and appends two spaces and `[test]`. JSON = `{"status": [...], "hits": [...]}`.
  - Exit codes: 0 when answered (stale included); 2 for `Many` (`ambiguous: {n} matches`, then `{path}:{line}  {display}` per def), `None`, `NotGitRepo`, `NoRoots`, and no index at all (`[ecc-graph] no index yet; rebuild started, rerun when it finishes`, rebuild started).

- [ ] **Step 1: Write the failing tests in `tests/query.rs`** (graph tests load the committed fixture `.scip` files; CLI tests run the built binary with `ECC_GRAPH_INDEXER` set to `fake-ra.sh`)

```rust
#[test] fn callers_of_impl_split_direct_and_via_trait() { /* callers(A::cost): closure site group None; p.cost() in total under "via trait Prices::cost - may dispatch to other impls" */ }
#[test] fn callers_of_trait_method_list_impls() { /* "impl" hits for A::cost and B::cost */ }
#[test] fn bare_name_ambiguous_lists_both() { /* resolve("session_items") Many(2); CLI exit 2, stdout starts "ambiguous: 2 matches" */ }
#[test] fn qualified_path_resolves_one() { /* resolve("beta::session_items") One; its callers do not include the alpha::session_items call site */ }
#[test] fn file_line_picks_innermost() { /* "ws/beta/src/lib.rs:<line in inner>" -> inner */ }
#[test] fn impact_depth_marks_tests() { /* impact(alpha::total, 3) has solo run() and the tests fn with is_test; text has "  [test]" */ }
#[test] fn output_lines_sorted_with_two_spaces() { /* hit lines match ^\S+:\d+  \S and are sorted */ }
#[test] fn no_roots_and_not_git_messages() { /* empty git repo: "[ecc-graph] no Cargo roots under ..." exit 2; plain dir: "[ecc-graph] not in a git repo" exit 2; no rebuild.lock created */ }
#[test] fn json_has_status_and_hits() { /* --json parses with keys status and hits */ }
```

- [ ] **Step 2: `cargo test -p ecc-graph --test query`; expect compile failure**
- [ ] **Step 3: Implement `query.rs`, `output.rs`; wire `main.rs`**
- [ ] **Step 4: Acceptance:** `cargo test -p ecc-graph --test query` passes; `cargo check -p ecc-graph` and clippy clean. Two `cargo check` failures in a row: stop and report for a medium rerun.
- [ ] **Step 5: Write `tools/gates/cg-t3.sh`** (do not run); it also times `ecc-graph callers wb_rules::Prices::cost` in `~/source/products/workboard-pilot` and prints PASS under 1 s.
- [ ] **Step 6: Commit** `feat(ecc-graph): query commands and output`

---

### Task 4: Launcher and lean plugin copy (`effort: low` - copies `bin/ecc-hook`)

**Files:**
- Create: `bin/ecc-graph` (copy of `bin/ecc-hook` with `ecc-hook` replaced by `ecc-graph`; hint `[ecc-graph] native binary missing; run: cargo build --release -p ecc-graph`)
- Test: `crates/ecc-graph/tests/launcher.rs`
- Outside the repo: `~/.local/share/ecc-plugin/bin/ecc-graph`, `~/.local/share/ecc-plugin/target/release/ecc-graph`, `~/.local/share/ecc-plugin-keep.txt` (`code-graph` appended to the first `[skills]` line)
- Create: `tools/gates/cg-t4.sh`

**Interfaces:**
- Consumes: the `ecc-graph` binary (Tasks 1-3).
- Produces: `bin/ecc-graph`; Task 5's skill calls `ecc-graph` or `~/.local/share/ecc-plugin/bin/ecc-graph`.

- [ ] **Step 1: Write `tests/launcher.rs`:** `launcher_without_binary_prints_hint_and_exits_zero` copies `bin/ecc-graph` into a temp dir with no `target/`, runs it with `sh`, asserts exit 0 and stderr equal to the hint line.
- [ ] **Step 2: Create `bin/ecc-graph`, `chmod +x`.**
- [ ] **Step 3: Acceptance:** `cargo test -p ecc-graph --test launcher` passes.
- [ ] **Step 4: Release build and install:** `heavy -p target/release/ecc-graph -- cargo build --release -p ecc-graph`; copy launcher and binary into `~/.local/share/ecc-plugin/`; update the keep list. Check: `~/.local/share/ecc-plugin/bin/ecc-graph defs cost` in `~/source/products/workboard-pilot` prints hits.
- [ ] **Step 5: Write `tools/gates/cg-t4.sh`** (do not run)
- [ ] **Step 6: Commit** `feat(ecc-graph): bin launcher`

---

### Task 5: Skill and pilot (not Rust; main session, through `agent-eval`)

**Files:**
- Create: `skills/code-graph/SKILL.md` (frontmatter `name: code-graph`, `description`; sections When to Use, How It Works, Examples; rules from the spec's Skill section), copied to `~/.local/share/ecc-plugin/skills/code-graph/`
- Merge: `code-graph-key` into `code-graph`
- Create: `docs/code-graph/pilot-runner.md` (per-run prompt, both arm configs), `tools/code-graph/score_pilot.py`, `docs/code-graph/pilot-results.csv`, `docs/code-graph/pilot-workboard.md`
- Raw runs: `~/work-archive/ECC/code-graph-pilot/{tool,graph,grep}/`
- Create: `tools/gates/cg-t5.sh`, `tools/gates/code-graph-score.sh`

**Interfaces:**
- Consumes: `pilot-key.json` (Task 0), installed `ecc-graph` (Task 4).
- Produces: `uv run tools/code-graph/score_pilot.py --key docs/code-graph/pilot-key.json [--errata docs/code-graph/pilot-key-errata.json] --runs ~/work-archive/ECC/code-graph-pilot` writing `pilot-results.csv` with columns `arm, question, run, tool_calls, tokens, wall_s, required_found, required_total, exclude_hits, extra_hits`. A site matches a key row on same path and same line.

- [ ] **Step 1: Write SKILL.md**; `npx markdownlint-cli skills/code-graph/SKILL.md` clean.
- [ ] **Step 2: Tool recall (criterion 1):** in `workboard-pilot`, one fixed query set per question with `--json` (Q1, Q3, Q4 `callers --depth 1`; Q2 `callees` of each old-path branch function, then `callers` of each callee; Q5 `impact --depth 3`), saved under `tool/`. Pass = every `required` row found, all five questions.
- [ ] **Step 3: Agent arms (criterion 2):** 2 arms x 5 questions x 3 runs = 30 `claude -p --output-format stream-json` runs in `workboard-pilot`, same model and lean plugin; the grep arm's plugin copy drops `code-graph` from the keep list and has no `ecc-graph` binary. Answer format: one `path:line` per line. If the batch must outlive the session: `heavy -d`, status file `~/.workboard/jobs/code-graph-pilot.json`.
- [ ] **Step 4: Score.** Criterion 2 passes when the graph arm's median tool calls per question are at least 40% below the grep arm's. Criterion 3 from `cg-t3.sh` timing and `NOTES.md` rebuild times. Criterion 4 from Task 2's `stale_query_starts_one_rebuild` and `missing_root_reported`.
- [ ] **Step 5: Write `pilot-workboard.md`:** key commit hash; errata if any, scored both ways; one PASS/FAIL line per criterion with the measured number; per-question table; every missed Required site by `path:line`.
- [ ] **Step 6: Gates:** `cg-t5.sh` reads `pilot-results.csv` and the tool-recall files and prints the four criteria. `code-graph-score.sh` counts from the repo (subcommands wired in `main.rs`, gates present, key commit recorded, criteria marked PASS in the report) and runs no tests.
- [ ] **Step 7: Commit** `docs(code-graph): skill and workboard pilot results`

---

## Final run (after Task 5)

Per `~/.claude/ref/plan-testing.md`: `/simplify` on the branch diff, an adversarial "where does it break" pass, then in parallel with output to files: `tools/gates/cg-t1.sh` to `cg-t5.sh`, `cargo fmt --all --check`, `cargo clippy -p ecc-graph --all-targets -- -D warnings`, one `cargo nextest run --workspace --no-fail-fast`, `npx markdownlint-cli skills/code-graph/SKILL.md docs/code-graph/*.md`. For each red gate, check out that task's checkpoint and rerun its gate to count `late`. Append the result line to `~/.claude/projects/-Users-romankagan-source-products-ECC/testruns.jsonl`. Then copy untracked outputs to `~/work-archive/ECC/code-graph/` and delete the worktree's `target/`.

---

## Addendum 2026-12-03 (spec "Addendum: refactoring queries")

Runs after the pilot round 2 commit. One implementer per task, one review each, then the final run
above covers both (add `cg-t7.sh` and `cg-t8.sh` to its gate list).

### Task 7: `ecc-graph unused` (`effort: low` - one command over the existing model)

**Files:** modify `src/query.rs`, `src/main.rs`, `src/output.rs` if needed; extend fixture
`tests/fixtures/mini` (regen via `regen.sh`); test `tests/query.rs`; create `tools/gates/cg-t7.sh`.

**Interfaces:** `pub fn unused(g: &Graph, crate_filter: Option<&str>, root: &Path) -> Vec<Hit>`
(root reads definition lines for visibility); hits carry `group: Some("tests only")` when only
tests refer to them. CLI `unused [--crate C]`; first status line
`[ecc-graph] unused cannot see: main/bin entry points, macro- or attribute-registered handlers, dyn and generic trait dispatch, serde/derive use, extern/FFI, config/shell/other repos`.

- [ ] Step 1: failing tests `unused_lists_uncalled_pub_fn`, `unused_omits_cross_crate_called`,
  `unused_marks_tests_only`, `unused_skips_impl_methods_and_main`, `unused_crate_filter`.
- [ ] Step 2: implement; acceptance `cargo test -p ecc-graph --test query unused`.
- [ ] Step 3: `cg-t7.sh` (do not run): runs `unused --crate wb_rules` in
  `~/source/products/workboard-pilot`, prints PASS if it exits 0 under 1 s and lists at least one hit.
- [ ] Step 4: SKILL.md row + blind spots. Commit `feat(ecc-graph): unused query`.

### Task 8: `ecc-graph deps` (`effort: low` - one command over the existing model)

**Files:** as Task 7; `tools/gates/cg-t8.sh`.

**Interfaces:** `pub struct Deps { pub needs: Vec<Hit>, pub used_by: Vec<Hit>, pub cycles: Vec<String> }`,
`pub fn deps(g: &Graph, module: &str) -> Option<Deps>` (`None` when no def matches). Text output:
`needs:` then per-crate subgroups, `used by:` likewise, then `cycle: ...` lines if any.

- [ ] Step 1: failing tests `deps_needs_grouped_by_crate`, `deps_used_by_outside_only`,
  `deps_flags_cycle`, `deps_no_cycle_when_one_way`, `deps_accepts_file_path`, `deps_unknown_module_exit_2`.
- [ ] Step 2: implement; acceptance `cargo test -p ecc-graph --test query deps`.
- [ ] Step 3: `cg-t8.sh` (do not run): `deps wb_rules::spend` in workboard-pilot under 1 s, exit 0.
- [ ] Step 4: SKILL.md row. Commit `feat(ecc-graph): deps query`.
