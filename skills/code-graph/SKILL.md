---
name: code-graph
description: Use for ANY question about Rust code relationships, in a repo of any size - what calls X, who uses X, what does X call, what breaks if X changes, is X still used or dead, and before renaming, deleting, moving or changing the signature of a Rust function, method, trait, struct or enum. Run ecc-graph first, then grep only for what it cannot see.
metadata:
  origin: ECC
---

# Code Graph

`ecc-graph` answers who calls a Rust function, what it calls and what a change reaches, from
rust-analyzer SCIP indexes. One query replaces a round of grep and file reads, and it tells
same-named functions apart.

## When to Use

Run `ecc-graph` first, before any grep or file read, whenever a Rust question is about how code
connects. This holds for small repos and one-line questions too.

- "What calls X", "who uses X", "where is X called from", "what does X call".
- "What breaks if X changes", "which impls change", "which endpoints are affected".
- "Is X still used", "what becomes dead if I remove Y": `callees` of what you remove, then
  `callers` of each.
- Before renaming, deleting, moving or changing the signature of a Rust function, method, trait
  method, struct or enum.

Use grep instead for text, string ids, SQL table names, config, shell scripts, JSON, docs and
non-Rust code. The graph holds none of them.

## How It Works

Run `ecc-graph` if it is on `PATH`, else `~/.local/share/ecc-plugin/bin/ecc-graph`. Run it from
anywhere inside the repo; it finds the git root and every Cargo root under it.

| Command | Answer |
|---|---|
| `ecc-graph defs <name>` | definition line of each matching symbol |
| `ecc-graph refs <symbol>` | every reference, definition excluded |
| `ecc-graph callers <symbol> [--depth N]` | call sites, default depth 1 |
| `ecc-graph callees <symbol>` | calls made inside the symbol's body |
| `ecc-graph impact <symbol> [--depth N]` | transitive callers grouped by crate, default depth 3 |
| `ecc-graph unused [--crate C]` | `pub` items with no reference outside their own body and tests; test-only ones marked `[tests only]` |
| `ecc-graph deps <module>` | for a module (`wb_rules::spend`) or file path: `needs:` symbols it uses from outside, `used by:` sites outside that use it, each grouped by crate, and `cycle:` lines when one crate is in both |
| `ecc-graph diff-impact [--base REV] [--depth N]` | for each definition changed since `--base` (default `HEAD`), its callers whose enclosing definition is not itself changed, grouped under `{display} ({path}:{line}):`, default depth 1; changed definitions with no such caller go on a `no callers outside the change:` line |
| `ecc-graph tests-for [--base REV] [--nextest] [SYMBOL...]` | test functions (`#[test]`, `#[rstest]`, `#[test_case]`) that reach the symbols, or the definitions changed since `--base` (default `HEAD`), through any number of calls, grouped by package; `--nextest` prints one `cargo nextest run` line per Cargo root instead; targets no test reaches go on a `no test reaches:` line |
| `ecc-graph reaches <from> <to>` | shortest call path from a function, module path or file to a function, method or outside symbol (`std::thread::sleep`, `Option::unwrap`), one call site per line, first to last; `(impl)` marks a step from a trait method into one of its impls; `no call path` when none |
| `ecc-graph effects <from>` | side effects a function, module path or file reaches through any number of calls, grouped by effect (`fs`, `net`, `process`, `env`, `stdio`, `time`, `thread`, `panic`), one line per function and effect at its first such call, naming the outside call; `no effects found` when none; check it against a spec's `effects` line |
| `ecc-graph untested [--crate C] [--all]` | functions and methods no test function reaches through calls, under `not reached by any test:`, after a `{r} of {m} functions reached by tests` line; default `pub` ones, `--all` adds private ones and trait impl methods; the static call graph, not coverage |
| `ecc-graph health [--root DIR] [--only compile\|robust\|speed]... [--report-only] [--runner CMD]` | runs cargo tools (build timings, duplicate deps, test targets, llvm-lines, machete, clippy, audit, unsafe scan, bloat) on one Cargo root and writes `report.md` and `health.json` under `.ecc-graph/health/{root name}/`; a missing tool is a skipped step with its install command; exits 0 once the report is written |
| `ecc-graph rebuild-cost <file>` | packages that recompile when the file changes: the owner and every workspace package that depends on it across Cargo roots, after a `rebuilds: {n} crates, {s} s` line; per package seconds from the last `health --only compile` run (`-` without) and `owner`, `uses this file` or `depends only`, slowest first |

- A symbol is a bare name (`reserve`), a qualified path (`inventory::stock::reserve`)
  or a `path:line` inside it (the innermost definition there wins). The path may be relative
  to the git root or the current dir, or absolute. A line outside every function, method or type
  body (a `use` line, a `mod` line) matches nothing.
- Each hit is `path:line  enclosing_symbol`, sorted by path. The line is the call or reference
  site; `enclosing_symbol` is the function holding it. `[test]` marks test code.
- A bare name that matches several symbols prints `ambiguous: N matches` with each candidate
  and exits 2. Rerun with the qualified path of the one you mean. Each binary, `build.rs` and
  integration test of a package has its own `main` under the same path (`wb::main`); pick one
  with `path:line`.
- `--json` prints `{"status": [...], "hits": [...]}` for scripts. Errors add an `"error"`
  string and exit 2; `deps` adds a `"cycles"` array; `tests-for --nextest` adds a `"nextest"` array.
- `deps` reports a needed enum variant or struct field as its enum or struct.

### Trait methods

`callers` of an impl method gives direct calls first, then a group
`via trait Trait::method - may dispatch to other impls:`. Those sites call the trait method
through a generic bound or `dyn`; they reach this impl only for some types. `callers` of the
trait method itself lists calls through the trait plus an `impl:` group with every implementing
method, whose signatures must change with the trait. `impact` prints the same label in
parentheses after the line.

### Status lines

A line starting `[ecc-graph]` before the hits limits the answer. Never drop it from a report.

- `stale: N files changed; rebuild started ..., answering from old index` or
  `stale: rebuild running for N s, ...`: the answer may miss recent edits. If the change
  touches freshly edited code, rerun the query once the stale line is gone.
- `stale: N files changed since index (run: ecc-graph index)`: no rebuild is running, often
  after a failed one. Run `ecc-graph index` if the change touches freshly edited code.
- `not indexed: <dir>`: that Cargo root has no index yet, so its callers are missing. A rebuild
  has started; rerun later, or grep that dir meanwhile.
- `no index yet; rebuild started, rerun when it finishes`: no answer yet.
- `last rebuild failed, see .ecc-graph/rebuild.log`: read the log; the answer is from an old
  index.
- `no symbol matches <x>`: check the name with `defs`, or grep.
- `no crate matches <c>` from `unused --crate`: check the package name.
- `cannot start rebuild: ...`: the lock or the spawn failed; run `ecc-graph index` by hand.

Queries never wait for a rebuild. `ecc-graph index` rebuilds in the foreground if you need it.

### How far to trust it

- Covers Rust calls that rust-analyzer resolves, across crates and Cargo roots.
- Blind to calls generated by `macro_rules!` or proc-macro expansion: a function called only
  from inside a macro body shows no caller at the expansion site, and `unused` may list it.
  Grep for the macro name before trusting `callers`, `impact`, `refs` or `unused` on code that
  macros call.
- Blind to config, shell, JSON, SQL, string ids, and calls through `dyn Trait` beyond the trait
  method itself. Follow those up with grep.
- A `via trait` hit may dispatch to other impls. Read the site before counting it as a caller of
  one particular impl.
- `unused` lists candidates, not dead code. It cannot see `main` and binary entry points,
  handlers registered by macros or attributes, calls through `dyn Trait` and generic trait
  impls, serde and other derive-generated use, `extern` and FFI exports, or callers in config,
  shell, JSON or other repos. Grep for the name before deleting. Trait impl methods, private
  items, a crate-root `main` and `#[test]` functions are never listed. A type's own impl
  headers in its own crate do not count as uses, but impls in other crates do. A dead trait
  whose only uses are impls is not listed, since its impl headers count as uses.
- `deps` has the same blind spots as `unused`, so a clean `used by:` is not proof that nothing
  else uses the module. `needs:` skips std and external crates. `cycle:` is crate-level only: no
  line means no crate-level cycle, not that the module's internal paths are untangled.
- A name that a library and a test target under `tests/` both define resolves to the library
  copy; reach the test-target copy by `path:line`.

### Is it paying off?

Run `ecc-graph gain` for a report of graph queries, hook catches and grep misses, with an estimate of tokens and time saved. The estimates come from the pilot calibration in `docs/code-graph/gain-calibration.md`. A miss is a grep for a name the fresh graph holds. Names under 5 characters never count, and a grep within 10 minutes of a graph query in the same session never counts, whatever it was for. A branch switch that rewrites file times reads as stale, so no misses count until the next index. Set `ECC_GAIN=0` to turn recording off; the report still reads what is already recorded.

## Examples

```text
$ ecc-graph defs reserve
crates/inventory/src/stock.rs:12  inventory::stock::reserve
```

```text
$ ecc-graph refs inventory::stock::reserve
crates/inventory/src/lib.rs:4  inventory
crates/orders/src/place.rs:38  orders::place::submit
```

```text
$ ecc-graph callers inventory::stock::reserve
crates/orders/src/place.rs:38  orders::place::submit
crates/inventory/src/stock.rs:90  inventory::stock::tests::reserve_twice  [test]
```

`callees` lists the call sites inside the body; the symbol after each line is the function
called:

```text
$ ecc-graph callees orders::place::submit
crates/orders/src/place.rs:35  orders::place::validate
crates/orders/src/place.rs:38  inventory::stock::reserve
```

```text
$ ecc-graph impact inventory::stock::reserve --depth 2
inventory:
crates/inventory/src/stock.rs:90  inventory::stock::tests::reserve_twice  [test]
orders:
crates/orders/src/api.rs:21  orders::api::post_order
crates/orders/src/place.rs:38  orders::place::submit
```

Before a commit, run the tests that reach what the diff changed:

```text
$ ecc-graph tests-for --base main --nextest
[ecc-graph] diff queries cannot see: callers through macros or attributes that register handlers, dyn dispatch on traits from other crates, doctests, callers in other repos
cargo nextest run --manifest-path crates/Cargo.toml -E '(package(=inventory) & (test(=stock::tests::reserve_twice)))'
```
