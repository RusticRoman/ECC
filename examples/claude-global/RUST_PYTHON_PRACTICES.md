# Rust + Python Engineering Practices

Handoff document for Claude Code sessions. Reference this file from the repo's root `CLAUDE.md` (for example: "Read and follow `docs/RUST_PYTHON_PRACTICES.md` before any Rust or Python work").

This is a sanitized copy of a personal global practices file. Sections 1, 6, 8 and 10 described
one team's machines (build hosts, CI runners, artifact registry) and are left out; the remaining
sections keep their numbers so cross-references ("section 13") still hold.

## 2. Repository layout

One monorepo. The Rust code lives in a Cargo workspace, and the Python package depends on its bindings.

```
repo/
├── CLAUDE.md
├── Cargo.toml                 # [workspace]
├── crates/
│   ├── foo-core/              # pure Rust, NO pyo3 dependency
│   │   ├── src/lib.rs
│   │   └── tests/
│   ├── foo-py/                # thin PyO3 binding layer over foo-core
│   │   ├── src/lib.rs
│   │   └── Cargo.toml
│   └── foo-service/           # optional later: axum/tonic server over foo-core
├── python/
│   └── foo/
│       ├── __init__.py        # re-exports from foo._core
│       ├── _core.pyi          # THE INTERFACE CONTRACT
│       └── py.typed
├── tests/
│   ├── unit/                  # pytest, fast, no network
│   └── integration/           # pytest, slower, may touch services/data
├── benches/                   # criterion benchmarks
├── pyproject.toml
└── docs/
    └── RUST_PYTHON_PRACTICES.md
```

### Split the core from the bindings

- `*-core` crates contain all logic and have no dependency on `pyo3`. You can test them with `cargo test` alone, and a future network service can reuse them.
- `*-py` crates contain only conversion code: Python types in, call core, Python types out. The bindings layer has no business logic.

---

## 3. Build configuration

### pyproject.toml

```toml
[build-system]
requires = ["maturin>=1.7,<2"]
build-backend = "maturin"

[project]
name = "foo"
requires-python = ">=3.10"

[tool.maturin]
manifest-path = "crates/foo-py/Cargo.toml"
module-name = "foo._core"
python-source = "python"
features = ["pyo3/extension-module"]
```

### crates/foo-py/Cargo.toml

```toml
[lib]
name = "_core"
crate-type = ["cdylib"]

[dependencies]
foo-core = { path = "../foo-core" }
pyo3 = { version = "*", features = ["abi3-py310"] }   # pin the actual current version
numpy = "*"                                          # only if passing arrays
```

- Build `abi3` wheels so one wheel per platform covers every Python version from 3.10 up. Drop `abi3` only if a measured hot path needs a non-limited API, or if you target free-threaded Python (3.13t / 3.14t), which doesn't support abi3.
- Pin exact versions of `pyo3` and `numpy` in the workspace and upgrade them together. Their versions must stay compatible.

### Commands

| Task | Command |
|---|---|
| Fast compile check | `cargo check --workspace` |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| Format | `cargo fmt --all` / `ruff format` |
| Rust tests | `cargo nextest run -p <crate>` |
| Build + install into venv | `maturin develop --release` (or `uv run maturin develop`) |
| Python tests | `uv run pytest tests/unit -x -q` |
| Type check | `uv run pyright python/` (or mypy) |
| Release wheel | `maturin build --release` |
| Linux wheel from a Mac | `maturin build --release --target x86_64-unknown-linux-gnu --zig` |

---

## 4. Interface design rules

These rules matter more than anything else in this document.

1. **The `.pyi` stub is the contract.** Write or update `python/foo/_core.pyi` *before* you implement or change a Rust function. Every exported function and class must have full type hints and a docstring. Generate stubs with `pyo3-stub-gen` if the project adopts it, but review them by hand every time.
2. **Keep the boundary coarse.** Expose batch operations (`score_batch(docs: list[str]) -> np.ndarray`) and avoid per-item functions that Python would call in a loop. Each crossing between Python and Rust adds overhead.
3. **Avoid copying data.** Pass numeric data as NumPy arrays (`numpy` crate, `PyReadonlyArray1` etc.) or Arrow buffers (`pyo3-arrow`). Don't convert large arrays to `Vec` and back unless you have measured that the cost doesn't matter.
4. **Release the GIL** for any Rust computation longer than roughly a millisecond: `py.detach(|| ...)` (named `allow_threads` in PyO3 versions before 0.26). Inside that closure, use Rayon for parallelism.
5. **Keep Python objects out of the core.** Convert at the binding layer and pass plain Rust types (`&str`, `&[f32]`, structs) into `*-core`.
6. **Errors:**
   - In `*-core`, define error enums with `thiserror`. Core code must not panic on bad input. Return `Result`.
   - In `*-py`, map each core error variant to a specific Python exception class declared with `pyo3::create_exception!`, and declare those classes in the `.pyi` file.
   - PyO3 turns any panic that reaches Python into a `PanicException`. Treat a panic as a bug.
7. **Use the PyO3 Bound API** (`Bound<'py, T>`). Don't use deprecated GIL-ref patterns from older PyO3 examples.
8. **Make classes immutable by default.** Use `#[pyclass(frozen)]` unless the class needs mutation. Frozen classes are simpler to reason about across threads.
9. **Version the interface.** Any breaking change to `_core.pyi` requires a minor version bump before 1.0 and a major bump after. Record it in `CHANGELOG.md`.

### Example shape

```rust
// crates/foo-py/src/lib.rs
use pyo3::prelude::*;
use numpy::{PyArray1, PyReadonlyArray1, IntoPyArray};

pyo3::create_exception!(_core, FooError, pyo3::exceptions::PyException);

#[pyfunction]
fn score_batch<'py>(
    py: Python<'py>,
    docs: Vec<String>,
    weights: PyReadonlyArray1<'py, f32>,
) -> PyResult<Bound<'py, PyArray1<f32>>> {
    let w = weights.as_slice()?.to_vec();
    let out = py
        .detach(|| foo_core::score_batch(&docs, &w))
        .map_err(|e| FooError::new_err(e.to_string()))?;
    Ok(out.into_pyarray(py))
}

#[pymodule]
fn _core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(score_batch, m)?)?;
    m.add("FooError", m.py().get_type::<FooError>())?;
    Ok(())
}
```

```python
# python/foo/_core.pyi
import numpy as np
import numpy.typing as npt

class FooError(Exception): ...

def score_batch(docs: list[str], weights: npt.NDArray[np.float32]) -> npt.NDArray[np.float32]:
    """Score each document against the weight vector. Raises FooError on malformed input."""
```

---

## 5. What belongs in Rust and what stays in Python

Port to Rust when profiling shows a CPU-bound hot path: tokenization, scoring and ranking loops, text normalization, pattern scanning, parsing large files, numeric kernels.

Keep in Python: orchestration, HTTP and database I/O, LLM calls, config, CLIs, notebooks, anything that changes weekly.

Before you write a new crate, check whether a Rust-backed Python library already covers the need: Polars, `tokenizers`, `tantivy-py`, `orjson`, `pydantic`. Profile first (`py-spy`, `scalene`) and port second.

---

## 7. Testing tiers

Testing runs in two tiers so Claude Code sessions don't stall on long test runs.

### Tier 1 - local, blocking, under ~60 seconds

A Claude Code session runs these before every commit, scoped to what it changed. When a Tier 1 step will take longer than a minute (for example, a slow `maturin develop --release`), run it on a build host or in CI:

```bash
cargo fmt --all --check
cargo clippy -p <changed-crate> --all-targets -- -D warnings
cargo nextest run -p <changed-crate>
maturin develop --release           # only if bindings or core changed
uv run pytest tests/unit -x -q -k <area>   # tests touching the changed interface
```

If Tier 1 fails, the session fixes it before committing. Never commit with Tier 1 failing.

### Tier 2 - remote, non-blocking (CI)

Every push triggers this in CI:

- the full `cargo nextest run --workspace`
- the full `pytest tests/unit tests/integration`
- wheel builds for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin`
- benchmarks on a dedicated runner for tagged releases or labeled branches

After pushing, the Claude Code session moves on to its next task. At the start of each new task it checks the CI status of its previous push (`gh run list` or your CI's API). If the previous push is red, it fixes that before starting new work.

### Test rules

- Every exported Python function has at least one pytest that exercises it through the real compiled module.
- Every `*-core` public function has Rust unit tests, including error paths.
- Use property tests (`proptest` in Rust, `hypothesis` in Python) for parsers and scoring functions.
- Unit tests make no network calls. Anything that needs a service or a large dataset goes in `tests/integration` with `@pytest.mark.integration`.

---

## 9. Version control and commits

Git is required. Claude Code sessions depend on it for worktrees, for reviewing their own changes, and for reverting a bad edit.

- Commit after each completed task when Tier 1 passes. Small commits are cheap and serve as restore points.
- Commit message format: `<type>(<scope>): <summary>` - for example `feat(foo-core): add batched BM25 scoring`. Types: feat, fix, refactor, test, perf, docs, chore.
- Push to `origin` after every commit or at least every few commits.
- Parallel sessions each work in their own git worktree on their own branch (`git worktree add ../repo-<task> -b <task>`). Each session touches only its assigned crate or Python module. Interface changes to a shared `.pyi` go in a separate, dedicated commit.
- Merge to `main` only through a green Tier 2 run.
- Never commit secrets, `.env` files, model weights, or datasets. Large artifacts go to an artifact registry or object storage.

### Backups

- If the git server is self-hosted, mirror it off-site on every push or nightly and back up its data directory (for example with `restic` to object storage).

---

## 11. Build speed

- Share a compile cache: set `RUSTC_WRAPPER=sccache` on every machine, with an S3-compatible backend (`SCCACHE_BUCKET`, `SCCACHE_ENDPOINT`). In CI, set `CARGO_INCREMENTAL=0`, since sccache doesn't cache incremental builds.
- Use `cargo check` during iteration. Save `--release` builds for benchmarks, wheel builds, and Python tests that measure performance.
- Use `cargo nextest` in place of `cargo test`.
- Keep `*-core` crates small and focused. Small crates compile in parallel and recompile less.

---

## 12. Checklist for each Claude Code task

1. Read `CLAUDE.md` and this file.
2. Check the CI status of the previous push. Fix it first if it's red.
3. If the task changes an interface, update `_core.pyi` and write failing pytest cases first.
4. Implement in `*-core`, then expose through `*-py`.
5. Run Tier 1 checks for the changed area. Run anything heavy on a build host.
6. Commit with a conventional message and push.
7. Report: what changed, which interface (if any) changed, and the Tier 1 results.

---

## 13. Effort tags for Rust work (2026-11-27)

### Writing specs and plans

- Tag every Rust sub-spec `effort: low` or `effort: medium` with a one-line reason, for example
  "low: serde structs from the schema in section 2" or "medium: async state shared across
  tasks". The reason makes a wrong tag easy to spot.
- **Low:** follows a pattern already in the codebase, no lifetimes or async, stays inside one
  file.
- **Medium:** defines a new trait or generic, involves async or concurrency, uses `unsafe`, or
  touches more than one module.
- Order medium specs first. They lock the interfaces: type definitions, trait signatures and
  module boundaries. Low specs then implement against those fixed signatures and must not invent
  design.
- Low specs carry tight acceptance criteria: exact function signatures, the files each one
  touches, and "must pass `cargo check` and `cargo test <name>`".
  A precise spec matters more at low effort than at medium.

### Contracts

Every function a spec adds or changes in its public surface carries a contract next to its
signature. The reviewer reads the contract; tests and proofs are derived from it.

```text
fn replace(xs: &mut [u8], i: usize, x: u8) -> u8
  requires: i < xs.len()
  ensures:  result == old(xs[i]); xs[i] == x; every other slot unchanged
  effects:  none
  panics:   never
```

- `effects` lists the classes the function may reach: `fs`, `net`, `process`, `env`, `stdio`,
  `time`, `thread`, `panic`, or `none`. After the task, `ecc-graph effects <fn>` must report no
  class outside that list.
- `ensures` lines are the acceptance tests: one test or property each. Where a bug is
  expensive, rust-patterns "Contracts and Proofs" picks proptest, Kani or Miri.
- Keep a contract to a few lines; one that needs a paragraph means the function does too much.

### Running the tasks

- Pass the tag as the Agent `effort` parameter for that task's `implementer`. This replaces the
  agent's default high effort for all Rust work. Untagged Rust work runs at medium.
- Every Rust task runs a compile loop: `cargo check -p <crate>` and
  `cargo clippy -p <crate> --all-targets -- -D warnings` after each change, with the errors fed
  straight back. Without that loop, use medium.
- Escalation: if a low task fails `cargo check` twice in a row, it stops patching its own errors
  and reports; the main session reruns that task at medium.
- A low task runs its acceptance `cargo test <name>` itself before its checkpoint commit. This
  overrides "no tests during a task" and section 11's nextest rule for that one command.

### Ad-hoc code generation (no spec)

- Low: boilerplate (serde structs, clap args, `thiserror` enums); small tightly specified edits
  (rename, add a field, wire up a function); tests that copy an existing pattern; fixing one
  compiler error that was pasted in.
- Medium or higher: new modules, trait or generic design, async/tokio, shared state,
  `Arc<Mutex<..>>`, lifetimes, `unsafe`, FFI, performance-sensitive code, refactors across
  several files.
