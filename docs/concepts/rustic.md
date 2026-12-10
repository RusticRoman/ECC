# Rustic

Contract-first Rust for agent-written code.

## Idea

Truss (Bret Taylor, `finiteloop/truss`) argues that code written by agents should be optimized for
human verification rather than human authoring, and that tokens spent at authoring time buy
lasting correctness. Truss does this with a new language: every function has a contract, and every
implementation ships a machine-checked proof.

Rustic takes the same bet without a new language. Rust already proves memory safety at compile
time. Rustic adds a written contract for every public function and checks the rest of each contract
with tools that exist today: tests derived from the contract, a call-graph scan of effects, and
gates that the author never grades.

## The contract

Every public function a spec adds or changes carries a contract next to its signature:

```text
fn replace(xs: &mut [u8], i: usize, x: u8) -> u8
  requires: i < xs.len()
  ensures:  result == old(xs[i]); xs[i] == x; every other slot unchanged
  effects:  none
  panics:   never
```

- `requires`: what the caller must guarantee.
- `ensures`: what the function guarantees. Each line is one acceptance test or property.
- `effects`: the classes the function may reach: `fs`, `net`, `process`, `env`, `stdio`, `time`,
  `thread`, `panic`, or `none`.
- `panics`: `never`, or the condition under which it may.

A contract that needs a paragraph means the function does too much.

## How each part is checked

| Contract part | Truss | Rustic |
|---------------|-------|--------|
| Memory safety | Proof | Rust compiler |
| `requires` / `ensures` | Proof in `package.proof` | Tests written from the contract, never from running the code; proptest, Kani or Miri where a bug is expensive |
| `effects` | Checked by the compiler | `ecc-graph effects <fn>` must report no class outside the list |
| `panics` | Proof | Tests, plus Kani where it matters |
| Independent check | Verifier re-checks the provider's proof | Gate script written before the code, run by someone other than the author |

## Workflow

1. Spec: contracts first, one per public function, each sub-spec tagged `effort: low|medium`.
2. Medium tasks lock interfaces (types, traits, module boundaries). Low tasks implement against
   fixed signatures and invent no design.
3. Before any code, the implementer writes a gate script from the task's "done =" line and does
   not run it.
4. Implementation runs a compile loop (`cargo check`, `cargo clippy -D warnings`).
5. The main session runs the gate and `ecc-graph effects` for each new public function.
6. One final run: `/simplify`, an adversarial pass, then all gates and the full suite.

The ecc-gain plan (`docs/superpowers/plans/2026-12-09-ecc-gain.md`) is the first plan written this
way end to end.

## What Rustic gives up

- No proofs. A contract that the tests miss can still be broken.
- No verified compilation. rustc is trusted.
- No contract-to-provider binding. Truss lets `Map` bind to `HashMap` or `SortedMap` with each
  proven to conform; a Rustic contract describes one function. Traits are the nearest equivalent,
  and their contracts are checked per implementation, by tests.
- The effects scan reads the call graph, so effects reached through trait objects, function
  pointers or FFI can be missed.

## Where it could go

- Contracts as structured doc attributes that `ecc-graph` parses, so `effects` is checked on every
  index rather than by hand after a task.
- Generate the skeleton of each `ensures` test from the contract.
- Kani harnesses for `panics: never` on small pure functions.
- Trait-level contracts that every implementation's tests must satisfy, the closest step toward
  Truss providers.

## Name

"Rustic" means Rust plus contracts. `rustic` is already the name of a Rust backup tool
(`rustic-rs`), so the name works for internal use but would collide as a published crate or binary
name.
