---
name: auditing-specs
description: Use when one or more design specs are drafted and need checking before an implementation plan, or when asked whether specs have a definition of done, measurements, expectations, future-proofing, error-proofing, contradictions between them, or an adversarial or cross-spec review
user-invocable: true
argument-hint: "[spec paths or directory]"
---

# Auditing specs

## Overview

A spec passes when every claim in it can be checked against a source and every
failure it could cause has a stated answer. The audit is an author pass over all the
specs at once, fresh-eyes adversarial reviewers, and a verify-before-accept step for
every finding. Findings are applied, then reported in one table.

## When to use

- A spec or a set of specs is "done" and the next step is a plan or code.
- The user asks about DoD, measurements, expectations, future proof, error proof,
  contradictions, adversarial review or a cross-spec pass.
- A batch of specs was written by subagents, each seeing only its own.

Not for a code diff (use the code-review skill) or a one-paragraph task note.

## The six checks, per spec

Each check passes only if the predicate holds. Quote the offending text when it fails.

1. **DoD.** A status line; every design element maps to an acceptance criterion; a
   ship / no-ship rule names metric, set and gate; no TBD; each phase says what
   "done" means.
   A Rust sub-spec carries `effort: low|medium` plus a reason that fits the criteria in
   `~/.claude/ref/RUST_PYTHON_PRACTICES.md` section 13; a low spec lists exact
   signatures, the files it touches and its `cargo check` / `cargo test <name>` command.
   Each public function a Rust spec adds or changes has a contract (requires / ensures /
   effects / panics, practices section 13 "Contracts"); every `ensures` line maps to a test,
   and `effects` uses only the `ecc-graph effects` classes or `none`.
2. **Measurement.** Every claimed improvement names metric, set, baseline arm and
   gate. Every cited number points at a file, commit or probe output in a repo, never
   at a memory note. Targets are measurable at the stated n (interval or MDE). Judged
   sets state who judges, how many, and the agreement floor.
3. **Expectations.** The expected outcome is written, with what ships if it fails.
   Estimates are labelled as estimates and carry a go / no-go threshold.
4. **Future-proof.** Derived artifacts carry versions and input hashes; an ID
   stability rule exists; index or schema changes follow the rebuild / alias
   discipline; external sources are snapshotted; logic two specs share lives in one
   module with a contract test; names fit infrastructure constraints (roles,
   patterns, limits).
5. **Error-proof.** Wrong inputs come first in the acceptance list: missing file or
   field, empty or short input, external source down, stale sidecar, timeout,
   unmapped id, pagination, concurrency, mutable global state. Each names its
   degrade behaviour and its log line.
6. **Contradictions.** Declared dependencies match what the design needs; the order
   respects the dependencies; a number has one value across specs; a term has one
   meaning; every `file:line` and every artifact relied on exists on main, not on a
   branch; tests derive from the requirement, not from the implementation.

## Process

1. Read every spec in one context and do the cross-spec pass yourself: the umbrella's
   dependency table against each header, order against dependencies, shared numbers,
   shared modules, phase boundaries.
2. In parallel, dispatch fresh adversarial reviewers (general-purpose agents, never
   forks, the strongest model allowed), two or three specs each, using
   `reviewer-prompt.md`. Tell them which decisions are already made.
3. Verify every finding against its source before accepting it: open the file, grep
   the line, count the rows, check the branch. Reject with a reason. This includes
   findings against text you wrote yourself.
4. Apply the fixes. Split a spec whose parts have different dependencies (a
   no-rebuild part and a rebuild part). Add a manifest to the umbrella when several
   specs touch one artifact (a rebuild, a shared data file).
5. Scan cross-references, numbering, and the user's banned patterns.
6. Report one table: spec, finding, class, status (fixed / needs decision /
   rejected with reason), plus line deltas and the decisions the user still owns.

## Common mistakes seen in baseline runs

- A number copied from a note: "text-fingerprint duplicates" that were a metadata
  key. Re-derive from the source file.
- A power statistic defined from a null comparison of identical arms, which is
  always zero. Define MDE from the baseline arm's per-query spread.
- A test written from the implementation, asserting the wrong direction. Derive it
  from the definition.
- A baseline arm whose code lives on a branch. Port it as a config flag, or use the
  recorded numbers and say so.
- A gate no acceptance example can pass, such as a digit-only regex for Hebrew
  numerals. Trace each example through the gate.
- A top-k re-rank on a paged request. Fetch one window, re-rank, slice.
- A resource named outside the pattern the service role can read.
- The same grammar or table designed in two specs. One module, one contract test.
- "The rebuild repairs it" with the cause unknown. Make it a gate and name an owner.
- The dependency table says A needs B while the order runs A first.
- Line numbers cited from memory. Re-grep at audit time.
- A line number read in a working tree with uncommitted edits. Cite the commit it
  holds on, or both.
- A spec fixed once and not re-audited. The test run on a rewritten spec found 13
  new defects; a rewrite is a new draft.

## Red flags

- "The specs are short, skip the reviewers."
- "That number is from my notes."
- "The reviewer checked it" or "I wrote it, so it is right."
- A finding accepted without opening the file it cites.
