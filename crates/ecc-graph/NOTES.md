# ecc-graph notes

## SCIP facts (rust-analyzer 1.96.1, checked on tests/fixtures/mini-ws.scip)

- `Occurrence.enclosing_range` is filled on definition occurrences of functions, methods,
  modules and the crate root, so body ranges come from the index. `ranges.rs` only decodes SCIP
  ranges and picks the innermost body; tree-sitter-rust is not used.
- rust-analyzer also writes an `enclosing_range` on some reference occurrences (a call to
  `inner()` carries `inner`'s own body range). The loader ignores `enclosing_range` on
  references and computes the enclosing def from definition bodies in the same file.
- `SymbolInformation.relationships` is empty: no `is_implementation` link from impl method to
  trait method. Trait links come from the descriptor `impl#[Self][Trait]method().`, matched to a
  `Trait#method().` symbol seen in the graph (defs or ref targets), same crate first.
- A nested fn gets a symbol without its parent (`beta 0.1.0 inner().`, not `outer().inner().`).
  Two nested fns with the same name in one module would share a symbol.
- Closures have no symbol; a call inside a closure is enclosed by the fn around the closure.
- Locals (`local N`) are skipped: they are per document and would collide across files.
- `rust-analyzer scip <dir>` drops documents outside `<dir>`: `mini-solo.scip` holds only
  `solo/src/lib.rs`, not the path dependency `ws/alpha`. So `..` paths and a file indexed by two
  roots do not occur with this version; the loader still collapses `..` and keeps each file
  from its owner root in case another indexer version emits them.

## Display paths

`display` is the crate name (dashes as underscores) plus descriptor names. `crate/` is dropped,
`impl#[Self][Trait]` becomes `Self`, so `impl#[A][Prices]cost().` displays as `alpha::A::cost`.

## Fixture

`tests/fixtures/regen.sh` rebuilds `mini-ws.scip` and `mini-solo.scip`. Both fixture manifests
carry their own `[workspace]` table so cargo does not walk up into the ECC workspace.
