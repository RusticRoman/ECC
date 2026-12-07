# Global Claude Code config examples

Two files that live in `~/.claude/` rather than in a project, so every repo and every Claude
Code session picks them up.

| File | Install to | What it does |
|------|-----------|--------------|
| `RUST_PYTHON_PRACTICES.md` | `~/.claude/ref/` (or a repo's `docs/`) | Rust core + Python plumbing practices: layout, PyO3 interface rules, test tiers, commits, build speed, effort tags and function contracts for Rust specs (section 13) |
| `skills/auditing-specs/` | `~/.claude/skills/` | `/auditing-specs`: checks drafted specs for definition of done, measurements, error paths, contradictions and Rust contracts, with fresh-eyes adversarial reviewers |

```bash
mkdir -p ~/.claude/ref ~/.claude/skills
cp examples/claude-global/RUST_PYTHON_PRACTICES.md ~/.claude/ref/
cp -r examples/claude-global/skills/auditing-specs ~/.claude/skills/
```

Then point your global `~/.claude/CLAUDE.md` at the practices file:

```markdown
## Rust + Python repos

Read `~/.claude/ref/RUST_PYTHON_PRACTICES.md` before writing code.
```

The practices file is a sanitized copy: the sections on one team's build hosts, CI runners and
artifact registry are left out, and the remaining sections keep their numbers. The contracts in
section 13 pair with `ecc-graph effects` (skill `code-graph`) and the "Contracts and Proofs"
section of `rust-patterns`.
