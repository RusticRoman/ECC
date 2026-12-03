# ecc-graph notes

## SCIP facts (rust-analyzer 1.96.1, checked on tests/fixtures/mini-ws.scip)

- `Occurrence.enclosing_range` is filled on definition occurrences of functions, methods,
  modules and the crate root, so body ranges come from the index. `ranges.rs` only decodes SCIP
  ranges and picks the innermost body; tree-sitter-rust is not used.
- rust-analyzer also writes an `enclosing_range` on some reference occurrences (a call to
  `inner()` carries `inner`'s own body range). The loader ignores `enclosing_range` on
  references and computes the enclosing def from definition bodies in the same file.
- `SymbolInformation.relationships` is empty: no `is_implementation` link from impl method to
  trait method. Trait links come from the descriptor `impl#[Self][Trait]method().`. The trait
  is the last bracket, reduced to its last `::` segment without generics. Candidate traits are
  `Trait#` symbols seen in the graph; the loader keeps those referenced in the impl's file, else
  those in the impl's crate, else all of them, and links the impl to `<trait symbol>method().`
  for every kept candidate. `trait_of` returns the first, `impls_of` lists the impl under each.
- Descriptor shapes seen: `impl#[A][Prices]cost().`, `` impl#[`Wrap<T>`][Show]show(). `` for a
  generic self type and a module-qualified trait (`show::Show`), `impl#[A][Display]fmt().` for
  `std::fmt::Display`, linked to `core ... fmt/Display#fmt().`. The trait name in the bracket is
  never path-qualified in rust-analyzer 1.96.1.
- A nested fn gets a symbol without its parent (`beta 0.1.0 inner().`, not `outer().inner().`).
  Two nested fns with the same name in one module would share a symbol.
- Closures have no symbol; a call inside a closure is enclosed by the fn around the closure.
- Locals (`local N`) are skipped: they are per document and would collide across files.
- `rust-analyzer scip <dir>` drops documents outside `<dir>`: `mini-solo.scip` holds only
  `solo/src/lib.rs`, not the path dependency `ws/alpha`. So `..` paths and a file indexed by two
  roots do not occur with this version; the loader still collapses `..` and keeps each file
  from its owner root, covered by the synthetic-index test `shared_file_normalized_and_taken_from_owner`.

## Display paths

`display` is the crate name (dashes as underscores) plus descriptor names. `crate/` is dropped,
`impl#[Self][Trait]` becomes `Self`, so `impl#[A][Prices]cost().` displays as `alpha::A::cost`; generics are dropped from the self
type (`alpha::Wrap::show`).

## Fixture

`tests/fixtures/regen.sh` rebuilds `mini-ws.scip` and `mini-solo.scip`. Both fixture manifests
carry their own `[workspace]` table so cargo does not walk up into the ECC workspace.

## Index, manifest and freshness (Task 2)

- Roots: every git-listed `Cargo.toml` (tracked, or untracked and not ignored, no `target/`
  path part) with a `[workspace]` table, plus `[package]` manifests no workspace lists as a
  member. Members come from `cargo metadata --no-deps`; when it fails (a broken manifest mid
  refactor) members fall back to the package dirs under the workspace, so discovery never fails
  on a broken tree. Name is the dir with `/` as `-`, `root` for the git root itself.
- Manifest rule for path-dependency packages (Ruling 8): rust-analyzer 1.96 indexes only files
  under the directory it runs on, so `solo`'s index never holds `ws/alpha` files. A root's
  manifest entry hashes its own indexed files, every `.rs` file under its dir (nested roots
  excluded), plus every `.rs` file of its direct path-dependency packages outside the root
  (dependencies with a `path` in that root's `cargo metadata --no-deps`). An edit to
  `ws/alpha/src/lib.rs` makes both `ws` and `solo` stale. Transitive path dependencies are not
  followed. New files are detected only under the root's own dir; a new file in a dependency
  needs a `mod` line in an existing file, which is hashed.
- Hashes are taken before the indexer runs, so an edit during a rebuild leaves the root stale.
- `Manifest::read` and `write_atomic` take the index dir (`index_dir(git_root)`), not the git root.
- `Freshness.changed_files` (distinct changed paths) is an addition to the brief's struct: the
  status line counts files, and summing `changed` counts a shared file once per root.
  `missing` holds root dirs (`.` for the git root), as the `not indexed` line prints them.
- Lock `.ecc-graph/rebuild.lock` is an `flock(LOCK_EX|LOCK_NB)` held for the whole rebuild;
  the kernel drops it when the holder dies, so a dead holder needs no pid check and two racers
  cannot both win. The file is never removed. The pid inside is only informational, and its
  mtime gives the `running for {s} s` figure. `ensure_rebuild` takes the flock, spawns
  `index --background` with the locked fd left open across exec and named in
  `ECC_GRAPH_LOCK_FD`; the child checks that fd is the lock file (dev and inode), relocks it,
  sets close-on-exec again so rust-analyzer does not inherit it, and writes its pid. The parent
  closes its copy, so the child alone holds the lock. `ECC_GRAPH_BIN` overrides
  `current_exe()` (tests point it at the real binary, since `current_exe()` there is the test
  harness). A spawned child is not reaped by a long-lived parent; queries are short-lived.
- `cargo metadata` errors: `index` fails that root (old index kept, backoff applies) instead of
  dropping its path-dependency hashes; `discover` falls back to package dirs only on a
  metadata failure, printing `[ecc-graph] cargo metadata failed for {dir}; using package dirs`,
  and returns other errors.
- A missing indexer (spawn `NotFound`, or the rustup proxy saying the component is not
  installed) stops the run, keeps roots already built and records `last_failure`, so queries
  back off instead of spawning a rebuild each time.
- `tests/index.rs` sets process env (`ECC_GRAPH_INDEXER`, `FAKE_*`), so it relies on nextest running each test in its own process.

## Workboard index run (2026-12-03, pilot at 14e3d61d)

Debug build, `nice -n 10`, local Mac, rust-analyzer 1.100.0 (stable; workboard has no toolchain
pin), cold rust-analyzer caches. 3 roots found: `rust/server` (workspace, 9 members),
`rust/wb`, `rust/wb-tray`.

| root           | duration | files hashed | scip size |
|----------------|---------:|-------------:|----------:|
| rust/server    |  162.8 s |          195 |   20.2 MB |
| rust/wb        |   21.7 s |           45 |    6.6 MB |
| rust/wb-tray   |   61.3 s |           44 |    0.7 MB |
| total (wall)   |  246.8 s |              |           |

A second `index` with nothing changed printed `index is fresh` in 0.36 s (discovery, cargo
metadata and hashing). rust-analyzer printed one `Duplicate symbol: ... wbd 0.1.0 users().`
warning. Log: `target/cg-t2/workboard-index.log` in this worktree (not committed).

## Queries (Task 3)

- Query latency on workboard-pilot (3 roots, 27 MB of SCIP, 4290 git files), fresh index, no
  rebuild started: release build 0.50 to 0.65 s for `callers wb_rules::Prices::cost`. The 1 s budget
  is judged on the release build, and `tools/gates/cg-t3.sh` times that binary. A debug build takes
  2.1 to 3.3 s, mostly protobuf decode, symbol parsing and file hashing.
- An impl method linked under several same-name traits keeps every link (`traits_of`); `callers`
  and `impact` follow each trait, and walk trait dispatch again at every depth.
- `via` on a hit holds `via trait {Trait::method} - may dispatch to other impls` or `impl`.
  `callers` groups by it; `impact` groups by crate and prints it in parentheses after the line.
- Hit lines are `path:line  enclosing`, with `  [test]` appended for test code; `-` when the ref
  has no enclosing def. Output is sorted by group (ungrouped first), then path and line.
- `callers` and `impact` drop refs with no enclosing def or whose enclosing def is a module
  (`use` lines, other top-level refs): they are not call sites and would pull in every ref to the
  crate when walking up. `refs` keeps them.

## Launcher (Task 4)

- `bin/ecc-graph` is `bin/ecc-hook` with the name swapped. Installed on mac1 at
  `~/.local/share/ecc-plugin/bin/ecc-graph` with the release binary at
  `~/.local/share/ecc-plugin/target/release/ecc-graph`; `code-graph` added to the keep list skills.
- Release query time with the installed binary on workboard-pilot, fresh index:
  `refs wb_rules::Prices::cost` 0.41 to 0.45 s over three runs.

## Import references in callers and impact

rust-analyzer sets no Import bit in `symbol_roles` (checked on the fixture index and on the workboard `rust-server.scip`: no occurrence has role 2). So the loader marks a reference as an import when its source line, trimmed, is part of a `use` statement: from a line starting `use ` or `pub use `, `pub(crate) use `, `pub(super) use `, `pub(in ...) use ` through the line holding its `;`. Each file is scanned once at load. `callers` and `impact` drop only those; other module-level references stay, with the module or `-` as enclosing. `refs` is unchanged.
