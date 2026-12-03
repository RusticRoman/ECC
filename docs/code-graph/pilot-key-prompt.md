You are implementing Task 0 of the code-graph plan: the hand-written answer key for a 5-question pilot that will later score a code-graph tool against grep on the workboard repo. No tool exists yet; you work with grep and reading only.

Read your task brief first: /Users/romankagan/source/products/ECC-wt/code-graph/.superpowers/sdd/2026-12-03-code-graph/task-0-brief.md
It is your requirements, with the exact values to use verbatim. The five questions and the Required/Allowed class rules are in the spec, section "Pilot and acceptance": /Users/romankagan/source/products/ECC-wt/code-graph/docs/superpowers/specs/2026-12-02-code-graph-design.md (read that section only).

Where to work:
- Write files and commit in the ECC worktree /Users/romankagan/source/products/ECC-wt/code-graph-key (branch code-graph-key). Files go under docs/code-graph/.
- Read workboard code only in /Users/romankagan/source/products/workboard-pilot (detached at 14e3d61d). Do not modify it. All paths in the key are relative to that repo root, lines 1-based.

Decisions already made:
- Step 1's "brief" to copy into docs/code-graph/pilot-key-prompt.md is this whole dispatch message followed by the task-0-brief.md text, verbatim.
- class "exclude" = sites a correct tool must NOT report (the other session_items for Q3 and Q5; combine for Q4). Required and Allowed follow the spec rules exactly.
- Q2 is the large one: read every agg::on() branch in wb-views and decide, per function called on the old path, whether all of its callers sit on old-path code (then it is Required, at its definition line). Also include source(), the Source enum and agg::on itself as Required with reason "deleted directly". Record your reachability reasoning per function in the reason field, one line.
- Q5 depth 3: callers of callers of callers; mark test functions with "test:" at the start of reason.
- Be thorough rather than fast: a missed Required site makes the pilot wrong in the tool's favor or against it, and the key can never be edited after commit.

Rules:
- Commit once when done on code-graph-key: "docs: code-graph pilot answer key (workboard 14e3d61d)". No Claude attribution, never push, do not touch any other branch.
- No em or en dashes anywhere. No code comments.
- Write long output to files, not to your reply. Results never go in /tmp.
- Do not dispatch subagents. Do not start any other task. End your turn once.

Write your full report to /Users/romankagan/source/products/ECC-wt/code-graph/.superpowers/sdd/2026-12-03-code-graph/task-0-report.md (per question: counts by class, the hardest calls you made and why, anything you were unsure of). Then reply in under 15 lines: Status (DONE | DONE_WITH_CONCERNS | BLOCKED | NEEDS_CONTEXT), commit hash and subject, per-question counts by class, concerns, report path.

---

### Task 0: Answer key (not Rust; separate agent; before any code)

Spec Work breakdown item 5. Branch `code-graph-key`. Agent: `implementer`, inherited model, default effort.

**Files:**
- Create: `docs/code-graph/pilot-key-prompt.md` (the exact brief this agent got, copied first)
- Create: `docs/code-graph/pilot-key.schema.json`
- Create: `docs/code-graph/pilot-key.json`

**Interfaces:**
- Produces: `pilot-key.json`, an array of `{ "question": "Q1".."Q5", "path": "<workboard-relative>", "line": <u32>, "class": "required"|"allowed"|"exclude", "reason": "<one line>" }`. `exclude` marks sites a correct tool must not report (the other `session_items` for Q3 and Q5, `combine` for Q4). Task 5 scores against it.

- [ ] **Step 1:** Copy the brief into `pilot-key-prompt.md`; write the JSON Schema for the record above (`additionalProperties: false`, all five fields required).
- [ ] **Step 2:** For each question in the spec's Questions list, work in `~/source/products/workboard-pilot` (14e3d61d) with grep and reading only. Apply the spec's class rules: Required = direct calls, calls through a trait bound or `dyn` to the asked-about trait method, struct literals and paths the change breaks; Allowed = may dispatch but not certain; Q2 Required = each function whose every caller lies on the old read path, at its definition line; Q3 and Q5 list the other `session_items` sites as `exclude`; Q4 lists `combine` sites as `exclude`; Q5 goes to depth 3 and names test functions in `reason`.
- [ ] **Step 3:** Validate: `uv run --with jsonschema python3 -c "import json,jsonschema;jsonschema.validate(json.load(open('docs/code-graph/pilot-key.json')),json.load(open('docs/code-graph/pilot-key.schema.json')))"` prints nothing, and every question has at least one `required` row.
- [ ] **Step 4:** Commit on `code-graph-key`: `docs: code-graph pilot answer key (workboard 14e3d61d)`. Report the hash and per-question counts by class.

Main session after Task 0: add `key commit <hash>` to `docs/code-graph/NOTES.md` on `code-graph`. The key is never edited after this commit; later mistakes go to `docs/code-graph/pilot-key-errata.json` (same record plus `"fix": "drop"|"add"|"reclass:<class>"`).

---

