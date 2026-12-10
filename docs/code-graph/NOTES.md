# Code graph notes

Pilot answer key: commit 2169c62a on branch code-graph-key (docs/code-graph/pilot-key.json, 226 rows, workboard 14e3d61d). Locked 2026-12-03; never edited after this point. Mistakes found later go in an errata list here and are scored both ways.

`pilot-key-prompt.md` is the brief as sent, with two edits made after the pilot: the home directory in its paths is written as `~`, and a trailing blank line was dropped (the personal-path check and markdownlint). Nothing else changed. `pilot-runner.md` got the same path edit.

Gain calibration: refresh it after any change to the `code-graph` skill or to a query's output. `gain-calibration.md` holds the method. `ecc-graph gain` reads two ledgers, both mode 0600 and rotated to `<file>.1` at 10 MiB: `~/.claude/ecc/gain.jsonl` (graph, miss and catch events) and `~/.claude/ecc/gain-hooks.jsonl` (one line per hook run). `ECC_GAIN_LEDGER` moves `gain.jsonl`, and `gain-hooks.jsonl` sits next to it; `ECC_GAIN=0` stops writes.
