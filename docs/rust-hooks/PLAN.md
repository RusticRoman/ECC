# Rust hook layer - phase 1 plan

Branch: `rust-hooks`. Hard fork from upstream ECC. Python (`src/llm`, skill helpers), Markdown
content and the OpenCode TS shim stay as they are.

## Target (IKR)

- End state: every entry in `hooks/hooks.json` runs `bin/ecc-hook <hook-id> ...`, a Rust binary.
  No hook runs Node. `scripts/hooks/*.js` and the `scripts/lib` modules used only by hooks are gone.
- Constraints: same observable behavior as the JS hooks (stdout, stderr, exit code, files written,
  env gating via `ECC_HOOKS_ENABLED`, `ECC_HOOK_PROFILE`, `ECC_DISABLED_HOOKS`, `ecc/setup.json`).
  Blocking hooks stay under 200 ms. No new outbound network traffic. macOS and Linux; Windows
  native is dropped (WSL works as Linux).
- Acceptance:
  1. `tools/gates/rust-hooks-score.sh` reports `node_routed=0`, `js_sub_hooks=0` and `js_hook_lines=0`.
  2. `cargo nextest run -p ecc-hook` green; the Rust tests carry the assertions of the JS tests
     they replace.
  3. `node tests/run-all.js` green for the suites that remain (CLI, install, docs).
  4. A real Claude Code session with the plugin runs every hook event without errors in
     `~/.claude/debug`.
- Where it falls short: prebuilt release binaries are out of scope for phase 1. The launcher
  falls back to Node while `target/release/ecc-hook` is missing; after the last task it prints a
  one-line build hint instead.

## Design

- Cargo workspace at repo root: members `ecc2` and `crates/ecc-hook`. `ecc-hook` is a small
  binary crate with no TUI dependencies (startup time matters): `serde`, `serde_json`,
  `anyhow`, `thiserror`, `regex`, `once_cell` or std `LazyLock`, `dirs`. No async runtime.
- `bin/ecc-hook` is a POSIX `sh` launcher: exec `$ROOT/target/release/ecc-hook "$@"` when it
  exists, else exec `node "$ROOT/scripts/hooks/legacy-route.js" "$@"` which maps the hook id to the
  old JS entry point and arguments.
- `crates/ecc-hook/src/registry.rs` holds one table of every hook id. Each row is
  `Route::Native(fn)` or `Route::Node("scripts/hooks/<file>.js")` plus its profiles, timeout and
  fail-closed flag. Porting a hook means changing its row to `Native` and deleting the JS.
  The score script greps this file, so keep exactly one `Route::Node(` per unported id.
- Shared runtime modules (task 1): `input` (bounded stdin, `ECC_HOOK_INPUT_MAX_BYTES`,
  `ECC_HOOK_INPUT_TRUNCATED_UPSTREAM`), `flags` (port of `scripts/lib/hook-flags.js`), `root`
  (plugin root and agent data home), `output` (passthrough suppression from
  `plugin-hook-bootstrap.js`, PreToolUse `additionalContext` from `pretooluse-visible-output.js`),
  `watchdog` (timeout), `node_fallback` (spawn the JS entry with the same argv and stdin).

## Tasks

Medium tasks first; they fix the interfaces the later tasks build on. Each task: one
implementer agent, one checkpoint commit on `rust-hooks`, a gate script written before code.

| #  | Task | Hook ids / JS removed | effort |
|----|------|-----------------------|--------|
| 1  | Foundation: workspace, crate, runtime modules, registry with every id on `Node`, launcher, `legacy-route.js`, `hooks.json` rewrite, tests that assert the hooks.json command shape updated | none removed | medium: new crate, module boundaries, process spawning |
| 2  | Session lifecycle | `session-start-bootstrap`, `session-start`, `session-end`, `session-end-marker`, `pre-compact`, `evaluate-session`, `cost-tracker`, `desktop-notify` | medium: several modules, file state |
| 3  | Small PreToolUse / prompt hooks | `doc-file-warning`, `suggest-compact`, `config-protection`, `governance-capture`, `observe-runner`, `skill-run-tracker`, `context-gate`, `plan-canvas-sessions`, `plan-canvas-pending`, `check-console-log` | medium: ten hooks, shared state files |
| 4  | MCP health | `mcp-health-check` (pre and post) | medium: process probing, state cache |
| 5  | Hookify runtime | `hookify-runtime` (pre, prompt, stop), `hookify-frontmatter` | medium: rule engine |
| 6  | PostToolUse dispatcher | `posttooluse-dispatcher` and its sub-hooks | medium: dispatcher plus formatter and typecheck spawning |
| 7  | Pre-bash dispatcher | `pre-bash-dispatcher`, `bash-hook-dispatcher`, `block-no-verify`, `pre-bash-commit-quality`, `pre-bash-dev-server-block`, shell split / scan / substitution libs | medium: shell parsing |
| 8  | Stop format + typecheck | `stop-format-typecheck` | medium: spawns formatters with a time budget |
| 9  | GateGuard part 1 | `gateguard-*` libs: lexer, search filters and evidence, target class, change profile, file context, readonly shell, heredoc, state, turn scan | medium: largest module set |
| 10 | GateGuard part 2 | `gateguard-fact-force` (bash, powershell, edit-write), `powershell-destructive-command` | medium: depends on 9 |
| 11 | Cleanup | delete `legacy-route.js`, `run-with-flags.js`, `plugin-hook-bootstrap.js`, hook-only libs; launcher prints build hint; docs, README, CLAUDE.md | low: deletions and docs |

`done =` for tasks 2-10: every listed id is `Route::Native`, the listed JS files and their JS
tests are deleted, the JS test assertions for those ids exist as Rust tests in
`crates/ecc-hook/tests/`, `cargo clippy -p ecc-hook --all-targets -- -D warnings` clean.

Task 2 progress: all seven ids are native, and their JS entry files and the session-only libs
(`instinct-relevance`, `observer-sessions`, `llm-summary`, `project-detect`) are deleted.
`.cursor/hooks/*.js`, `.pi/extensions/index.ts`, `hooks/codex-hooks.json`,
`hooks/qoder-hooks.json` and `hooks/memory-persistence/hooks.json` run them as
`sh <root>/bin/ecc-hook <id>`. Node tests that run a native id need `target/release/ecc-hook` (the
`bin/ecc-hook` Node fallback prints `unknown hook id` for it).

Task 3a progress: `pre:write:doc-file-warning`, `pre:edit-write:suggest-compact`,
`pre:config-protection`, `pre:governance-capture` and `stop:check-console-log` are native. Their JS
entries stay for Antigravity, Cursor, OpenCode, `harness-audit.js`, `pre-write-doc-warn.js` and
`post:governance-capture` (task 6). PowerShell classification in governance-capture calls
`gateguard-fact-force.js` through `node -e` until task 10 ports it.

Task 4 progress: `pre:mcp-health-check` and `post:mcp-health-check` are native
(`hooks/mcp_health_check.rs`, `hooks/mcp_probe.rs`); `scripts/hooks/mcp-health-check.js` and its
JS test are deleted, no other harness ran the file. The HTTP probe uses `ureq` with proxies and
redirects off. Event selection still reads `CLAUDE_HOOK_EVENT_NAME`, which `hooks.json` does not
set, so the post id runs the PreToolUse path as the JS did.

Task 8 progress: `stop:format-typecheck` is native (`hooks/stop_format_typecheck.rs`); the edit
accumulator path and JS/TS extension regex moved to `common/edit_accumulator` and `post_edit` uses
them. tsc still runs as `npx --no-install tsc`. `scripts/hooks/stop-format-typecheck.js` stays for
`.cursor/hooks/stop.js` and `scripts/hooks/antigravity-hook-bridge.js`; its JS suite and the Stop
cases in `module-extension-*` and `workspace-formatter` tests moved to
`crates/ecc-hook/tests/stop_format_typecheck.rs`. The Windows `.cmd` unsafe-path guard is not ported.

Task 7 progress: `pre:bash:dispatcher` is native (`hooks/pre_bash.rs`, with `block_no_verify`,
`pre_bash_commit_quality`, `dev_command`, `common/shell.rs` and `common/shell_scan.rs`).
`scripts/hooks/pre-bash-dispatcher.js` and the JS tests of the ported code are deleted. The
dispatcher still runs `pre:bash:gateguard-fact-force` through `node -e` until task 10.
`bash-hook-dispatcher.js` stays for the post-Bash dispatcher, `plugin-hook-bootstrap.js` and
Antigravity, so its pre sub-hooks and libs stay too; `block-no-verify.js` and
`pre-bash-dev-server-block.js` are also run by Cursor, and `shell-substitution.js` by GateGuard.
Truncated input now gets the shared `BLOCKED: Hook input exceeded N bytes` message instead of the
JS dispatcher's own wording.

Task 5 progress: `pre:hookify-runtime`, `prompt:hookify-runtime` and `stop:hookify-runtime` are
native (`hooks/hookify.rs`, `hooks/hookify/frontmatter.rs`, `common/js_regex.rs`,
`common/locale.rs`). Rules may use lookaround and backreferences, so `common/js_regex` uses
`regex` and switches to `fancy-regex` with a backtrack limit for those. `hookify-runtime.js` and
`hookify-frontmatter.js` stay for `post:hookify-runtime` in `posttooluse-dispatcher.js` (task 6),
`hookify-file-race.test.js` and `install-apply.test.js`. Known gaps against the JS: the linear
`regex` engine never times out, so JS ReDoS timeouts become plain matches or misses; astral
characters are one code point; case-insensitive backreferences differ; `localeCompare` is
approximated; input JSON with lone surrogates or nesting past 128 levels fails to parse.

## Score

`tools/gates/rust-hooks-score.sh` prints `node_routed`, `native_routed`, `js_sub_hooks` (dispatcher sub-hooks still on `Runner::Js`), `js_hook_lines`. It reads
the repo only and runs no tests.

## Follow-up from parallel ports

- 2d (medium, done): duplicated helpers merged into `crates/ecc-hook/src/common/`: `fs`
  (ensure_dir, read_file, realpath_or, node_tmpdir), `git` (git, repo_identity, project_name),
  `js` (Json, JsError, js_trim, is_js_space, sha256_hex, utf16_*, js_parse_int,
  string_to_number), `project` (homunculus_dir, resolve_project_context, alias_contexts),
  `session` (sanitize_session_id, hook_session_id), `time` (date_parse, now_ms, mtime_ms,
  iso_now). `hooks/observer.rs` and `hooks/js_json.rs` are gone. Later briefs must reuse these
  modules instead of adding hook-local copies.
- 2e (medium): retarget Cursor, Codex, Qoder, Pi, memory-persistence, OpenCode, config-health
  and harness-audit references to `bin/ecc-hook`, then delete the kept JS entry files. Done; OpenCode
  and config-health never ran the entry files.
- 3c (medium, done): 3a/3b duplicates merged. `common/transcript` (was `transcript_context`)
  is the one transcript reader and window resolver; `common/context_gate` owns gate mode and pct
  resolution; `js::positive_safe_int` and `js::is_safe_integer` replace hook-local copies; tests
  share one `tests/support/mod.rs` (`run_hook(id, stdin, cwd, home, env) -> Run`, `TempDir`,
  `temp_dir`).
- 6b (medium, after 5 and 7 merge): port the PostToolUse sub-hooks still on `Runner::Js`
  (session-activity-tracker, ecc-metrics-bridge, ecc-context-monitor, post-bash-command-log)
  and switch `post:hookify-runtime` to the task 5 port; delete `common/js_hooks.rs` once unused.

## Task 11a progress

Every harness now calls `sh <root>/bin/ecc-hook <id>`: Cursor (`.cursor/hooks`), the Antigravity
bridge, `hooks/memory-persistence`, OpenCode skill telemetry (`post:skill:track`), the dashboard
(`bin/ecc-hook --list` JSON), observability-readiness, harness-audit, the statusline example and
the strategic-compact, quality-gate, gateguard and command-logging docs. New native ids:
`pre:bash:block-no-verify`, `pre:bash:dev-server-block`, `post:edit:accumulator`,
`post:edit:console-warn`, `post:edit:design-quality-check`, `post:edit:format` and `--list`
(`hooks/harness_ids.rs`, `hooks/hook_list.rs`). 32 hook scripts, `scripts/hooks/lib/shell-scan.js`,
five hook-only libs (`context-gate-state`, `session-cost-snapshot`, `hook-session`,
`resolve-formatter`, `dev-command`) and their JS tests are deleted. Gate:
`tools/gates/t11a-retarget.sh`. The per-task gates t3a to t8 still name deleted JS for parity
runs and no longer apply.

## Task 11b progress

The Node plumbing is gone. `Route` has only `Native`, `node_fallback.rs` and `RUN_WITH_FLAGS` are
deleted, and `SubHook.script` is dropped. The lifecycle root check accepts a root that holds
`bin/ecc-hook` (test `lifecycle_runs_from_a_root_with_only_the_launcher`). Installs do not ship
`target/`, so `bin/ecc-hook` without a built binary prints
`[ecc-hook] native binary missing; run: cargo build --release -p ecc-hook` to stderr and exits 0
(fail open). Codex runs `exec sh "$PLUGIN_ROOT/bin/ecc-hook" session:start`.

Deleted: `legacy-route.js`, `run-with-flags.js`, `run-with-flags-shell.sh`,
`check-hook-enabled.js`, `plugin-hook-bootstrap.js`, `lifecycle-hook-bootstrap.js`,
`hook-input-limits.js`, `hook-watchdog.js`, `pretooluse-visible-output.js`,
`context-prompt-suggestions.js`, `gateguard-fact-force.js`, `gateguard-heredoc.js`, the
`scripts/lib/gateguard-*` libs except `gateguard-metrics.js`, `docker/gateguard-effectiveness/arm-patch.js`
and their tests. The GateGuard dev scripts and docker arms now run the native binary, so only the
`off` and `gate` arms remain.

Moved to `scripts/tools` (not hooks): `ecc-statusline.js`, `insaits-security-wrapper.js`,
`insaits-security-monitor.py`, `cursor-session-env.js`, `antigravity-hook-bridge.js`.
`context-routing-index.js` is deleted (no caller). `hook-input.js` moved to `scripts/lib`. `scripts/hooks` no longer
exists. Gate: `tools/gates/t11b-cleanup.sh`.

## Final run

Run 3 on `rust-hooks` (2026-12-01): workspace nextest 1749 passed, 1 skipped; all 25 gates and
`rust-hooks-score.sh` pass (`node_routed=0 native_routed=35 js_sub_hooks=0 js_hook_lines=0`);
Node suite 8013 of 8014 pass. The one Node failure, `hooks/detect-project-cache.test.js` ("an
explicit parent project still wins after the current directory becomes a nested repository"),
also fails on `main`. Workspace clippy fails only in `ecc2`, with the same errors as `main`.

Final-run fixes: one lifecycle deadline set before the watchdog, a 16 MiB child capture cap, a
silent panic hook, bounded nested
command substitutions, `ECC_PLUGIN_ROOT` as a plugin root fallback, a bounded lock file read,
hookify skips the git tracking check when no rule files exist, shared `is_line_terminator`,
`normalize_for_match`, `split_lines` and `JS_DOT` helpers, and removal of the dead
`scripts/lib/shell-split.js` and `shell-substitution.js`. Gate fix: `t11a` no longer matches
`quality-gate.json` as `quality-gate.js`.

Second simplify pass: a panic exits 2 when the hook fails closed (`Hook::fail_closed`, with the
GateGuard-disabled and `ECC_MCP_HEALTH_FAIL_OPEN` exemptions), including a panic in the
fail-closed pre-bash sub-hooks (block-no-verify, GateGuard) and one outside `catch_unwind`
(`[Hook] ecc-hook panic` on stderr). Heredoc command substitutions are extracted one level deep
and expanded under the shared `expand_bodies` budget. One trimmed plugin-root lookup
(`env_plugin_root`). Hookify lists `.claude` once.

Known differences from the JS hooks:

- The lifecycle watchdog exits 0 on timeout where JS exited 1.
- The truncated pre-bash message text differs.
- A missing `target/release/ecc-hook` fails open in every harness, so blocking guards are off
  until the binary is built (open decision `rust-hooks-ship-binary`).
- Dev-server detection fails open past its expansion budget; the GateGuard destructive scan fails
  closed.
- `scans_many_sibling_executable_containers_within_the_hook_time_budget` takes about 21 s in a
  debug build (0.3 s release) against a 40 s budget, so it can fail under heavy machine load.
