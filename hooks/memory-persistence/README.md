# Memory Persistence Hooks

These lifecycle hook definitions document ECC's memory persistence contract for Claude Code plugin and manual installs.

Every hook runs through `bin/ecc-hook <id>`. The session hooks are native Rust in `crates/ecc-hook/src/hooks/`:

- `session:start` (`session_start.rs`) loads bounded prior context, detects project state, and prepares session metadata.
- `pre:compact` (`pre_compact.rs`) captures state before context compaction.
- `stop:session-end` (`session_end.rs`) persists session-end summaries when transcript metadata is available.

The observation hooks are native too. PostToolUse observers run as sub-hooks of the consolidated dispatchers (`post:dispatcher:sync` and `post:dispatcher:async`):

- `pre:observe:continuous-learning` and `post:observe:continuous-learning` (`observe_runner.rs`) record tool-use observations for continuous learning.
- `post:session-activity-tracker` (`session_activity_tracker.rs`) records tool usage and file activity for ECC2 status and observability.

The installed hook graph is still `hooks/hooks.json`. This directory is the stable, human-readable lifecycle definition surface referenced by the harness audit and longform docs.

## Lifecycle Contract

| Event | Hook | Purpose | Blocking |
|---|---|---|---|
| `SessionStart` | `session:start` | Load bounded prior context and project metadata | no |
| `PreCompact` | `pre:compact` | Save state before compaction | no |
| `PreToolUse` | `pre:observe:continuous-learning` | Capture tool intent for learning signals | no |
| `PostToolUse` | `post:observe:continuous-learning` | Capture tool result for learning signals | no |
| `PostToolUse` | `post:session-activity-tracker` | Record tool and file activity for ECC2 metrics | no |
| `Stop` | `stop:session-end` | Persist the session-end summary | no |
| `Stop` | `stop:format-typecheck` | Batch quality gate after edits | yes on hook failure |
| `Stop` | `stop:check-console-log` | Audit modified files for debug logging | warn/error by hook output |

## Operator Expectations

- Keep persistence local by default.
- Avoid sending transcripts or tool traces to hosted services unless a user explicitly enables an integration.
- Bound context loaded at session start with `ECC_SESSION_START_MAX_CHARS`.
- Allow opt-out with `ECC_SESSION_START_CONTEXT=off`.
- Keep lifecycle hooks profile-gated through `ECC_HOOK_PROFILE` and `ECC_DISABLED_HOOKS`.

## Related Files

- `hooks/hooks.json`
- `hooks/README.md`
- `bin/ecc-hook`
- `crates/ecc-hook/src/hooks/session_start.rs`
- `crates/ecc-hook/src/hooks/pre_compact.rs`
- `crates/ecc-hook/src/hooks/session_end.rs`
- `crates/ecc-hook/src/hooks/observe_runner.rs`
- `crates/ecc-hook/src/hooks/session_activity_tracker.rs`
- `crates/ecc-hook/src/hooks/posttooluse_dispatcher.rs`
- `docs/architecture/observability-readiness.md`
