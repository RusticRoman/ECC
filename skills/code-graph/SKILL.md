---
name: code-graph
description: Query a compiler-grade call graph of a Rust repo with ecc-graph instead of grepping. Use before renaming, deleting, moving or changing the signature of a Rust symbol, and for questions like what calls X, what does X call, or what breaks if X changes.
metadata:
  origin: ECC
---

# Code Graph

`ecc-graph` answers who calls a Rust function, what it calls and what a change reaches, from
rust-analyzer SCIP indexes. One query replaces a round of grep and file reads, and it tells
same-named functions apart.

## When to Use

- Before renaming, deleting, moving or changing the signature of a Rust function, method, trait
  method, struct or enum.
- For "what calls X", "what does X call", "what breaks if X changes" and "is X still used".
- To find code left dead by a deletion: `callees` of what you delete, then `callers` of each.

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

- A symbol is a bare name (`totals`), a qualified path (`shop_core::cart::totals`)
  or a `path:line` inside it (the innermost definition there wins).
- Each hit is `path:line  enclosing_symbol`, sorted by path. The line is the call or reference
  site; `enclosing_symbol` is the function holding it. `[test]` marks test code.
- A bare name that matches several symbols prints `ambiguous: N matches` with each candidate
  and exits 2. Rerun with the qualified path of the one you mean.
- `--json` prints `{"status": [...], "hits": [...]}` for scripts.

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

Queries never wait for a rebuild. `ecc-graph index` rebuilds in the foreground if you need it.

### How far to trust it

- Complete for Rust calls that rust-analyzer resolves, across crates and Cargo roots.
- Blind to config, shell, JSON, SQL, string ids, and calls through `dyn Trait` beyond the trait
  method itself. Follow those up with grep.
- A `via trait` hit may dispatch to other impls. Read the site before counting it as a caller of
  one particular impl.

## Examples

Who breaks if `shop_core::cart::totals` changes its signature:

```text
$ ecc-graph callers totals
ambiguous: 2 matches
crates/shop-core/src/cart.rs:41  shop_core::cart::totals
crates/shop-tax/src/lib.rs:88  shop_tax::totals
$ ecc-graph callers shop_core::cart::totals
crates/shop-api/src/checkout.rs:57  shop_api::checkout::confirm
crates/shop-core/src/cart/tests.rs:3  shop_core::cart::tests  [test]
crates/shop-core/src/cart/tests.rs:30  shop_core::cart::tests::totals_round_down  [test]
```

The `cart/tests.rs:3` hit is a `use` line, not a call; it still breaks if the function is
renamed or moved.

Adding an argument to a trait method:

```text
$ ecc-graph defs shop_core::Pricing::price
crates/shop-core/src/lib.rs:19  shop_core::Pricing::price
$ ecc-graph callers shop_core::Pricing::price
crates/shop-core/src/cart.rs:66  shop_core::cart::line_total
impl:
crates/shop-api/src/promo.rs:24  shop_api::promo::Promo::price
crates/shop-core/src/list.rs:31  shop_core::list::ListPrice::price
$ ecc-graph callers shop_api::promo::Promo::price
via trait Pricing::price - may dispatch to other impls:
crates/shop-core/src/cart.rs:66  shop_core::cart::line_total
```

What a return-type change reaches, three levels up:

```text
$ ecc-graph impact shop_tax::rate
shop-api:
crates/shop-api/src/routes.rs:140  shop_api::routes::quote
shop-core:
crates/shop-core/src/cart.rs:70  shop_core::cart::line_total  (via trait Pricing::price - may dispatch to other impls)
shop-tax:
crates/shop-tax/src/lib.rs:52  shop_tax::totals
crates/shop-tax/src/lib.rs:97  shop_tax::tests::rate_for_zero  [test]
```

A rename needs the definition and every reference: `ecc-graph defs <path>` and
`ecc-graph refs <path>`, then grep the name in strings, docs and config.
