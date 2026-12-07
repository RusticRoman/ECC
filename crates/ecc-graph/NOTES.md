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
  for every kept candidate. `traits_of` returns all of them, `impls_of` lists the impl under each.
  The all-crates fallback can link an impl to an unrelated trait of the same name in another
  crate when the trait is neither referenced in the impl's file nor in its crate; fixing that
  needs the trait's path from the impl header, which the descriptor does not carry.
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

## Symbols outside the index (Rust inspection Task 5)

References to std and core items keep their SCIP symbol and have no definition. As indexed in
`mini-ws.scip` (rust-analyzer 1.96.1, version field `https://github.com/rust-lang/rust/library/{crate}`):

- `std::thread::sleep`: `rust-analyzer cargo std ... thread/functions/sleep().`, display
  `std::thread::functions::sleep` (the private module that defines it, not the re-export path).
- `Option::unwrap`: `` rust-analyzer cargo core ... option/impl#[`Option<T>`]unwrap(). ``, display
  `core::option::Option::unwrap`.
- `panic!`: `rust-analyzer cargo std ... macros/panic!`, display `std::macros::panic`.

`reaches <to>` therefore matches a display when the last segments are equal and the other
segments of `<to>` appear in the display in order, with `std` also matching `core` and `alloc`,
generic arguments and a trailing `!` ignored. This is wider than the spec's "equal or ending with
`::{to}`", which would miss `std::thread::sleep`.

## One symbol in several files

rust-analyzer names every target of a package (lib, `src/main.rs`, `src/bin/*.rs`, `build.rs`,
`tests/*.rs`) with the package crate name, so `main().` or the crate root `crate/` is defined
in several documents under one SCIP symbol. The loader keys defs by (symbol, path): a symbol
defined in more than one file gets the key `{symbol} @ {path}` per file, others keep the bare
symbol. A ref resolves to the def in its own file when there is one. Otherwise it goes to the
def file whose directory is the closest ancestor of the ref's file (`src/cli.rs` to
`src/main.rs`, `src/bin/tool/cmd.rs` to `src/bin/tool/main.rs`), with ties broken by target:
library, `src/main.rs`, `src/bin/`, `examples/`, `benches/`, `build.rs`, tests, then path.
Trait links from `link_traits` use the same rule. A module file of the binary in a package that
also has a library at the same depth resolves to the library. `raw_symbol` strips the suffix
before descriptor parsing. Two targets of one package now give two defs with the same display (`wb::main`), so a
name or `::` query lists both and `path:line` picks one.

## Library and test-target twins (Rust inspection Task 1)

`Document.position_encoding` is `1`, `UTF8CodeUnitOffsetFromLineStart`, on every document of
`mini-ws.scip` (rust-analyzer 1.96.1), so an occurrence column is a byte offset into its line. A
column that is not a char boundary reads as a `crate::` lead.

For a reference to a symbol defined in more than one file, the loader reads the path text at
the reference (`lead` in `load.rs`). A reference from another package, or one whose path starts
with the package's lib name (dashes as underscores), goes to the lowest-rank def file when that
file is the library (rank 0), also when the reference file holds its own copy. A `crate`,
`self` or `super` lead keeps the rule above. A token on a `use` line takes the first segment of
its `use` statement; a bare name takes the first segment of the `use` statement in the same file
that names it, else the rule above. Only shared symbols are read this way. `resolve` picks the
one def outside test paths when the others are all under test paths, and `deps` on a module path
(one holding `::`) drops members under test paths when the module also has members outside
them. A crate-level `deps gamma-tools` keeps the crate's integration-test items as members, as
before: they are the crate's own items, not twins of a library module. A `.scip` file is loaded only
when the manifest holds an entry of that name with the same dir.

Limits kept:

- a package whose `[lib] name` differs from its package name: its lib-name lead is not
  recognised, so such references fall back to the `crate::` rule;
- a glob import (`use p::*;`): a bare name it brings in has no `use` statement naming it, so it
  falls back to the `crate::` rule;
- a tie between `src/lib.rs` and `src/main.rs` for a `crate::` path: the rule above picks the
  library.

## Display paths

`display` is the crate name (dashes as underscores) plus descriptor names. `crate/` is dropped,
`impl#[Self][Trait]` becomes `Self`, so `impl#[A][Prices]cost().` displays as `alpha::A::cost`; generics are dropped from the self
type (`alpha::Wrap::show`).

## Fixture

`tests/fixtures/regen.sh` rebuilds `mini-ws.scip` and `mini-solo.scip`. Both fixture manifests
carry their own `[workspace]` table so cargo does not walk up into the ECC workspace.

## Index, manifest and freshness (Task 2)

- Roots: every git-listed `Cargo.toml` (tracked, or untracked and not ignored, no `target/`
  path part under a dir that holds a `Cargo.toml`) with a `[workspace]` table, plus `[package]`
  manifests no workspace lists as a member. Manifests under `tests/fixtures/` are skipped, and
  their files are left out of every root's hashes. Members come from `cargo metadata --no-deps`; when it fails (a broken manifest mid
  refactor) members fall back to the package dirs under the workspace, so discovery never fails
  on a broken tree. Name is `root` for the git root and the dir with `/` as `-` when no dir
  part holds a `-` (`rust/server` is `rust-server`). A dir with a `-` in a part, or the dir
  `root`, gets `--` plus the first 8 hex digits of the SHA-256 of its dir (`rust/wb-tray` is
  `rust-wb-tray--<hash>`). Plain names never hold `--`, so a name depends only on its own dir
  and adding `a-b` next to `a/b` does not rename `a/b`. Names from before this scheme that had a
  `-` in a dir part come up `not indexed` once and are rebuilt. A manifest entry whose `dir`
  differs from the root's dir counts as not indexed, and its `.scip` is not loaded.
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
  `index` with the locked fd left open across exec and named in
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
- `index` and `ensure_rebuild` take a `Runner` (indexer, binary, extra env). The CLI builds it
  from `ECC_GRAPH_INDEXER` and `ECC_GRAPH_BIN`; tests build their own, so no test sets process env.
- A lock or spawn error is a `Rebuild::Failed` with a `cannot start rebuild` status line.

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
  `Trait::method` is the last two segments of the trait method's display, so two same-name traits
  in different modules share one label and one `callers` group.
  `callers` groups by it; `impact` groups by crate and prints it in parentheses after the line.
- Hit lines are `path:line  enclosing`, with two spaces and `[test]` appended for test code; `-` when the ref
  has no enclosing def. Output is sorted by group (ungrouped first), then path and line.
- `--json` errors (no match, ambiguous, no index, not a git repo) print the same object with an
  `error` string; `hits` holds the candidates of an ambiguous name. `enclosing` and `crate_name`
  are `null` when the ref has no enclosing def. `deps --json` puts cycles in their own `cycles`
  array.
- `path:line` takes a path relative to the git root, to the cwd, `./`-prefixed or absolute. A
  line inside no fn, method or type body (only a module) is no match.
- `deps` reports a needed enum variant or struct field as its enum or struct.
- `--depth` must be at least 1, and `unused --crate` with no such crate exits 2.
- `callers` and `impact` drop refs with no enclosing def or whose enclosing def is a module
  (`use` lines, other top-level refs): they are not call sites and would pull in every ref to the
  crate when walking up. `refs` keeps them.

## Interface changes from the plan text

- `Hit.enclosing` and `Hit.crate_name` are `Option<String>`; `--json` prints `null` where the
  plan had `"-"` (a ref with no enclosing def). Text output still prints `-`.
- `Hit.group` is `Option<Group>` (`Via`, `Crate`, `TestsOnly`, `Needs`, `UsedBy`), serialized as
  the same strings as before, and `Hit` has an added `via` field.
- `unused` returns `Option<Unused>` (`None` for an unknown `--crate`), with `hits` and
  `unreadable`; `Deps.cycles` is `Vec<Cycle>` (`crate_name`, `needs`, `used_by`), printed in
  `deps --json` as objects in a `cycles` array.
- Text-mode errors print status lines (stale, rebuilding, blind-spot notes) first, then the
  error line: with a stale index stdout starts with `[ecc-graph] ...` status lines, not with
  `ambiguous: {n} matches`. Read the first line that does not start with `[ecc-graph]`.

## Launcher (Task 4)

- `bin/ecc-graph` is `bin/ecc-hook` with the name swapped. Installed on mac1 at
  `~/.local/share/ecc-plugin/bin/ecc-graph` with the release binary at
  `~/.local/share/ecc-plugin/target/release/ecc-graph`; `code-graph` added to the keep list skills.
- Release query time with the installed binary on workboard-pilot, fresh index:
  `refs wb_rules::Prices::cost` 0.41 to 0.45 s over three runs.

## Import references in callers and impact

rust-analyzer sets no Import bit in `symbol_roles` (checked on the fixture index and on the workboard `rust-server.scip`: no occurrence has role 2). So the loader marks a reference as an import when its source line, trimmed, is part of a `use` statement: from a line starting with `use`, `pub use`, `pub(crate) use`, `pub(super) use` or `pub(in ...) use` and a space, through the line holding its `;`. Each file is scanned once at load. `callers` and `impact` drop only those; other module-level references stay, with the module or `-` as enclosing. `refs` is unchanged.

## Changed set (Rust inspection Task 2)

- `git diff` runs with `--no-renames`: a renamed file is a deleted old path (every function the
  index holds for it) plus a new path mapped like any other file. The `rename to` header is still
  parsed by `hunks`.
- A hunk anchored at line 0 (lines added at the top of a file) holds no line on that side, so it
  maps to no enclosing function and counts as one line outside any function.
- `files` in `changed: {n} defs in {f} files` counts the files that hold a changed definition.
- A file listed by several roots is mapped by any of their hashes: new side if one equals the
  working file, else old side if one equals the base blob.
- `GraphError::Git` messages: `unknown revision {rev}`, `no merge base of {rev} and HEAD`.

## Later work (speed)

- Every query runs `cargo metadata --no-deps` per workspace and `git ls-files` for discovery and
  freshness. Caching both in the manifest keyed by the `Cargo.toml` hashes would cut most of the
  fixed cost.
- Index load allocates a `String` per occurrence symbol and parses descriptors several times
  (`Parsed::of` in `add_def`, again in `link_traits` for every def and ref target). Interning
  symbols and parsing once per symbol would shrink load time and memory.
- `link_traits` scans all defs and ref targets for type names on every load; it could be stored
  with the index.
- The freshness check hashes every indexed file on every query. Comparing size and mtime first
  and hashing only files that differ would skip most of the work.

## effects

`effects <from>` walks the same call graph as `reaches` and classifies every outside callee
(SCIP symbol ending in `().` or `!`, no definition in the index) by display path prefix against
the table in `reach.rs`. Type and module references (`std::fs::File`, `std::env`) are skipped so
an import or a type annotation is not an effect. One hit per (effect, function), the first call
site in that function. `unsafe`, statics and FFI are not in SCIP occurrences and stay blind.
