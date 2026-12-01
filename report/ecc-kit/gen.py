import csv
import html
import re

kept = {r["name"]: r for r in csv.DictReader(open("data/kept.tsv"), delimiter="\t")}
cats = list(csv.DictReader(open("data/categories.tsv"), delimiter="\t"))
hooks = list(csv.DictReader(open("data/hooks.tsv"), delimiter="\t"))
n_ids = len(open("data/registry-ids.txt").read().split()) - 1
full = int(re.search(r"Always-on:\s+~([\d,]+)", open("data/details-full.txt").read()).group(1).replace(",", ""))
trim = int(re.search(r"Always-on:\s+~([\d,]+)", open("data/details-trimmed.txt").read()).group(1).replace(",", ""))
full_sk = int(re.search(r"Skills \((\d+)\)", open("data/details-full.txt").read()).group(1))
full_ag = int(re.search(r"Agents \((\d+)\)", open("data/details-full.txt").read()).group(1))
n_sk = sum(1 for r in kept.values() if r["kind"] != "agent")
n_ag = sum(1 for r in kept.values() if r["kind"] == "agent")
n_cmd = sum(1 for r in kept.values() if r["kind"] == "command")

HOOK_TEXT = {
    "pre:bash:dispatcher": "Blocks <code>--no-verify</code>, moves dev servers into tmux, runs GateGuard on the first command",
    "pre:powershell:gateguard-fact-force": "GateGuard for PowerShell (idle on a Mac)",
    "pre:write:doc-file-warning": "Warns when a stray Markdown doc is about to be written",
    "pre:edit-write:suggest-compact": "Counts edits and suggests /compact at a phase boundary",
    "pre:observe:continuous-learning": "Records tool calls locally for continuous-learning",
    "pre:governance-capture": "Logs risky commands such as force push and hard reset",
    "pre:config-protection": "Blocks edits that weaken linter or formatter configs",
    "pre:mcp-health-check": "Skips calls to an MCP server marked unhealthy",
    "pre:edit-write:gateguard-fact-force": "GateGuard: first edit of each file needs stated facts",
    "pre:hookify-runtime": "Applies your hookify rules to tool calls",
    "prompt:hookify-runtime": "Applies your hookify rules to prompts",
    "user-prompt:context-gate": "Near a full context, writes a handoff note to continue from",
    "pre:compact": "Notes the compaction in the session file; may write a summary",
    "session:start": "Loads the last session summary, detects the package manager",
    "session-start:plan-canvas-sessions": "Lists open plan-canvas reviews from a previous run",
    "post:dispatcher:sync": "Post-edit format, console.log warning, quality gate",
    "post:dispatcher:async": "Metrics, context monitor, learning observer (background)",
    "post:mcp-health-check": "Marks an MCP server unhealthy after a failure",
    "post:skill:track": "Records failed skill runs",
    "stop:hookify-runtime": "Applies your hookify stop rules",
    "stop:plan-canvas-pending": "Reminds you of a plan-canvas review still waiting",
    "stop:format-typecheck": "Formats and type-checks files edited this turn",
    "stop:check-console-log": "Flags leftover console.log in edited JS/TS",
    "stop:session-end": "Writes the session summary to ~/.claude/session-data/",
    "stop:evaluate-session": "Scores the session for patterns worth learning",
    "stop:cost-tracker": "Appends the turn's cost to a local costs.jsonl",
    "stop:desktop-notify": "macOS notification when Claude finishes",
    "session:end:marker": "Marks the session as ended",
}

WATCH = [
    ("documentation-lookup", "mid", "THIRD PARTY", "Uses the Context7 MCP server (user scope, @upstash/context7-mcp@4.9.2). Library names and questions go to Context7; keep secrets out of doc questions."),
    ("security-scan", "lo", "NETWORK", "Runs <code>npx ecc-agentshield scan</code>, which downloads a package from npm on first use."),
    ("stop:session-end, pre:compact", "lo", "COST", "Can run <code>claude --model haiku -p</code> on the conversation to write a summary. Same provider, extra usage. Kept on by choice; off with <code>ECC_SKIP_LLM_SUMMARY=1</code>."),
    ("token-budget-advisor", "lo", "CONFLICT", "Asks you to pick an answer depth before answering. Runs against your act-first rule."),
    ("backend-patterns, build-error-resolver", "no", "OFF-STACK", "Written for Node/Express/Next.js and TypeScript builds. Little use for Rust or Python."),
    ("mcp-server-patterns, hexagonal-architecture, error-handling", "mid", "PARTIAL", "Examples are TypeScript, Java or Go. The ideas carry over; the code does not."),
    ("python-reviewer, rust-reviewer", "mid", "EAGER", "Descriptions say MUST BE USED; Claude may start them unasked on every Python or Rust change."),
    ("architect, security-reviewer, database-reviewer, performance-optimizer", "mid", "EAGER", "Descriptions say Use PROACTIVELY; same effect, more tokens per task."),
    ("build-error-resolver, mle-reviewer, search-first, gateguard", "no", "STALE REFS", "Mention removed agents (tdd-guide, planner, code-reviewer, e2e-runner). Harmless text."),
]


def e(s):
    return html.escape(s, quote=False)


def kind_pill(k):
    cls = {"skill": "mid", "command": "hi", "agent": "out"}[k]
    return f'<span class="pill {cls}">{k.upper()}</span>'


def page(label, title, body):
    return f'<section class="page">\n<div class="label">{label}</div>\n<h2>{title}</h2>\n<div class="bar"></div>\n{body}\n</section>\n'


def cat_table(cat, ex):
    rows = [c for c in cats if c["category"] == cat]
    order = {"command": 0, "skill": 1, "agent": 2}
    rows.sort(key=lambda c: order[kept[c["name"]]["kind"]])
    out = [f'<div class="exhibit"><div class="ex">EXHIBIT {ex}</div><div class="et">{cat}: what to use and when</div>',
           '<table class="tight"><tr><th>Name</th><th>Type</th><th>Use it for</th><th class="r">Always-on</th><th class="r">Per use</th></tr>']
    for c in rows:
        r = kept[c["name"]]
        name = ("/" if r["kind"] == "command" else "") + c["name"]
        out.append(f'<tr><td><code>{name}</code></td><td>{kind_pill(r["kind"])}</td><td>{e(c["use"])}</td>'
                   f'<td class="r">{e(r["always_on"]) or "-"}</td><td class="r">{e(r["on_invoke"]) or "-"}</td></tr>')
    out.append('</table><div class="source">Source: data/kept.tsv (descriptions and token estimates from <code>claude plugin details ecc@ecc</code>), data/categories.tsv.</div></div>')
    return "\n".join(out)


P = []
P.append(f'''<section class="page cover">
  <div class="shape1"></div><div class="shape2"></div>
  <div class="body">
    <div class="kicker">ECC PLUGIN | FIELD GUIDE</div>
    <h1>The trimmed ECC kit: what runs, what to call, what to watch</h1>
    <div class="intro">ECC was cut from {full_sk} skills and commands and {full_ag} agents to the {n_sk + n_ag} items that fit Rust, Python, GKE, LLM and healthcare work. This guide lists each one with when to use it, what the hooks do on their own, and the items that need care.</div>
  </div>
  <div class="foot"><div>Scope: local install on mac1 from ~/.local/share/ecc-plugin (rust-hooks bda03819).</div><div>2026-12-01 | Personal</div></div>
</section>''')

P.append(page("Executive summary", f"Each session now starts {full - trim:,} tokens lighter, and every remaining item fits your stack or controls the hooks", f'''
<div class="kpis">
  <div class="kpi"><div class="n">{trim:,}</div><div class="c">always-on tokens per session, down from {full:,}</div></div>
  <div class="kpi"><div class="n">{n_sk}</div><div class="c">skills and commands, down from {full_sk}</div></div>
  <div class="kpi"><div class="n">{n_ag}</div><div class="c">agents, down from {full_ag}</div></div>
  <div class="kpi"><div class="n">{n_ids}</div><div class="c">hooks in the Rust binary, all kept</div></div>
</div>
<div class="cols">
  <div><h3>What we found</h3><ul>
    <li>The full plugin added {full:,} tokens to every session, about a quarter of a 200k window, mostly skill descriptions for stacks you do not use.</li>
    <li>Several ECC names collided with your own skills and built-ins (<code>code-review</code>, <code>review-pr</code>, <code>security-review</code>, <code>deep-research</code>, <code>plan</code>).</li>
    <li>ECC's TDD and verification skills contradicted your test rules.</li>
    <li>Of the {n_sk + n_ag} items left, 9 need care: one sends queries to Context7, one downloads from npm, a few target other stacks, and six agents ask to be used proactively.</li>
  </ul></div>
  <div><h3>What we recommend</h3><ul>
    <li>Start with the four commands you will use daily: <code>/rust-review</code>, <code>/python-review</code>, <code>/save-session</code>, <code>/resume-session</code>.</li>
    <li>Write one hookify rule for a habit you keep correcting (page 13).</li>
    <li>Ask for current library docs by name; <code>documentation-lookup</code> now reaches Context7.</li>
    <li>Decide after a week whether to drop the nine watch-list items (page 12).</li>
  </ul></div>
</div>'''))

P.append(page("What changed", f"Trimming cut always-on context by {round(100 * (full - trim) / full)} percent; nothing that runs automatically was removed", f'''
<div class="cols w3">
  <div class="exhibit"><div class="ex">EXHIBIT 1</div><div class="et">Tokens loaded into every session before the first prompt</div>
    <img src="fig/always-on.png" style="width:5.6in">
    <div class="source">Source: data/details-full.txt (<code>claude --plugin-dir</code> on the untrimmed branch) and data/details-trimmed.txt (<code>claude plugin details ecc@ecc</code>). Both are Claude Code estimates.</div>
  </div>
  <div>
    <h3>Removed</h3><ul class="small">
      <li><b>Name collisions:</b> code-review, review-pr, security-review, deep-research, plan, learn, and commands that duplicated a skill.</li>
      <li><b>All ECC test advice:</b> tdd-workflow, verification-loop, every *-testing and *-test item, test-coverage, e2e-testing; agents tdd-guide, e2e-runner, pr-test-analyzer.</li>
      <li><b>Off-stack:</b> Laravel, Flutter/Dart, Kotlin, Go, Java, C++, Swift, frontend frameworks, homelab, marketing, business ops.</li>
      <li><b>Crypto:</b> DeFi, x402 payments, EVM, prediction markets.</li>
      <li><b>Overlapping agents:</b> code-reviewer, planner.</li>
    </ul>
    <div class="callout">All {len(hooks)} hook entries ({n_ids} hook ids) are still active; hooks cost no context.</div>
  </div>
</div>'''))

P.append(page("Where the budget goes", "The remaining 7k tokens are spread evenly; no single area dominates", f'''
<div class="cols w3">
  <div class="exhibit"><div class="ex">EXHIBIT 2</div><div class="et">Always-on tokens by area, kept items only</div>
    <img src="fig/by-category.png" style="width:5.6in">
    <div class="source">Source: data/kept.tsv always-on column, grouped by data/categories.tsv. The sum ({round(sum(float(r["always_on"].replace("~", "").replace("<", "").strip() or 0) for r in kept.values())):,}) differs from the {trim:,} total because each item is rounded.</div>
  </div>
  <div>
    <div class="callout">Each item costs 20 to 210 tokens up front. The real cost comes when one is used: from under 200 tokens up to 16.7k (page 11).</div>
    <div class="callout amber">Token counts are Claude Code's estimates, not measured usage.</div>
  </div>
</div>'''))

hook_rows = "\n".join(
    f'<tr><td>{h["event"]}</td><td><code>{h["id"]}</code></td><td>{HOOK_TEXT.get(h["id"], "-")}</td></tr>' for h in hooks)
P.append(page("Runs on its own", "Hooks guard commands and edits and log locally without being asked", f'''
<div class="exhibit"><div class="ex">EXHIBIT 3</div><div class="et">Hook entries in hooks/hooks.json, in firing order</div>
<table class="tight hooks" style="font-size:7.4pt"><tr><th>Event</th><th>Hook id</th><th>What it does</th></tr>
{hook_rows}
</table>
<div class="source">Source: data/hooks.tsv (from ~/.local/share/ecc-plugin/hooks/hooks.json); behavior from crates/ecc-hook/src/hooks/. Profile is <code>standard</code>; the strict-only reminders inside the Bash dispatcher do not run.</div></div>'''))

ex = 4
for cat_name, title in [
    ("Rust and Python", "For Rust and Python, use the commands for reviews and build fixes; the skills load on their own"),
    ("Infrastructure and data", "Infrastructure skills cover the GKE, Docker, Terraform and Postgres work you already do"),
    ("Design and architecture", "Design skills help with APIs and decisions; two of them assume a TypeScript stack"),
    ("LLM and agents", "LLM skills target cost, caching, retrieval and evals for model-backed pipelines"),
]:
    P.append(page(cat_name, title, cat_table(cat_name, ex)))
    ex += 1

P.append(page("Healthcare, security and quality", "Healthcare and security items give FHIR and PHI work a dedicated reviewer", cat_table("Healthcare", ex) + cat_table("Security and quality", ex + 1)))
ex += 2

top_items = sorted(kept.items(), key=lambda x: float(x[1]["on_invoke"].replace("~", "").rstrip("k") or 0) * (1000 if x[1]["on_invoke"].endswith("k") else 1))
P.append(page("Cost per use", "GateGuard's guide is the most expensive item to load; reviews and fixes cost 1k to 3k tokens", f'''
<div class="cols w3">
  <div class="exhibit"><div class="ex">EXHIBIT {ex}</div><div class="et">Fifteen most expensive items to load, per use</div>
    <img src="fig/on-invoke.png" style="width:5.6in">
    <div class="source">Source: data/kept.tsv on-invoke column (<code>claude plugin details ecc@ecc</code>).</div>
  </div>
  <div>
    <div class="callout">The GateGuard hook itself costs nothing; only reading the <code>gateguard</code> skill loads 16.7k. Ask about GateGuard only when a block is unclear.</div>
    <div class="callout amber">Agents run in their own context, so their per-use cost does not land in your main session.</div>
  </div>
</div>'''))
ex += 1

watch_rows = "\n".join(f'<tr><td><code>{e(n)}</code></td><td><span class="pill {p}">{t}</span></td><td>{d}</td></tr>' for n, p, t, d in WATCH)
P.append(page("Watch list", "Nine items need care: one sends queries to a third party, one downloads from npm, and the rest cost tokens or advice you may not want", f'''
<div class="exhibit"><div class="ex">EXHIBIT {ex}</div><div class="et">Kept items with a known limit</div>
<table class="tight"><tr><th>Item</th><th>Issue</th><th>Detail</th></tr>
{watch_rows}
</table>
<div class="source">Source: SKILL.md and agent files in ~/.local/share/ecc-plugin; <code>crates/ecc-hook/src/hooks/llm_summary.rs</code>; <code>claude mcp list</code>.</div></div>
<div class="callout amber">Everything else the hooks record (costs, sessions, observations, governance log) stays in files under ~/.claude. No hook sends data to a third party.</div>'''))
ex += 1

P.append(page("Sessions, repo and hook control", "Session commands carry work across sessions, and hookify turns a correction into a rule", cat_table("Sessions and repo", ex) + cat_table("Hook control", ex + 1)))
ex += 2

P.append(page("Start here", "Use four commands in week one, add one hookify rule, then prune what you never called", '''
<div class="cards">
  <div class="card blue"><h3>Day 1: reviews and builds</h3>Run <code>/rust-review</code> or <code>/python-review</code> on your next diff. When cargo fails, run <code>/rust-build</code>. Compare against your own <code>/simplify</code>.</div>
  <div class="card teal"><h3>Day 2: hand-offs</h3>End a long task with <code>/save-session</code>; open the next session with <code>/resume-session</code>. Files land in <code>~/.claude/session-data/</code>.</div>
  <div class="card"><h3>Day 3: your own rule</h3>Run <code>/hookify</code> and describe a habit to block, for example "warn when a commit message has an em dash". It writes <code>.claude/hookify.&lt;name&gt;.local.md</code>; <code>/hookify-list</code> shows it.</div>
  <div class="card amber"><h3>Week end: prune</h3>Note which items Claude used. Remove anything unused from <code>~/.local/share/ecc-plugin-keep.txt</code> and the copy.</div>
</div>
<div class="cols" style="margin-top:14pt">
  <div><h3>Controls</h3><table class="tight">
    <tr><th>To do this</th><th>Use</th></tr>
    <tr><td>Turn the whole plugin off</td><td><code>claude plugin disable ecc</code></td></tr>
    <tr><td>Turn GateGuard off</td><td><code>ECC_GATEGUARD=off</code></td></tr>
    <tr><td>Skip Haiku session summaries</td><td><code>ECC_SKIP_LLM_SUMMARY=1</code></td></tr>
    <tr><td>Disable one hook</td><td><code>ECC_DISABLED_HOOKS=stop:desktop-notify</code></td></tr>
    <tr><td>Fewer hooks</td><td><code>ECC_HOOK_PROFILE=minimal</code></td></tr>
    <tr><td>Apply edits to the copy</td><td><code>/reload-plugins</code> or a new session</td></tr>
  </table></div>
  <div><h3>Calling things</h3><ul>
    <li><b>Commands:</b> type the name with a slash, e.g. <code>/rust-review</code>.</li>
    <li><b>Skills:</b> load on their own when the task matches; name one to force it ("use postgres-patterns").</li>
    <li><b>Agents:</b> ask for them by name ("have silent-failure-hunter review this module").</li>
  </ul></div>
</div>
<div class="source">Source: env flags from crates/ecc-hook/src/flags.rs and hooks; commands from ~/.local/share/ecc-plugin/commands/.</div>'''))

groups = {}
for c in cats:
    groups.setdefault(c["category"], []).append(c["name"])
cells = []
for g, names in groups.items():
    items = "".join(
        f'<div><code>{"/" if kept[n]["kind"] == "command" else ""}{n}</code>{" <i>(agent)</i>" if kept[n]["kind"] == "agent" else ""}</div>' for n in names)
    cells.append(f'<div style="break-inside:avoid;margin-bottom:8pt"><h3>{g}</h3><div class="small">{items}</div></div>')
P.append(page("Cheat sheet", f"All {n_sk + n_ag} items on one page", f'<div style="column-count:4;column-gap:16pt">{"".join(cells)}</div><div class="source">Source: data/kept.tsv, data/categories.tsv. {n_cmd} commands start with a slash.</div>'))

doc = f'''<!doctype html>
<html><head><meta charset="utf-8"><link rel="stylesheet" href="brief.css"></head>
<body>
<span class="doc-title">ECC Kit - Field Guide</span>
<span class="doc-class">Personal</span>
{"".join(P)}
</body></html>'''
open("brief.html", "w").write(doc)
