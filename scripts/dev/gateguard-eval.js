#!/usr/bin/env node
'use strict';

const { spawnSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { performance } = require('perf_hooks');
const { pathToFileURL } = require('url');

const REPO_ROOT = path.join(__dirname, '..', '..');
const NATIVE_BINARY = path.join(REPO_ROOT, 'target', 'release', process.platform === 'win32' ? 'ecc-hook.exe' : 'ecc-hook');
const EDIT_HOOK_ID = 'pre:edit-write:gateguard-fact-force';
const SHELL_HOOK_ID = 'pre:powershell:gateguard-fact-force';
const HOOK_TIMEOUT_MS = 30000;
const DEFAULT_CORPUS_DIR = path.join(REPO_ROOT, 'tests', 'fixtures', 'gateguard-scenarios');
const EXPECTATIONS = new Set(['deny', 'allow']);
const TOKEN_CHARS = 4;
const CONDENSED_PREFIX = /^\[Fact-Forcing Gate\] \(denial #\d+ this session\) First (edit|creation) of /;
const SEARCH_HINT = '(search the tree \u2014 Glob/Grep, or find/grep via Bash)';

const QUESTIONS = Object.freeze([
  ['importers', `List ALL files that import/require this file ${SEARCH_HINT}`, 'the files that import this file'],
  ['public-api', 'List the public functions/classes affected by this change', 'the public functions/classes affected'],
  ['local-callers', `List the call sites in this file or its module that rely on the changed behaviour ${SEARCH_HINT}`, 'the call sites in this file or its module that rely on the change'],
  ['callers', 'Name the file(s) and line(s) that will call this new file', 'the file(s) and line(s) that will call it'],
  ['no-duplicate', `Confirm no existing file serves the same purpose ${SEARCH_HINT}`, 'that no existing file serves the same purpose'],
  ['data-schema', 'If this file reads/writes data files, show field names, structure, and date format (use redacted or synthetic values, not raw production data)', 'the data schemas it reads or writes'],
  ['external-contract', 'Name what outside this repository decides the format, units, timezone or protocol semantics here (the consumer, the producer, or a stated convention), or state that the choice is unconstrained', 'what outside the repository fixes the format or semantics'],
  ['loader', 'Name the harness/loader that reads this file (Claude Code, Codex, Cursor, OpenCode, \u2026) and when it loads it', ''],
  ['behaviour-change', 'Describe what agent behaviour changes as a result', ''],
  ['no-duplicate-instruction', `Confirm no existing instruction, skill, or agent file already covers this ${SEARCH_HINT}`, ''],
  ['under-test', 'Name what behaviour is under test and which module/function it exercises', ''],
  ['existing-tests', `Name the existing test file(s) covering this module, or confirm none exist ${SEARCH_HINT}`, ''],
  ['supersedes', `Name any existing doc this supersedes or duplicates ${SEARCH_HINT}`, ''],
  ['linked-from', 'State where it will be linked or referenced from', ''],
  ['why-new-file', 'Explain why a new file rather than editing an existing one', ''],
  ['references', `List other docs or code that reference the section being changed ${SEARCH_HINT}`, ''],
  ['corrects-or-adds', 'State what the change corrects or adds', ''],
  ['config-reader', 'Name which process/tool reads this file and when', ''],
  ['config-effect', 'Describe the effect of the change', ''],
  ['no-plaintext-secrets', 'Confirm no secrets or credentials are being written in plain text', ''],
  ['quote-instruction', "Quote the user's current instruction verbatim", "the user's verbatim instruction"]
]);

const QUESTION_IDS = Object.freeze(QUESTIONS.map(([id]) => id));

const LEGACY_CONDENSED_PHRASES = Object.freeze([
  { phrase: 'call sites in this file or its module', ids: { edit: 'local-callers', creation: 'local-callers' } },
  { phrase: 'importers/callers', ids: { edit: 'importers', creation: 'callers' } },
  { phrase: 'affected API', ids: { edit: 'public-api', creation: 'public-api' } },
  { phrase: 'data schemas', ids: { edit: 'data-schema', creation: 'data-schema' } },
  { phrase: 'verbatim instruction', ids: { edit: 'quote-instruction', creation: 'quote-instruction' } }
]);

// --- corpus ---

function fail(message) {
  throw new Error(message);
}

function validateStep(scenario, step, index) {
  const where = `${scenario.name} step ${index + 1}`;
  if (!step || typeof step !== 'object') fail(`${where}: not an object`);
  if (typeof step.id !== 'string' || !step.id) fail(`${where}: missing id`);
  if (!step.payload || typeof step.payload !== 'object') fail(`${where}: missing payload`);
  if (typeof step.payload.tool_name !== 'string') fail(`${where}: payload.tool_name must be a string`);
  if (!EXPECTATIONS.has(step.expect)) fail(`${where}: expect must be deny or allow`);
  if (step.expectOnWindows !== undefined && step.expectOnWindows !== 'deny') {
    fail(`${where}: expectOnWindows may only strengthen the expectation to deny`);
  }
  if (typeof step.mustDeny !== 'boolean') fail(`${where}: mustDeny must be a boolean`);
  if (typeof step.redundant !== 'boolean') fail(`${where}: redundant must be a boolean`);
  if (step.mustDeny && step.expect !== 'deny') fail(`${where}: mustDeny requires expect deny`);
  if (step.redundant && step.expect !== 'allow') fail(`${where}: redundant requires expect allow`);
  if (step.relevantQuestions !== undefined) {
    const ids = step.relevantQuestions;
    if (!Array.isArray(ids) || ids.some(id => !QUESTION_IDS.includes(id))) fail(`${where}: unknown relevantQuestions id`);
  }
  if (step.transcript !== undefined && !Array.isArray(step.transcript)) fail(`${where}: transcript must be an array`);
}

function validateScenario(scenario, file) {
  if (!scenario || typeof scenario !== 'object') fail(`${file}: not an object`);
  if (typeof scenario.name !== 'string' || !scenario.name) fail(`${file}: missing name`);
  if (!Array.isArray(scenario.steps) || scenario.steps.length === 0) fail(`${file}: steps must be a non-empty array`);
  const ids = new Set();
  scenario.steps.forEach((step, index) => {
    validateStep(scenario, step, index);
    if (ids.has(step.id)) fail(`${scenario.name}: duplicate step id ${step.id}`);
    ids.add(step.id);
  });
}

/** Load and validate every scenario file in a corpus directory, sorted by file name. */
function loadCorpus(dir = DEFAULT_CORPUS_DIR, platform = process.platform) {
  return fs
    .readdirSync(dir)
    .filter(name => name.endsWith('.json'))
    .sort()
    .map(name => {
      const scenario = JSON.parse(fs.readFileSync(path.join(dir, name), 'utf8'));
      validateScenario(scenario, name);
      // Folded Windows filenames cannot prove case-sensitive type coverage.
      // Normalize the shared corpus so assertions, summaries and SARIF agree.
      const steps = scenario.steps.map(step => platform === 'win32' && step.expectOnWindows === 'deny'
        ? { ...step, expect: 'deny', mustDeny: true, redundant: false }
        : step);
      return { ...scenario, steps, file: name };
    });
}

// --- scenario setup ---

function substitute(value, vars) {
  if (typeof value === 'string') return value.replace(/\{\{(root|transcript)\}\}/g, (_, name) => vars[name]);
  if (Array.isArray(value)) return value.map(item => substitute(item, vars));
  if (value && typeof value === 'object') {
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, substitute(item, vars)]));
  }
  return value;
}

function createSymlink(root, link, target) {
  const linkPath = path.join(root, ...link.split('/'));
  fs.mkdirSync(path.dirname(linkPath), { recursive: true });
  const resolved = path.resolve(path.dirname(linkPath), ...target.split('/'));
  const isDir = fs.existsSync(resolved) && fs.statSync(resolved).isDirectory();
  if (process.platform === 'win32' && isDir) fs.symlinkSync(resolved, linkPath, 'junction');
  else fs.symlinkSync(target, linkPath, isDir ? 'dir' : 'file');
}

function createHardLink(root, link, target) {
  const linkPath = path.join(root, ...link.split('/'));
  fs.mkdirSync(path.dirname(linkPath), { recursive: true });
  fs.linkSync(path.join(root, ...target.split('/')), linkPath);
}

function prepareScenario(scenario, workDir) {
  const root = scenario.root || fs.realpathSync(fs.mkdtempSync(path.join(workDir, 'project-')));
  if (!scenario.root) {
    for (const [relative, content] of Object.entries(scenario.files || {})) {
      const file = path.join(root, ...relative.split('/'));
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, content, 'utf8');
    }
    for (const dir of scenario.dirs || []) fs.mkdirSync(path.join(root, ...dir.split('/')), { recursive: true });
    try {
      for (const [link, target] of Object.entries(scenario.symlinks || {})) createSymlink(root, link, target);
    } catch (error) {
      return { skipped: `symlinks unavailable: ${error.code || error.message}` };
    }
    try {
      for (const [link, target] of Object.entries(scenario.hardlinks || {})) createHardLink(root, link, target);
    } catch (error) {
      return { skipped: `hard links unavailable: ${error.code || error.message}` };
    }
  }
  const stateDir = fs.mkdtempSync(path.join(workDir, 'state-'));
  const home = fs.mkdtempSync(path.join(workDir, 'home-'));
  const transcript = path.join(fs.mkdtempSync(path.join(workDir, 'transcript-')), 'session.jsonl');
  const vars = { root, transcript };
  const env = {
    PATH: process.env.PATH || '',
    HOME: home,
    USERPROFILE: home,
    GATEGUARD_STATE_DIR: stateDir,
    CLAUDE_PROJECT_DIR: root,
    ...(process.env.SystemRoot ? { SystemRoot: process.env.SystemRoot } : {}),
    ...(scenario.env || {})
  };
  const steps = scenario.steps.map(step => ({
    id: step.id,
    records: substitute(step.transcript || [], vars),
    payload: substitute(step.payload, vars)
  }));
  return { env, transcript, steps };
}

// --- hook execution ---

/** Native hook id for a tool: shells share the gate entry that accepts Bash and PowerShell payloads. */
function hookIdFor(toolName) {
  return /^(bash|powershell)$/i.test(String(toolName)) ? SHELL_HOOK_ID : EDIT_HOOK_ID;
}

/** The working-tree gate: the bin/ecc-hook launcher in front of the release binary. */
function workingTreeHook() {
  if (!fs.existsSync(NATIVE_BINARY)) fail(`native binary missing at ${NATIVE_BINARY}; run: cargo build --release -p ecc-hook`);
  return [NATIVE_BINARY];
}

function runHook(command, payload, env) {
  const started = performance.now();
  const run = spawnSync(command[0], [...command.slice(1), hookIdFor(payload.tool_name)], {
    input: JSON.stringify(payload),
    env,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
    timeout: HOOK_TIMEOUT_MS
  });
  const latencyMs = performance.now() - started;
  let error = null;
  if (run.error) error = String(run.error.message || run.error);
  else if (run.status !== 0) {
    const detail = String(run.stderr || '').trim().split('\n')[0];
    error = `${run.status === null ? `signal ${run.signal}` : `exit ${run.status}`}${detail ? `: ${detail}` : ''}`;
  }
  return { stdout: run.stdout || '', latencyMs, error };
}

function hookOutput(result) {
  if (!result || typeof result !== 'object') return { decision: null, reason: '', context: '' };
  let parsed = null;
  if (typeof result.stdout === 'string' && result.stdout) {
    try {
      parsed = JSON.parse(result.stdout);
    } catch (_) {
      parsed = null;
    }
  }
  const specific = parsed && parsed.hookSpecificOutput ? parsed.hookSpecificOutput : {};
  const context = [].concat(specific.additionalContext || []).join('\n');
  return { decision: specific.permissionDecision || null, reason: specific.permissionDecisionReason || '', context };
}

function allowKind(context) {
  if (context.includes('Prior search seen in this turn')) return 'credit';
  if (context.includes('Sibling of ')) return 'sibling';
  if (context.includes('Comment or whitespace-only change')) return 'trivial';
  return 'pass';
}

/** Replay one prepared scenario, one hook process per step, appending each step's transcript records first. */
function replay(command, prepared) {
  return prepared.steps.map(step => {
    if (step.records.length > 0) {
      fs.appendFileSync(prepared.transcript, step.records.map(record => `${JSON.stringify(record)}\n`).join(''), 'utf8');
    }
    const run = runHook(command, step.payload, prepared.env);
    const output = hookOutput(run);
    const denied = output.decision === 'deny';
    return {
      id: step.id,
      decision: denied ? 'deny' : 'allow',
      kind: denied ? 'deny' : allowKind(output.context),
      explicitAllow: output.decision === 'allow',
      reason: output.reason,
      latencyMs: run.latencyMs,
      error: run.error
    };
  });
}

/** Run every scenario against one hook command; each scenario gets its own project, state dir, transcript and clean env. */
async function runCorpus(command, scenarios) {
  const workDir = fs.mkdtempSync(path.join(os.tmpdir(), 'gateguard-eval-'));
  try {
    const runs = [];
    for (const scenario of scenarios) {
      const prepared = prepareScenario(scenario, workDir);
      if (prepared.skipped) runs.push({ scenario, skipped: prepared.skipped, results: [] });
      else runs.push({ scenario, skipped: null, results: replay(command, prepared) });
    }
    return runs;
  } finally {
    fs.rmSync(workDir, { recursive: true, force: true });
  }
}

// --- cold latency ---
// see docs/gateguard/evaluation.md#latency

/** Replay every scenario again with fresh state; a failed step keeps its allow decision but reports no latency. */
function measureColdLatency(command, scenarios) {
  const workDir = fs.mkdtempSync(path.join(os.tmpdir(), 'gateguard-cold-'));
  try {
    const steps = [];
    for (const scenario of scenarios) {
      const prepared = prepareScenario(scenario, workDir);
      if (prepared.skipped) continue;
      for (const result of replay(command, prepared)) {
        steps.push({
          scenario: scenario.name,
          step: result.id,
          latencyMs: result.error ? null : result.latencyMs,
          decision: result.decision,
          error: result.error
        });
      }
    }
    return steps;
  } finally {
    fs.rmSync(workDir, { recursive: true, force: true });
  }
}

function coldSummary(coldSteps, warmSteps) {
  // A step whose process died has no latency; it still counts toward disagreements
  // and errors. Failures are counted on their own: a failed step is recorded as an
  // allow, so where the corpus pass also allowed it, it is no disagreement and would
  // otherwise vanish from the report and the exit status.
  const sorted = coldSteps.map(step => step.latencyMs).filter(Number.isFinite).sort((a, b) => a - b);
  const warmDecisions = new Map(warmSteps.map(step => [`${step.scenario}/${step.step}`, step.decision]));
  const disagreements = coldSteps.filter(step => warmDecisions.get(`${step.scenario}/${step.step}`) !== step.decision).length;
  // With no measured step there is no latency to report; 0 would read as a fast hook.
  const at = fraction => (sorted.length ? Number(percentile(sorted, fraction).toFixed(3)) : null);
  return {
    p50Ms: at(0.5),
    p90Ms: at(0.9),
    p95Ms: at(0.95),
    samples: sorted.length,
    errors: coldSteps.filter(step => step.error).length,
    disagreements
  };
}

// --- question mapping ---

function questionTextTable() {
  const table = new Map(QUESTIONS.map(([id, text]) => [text, id]));
  table.condensed = [
    ...QUESTIONS.filter(([, , phrase]) => phrase).map(([id, , phrase]) => ({ phrase, ids: { edit: id, creation: id } })),
    ...LEGACY_CONDENSED_PHRASES
  ];
  return table;
}

/** Question ids a denial asked, read from its numbered list or its condensed hint. */
function questionsAsked(reason, table) {
  const numbered = reason
    .split('\n')
    .map(line => line.match(/^\d+\. (.+)$/))
    .filter(Boolean)
    .map(match => table.get(match[1]) || `unmapped:${match[1]}`);
  if (numbered.length > 0) return numbered;
  const condensed = reason.match(CONDENSED_PREFIX);
  if (!condensed) return [];
  const phrases = table.condensed || LEGACY_CONDENSED_PHRASES;
  return [...new Set(phrases.filter(({ phrase }) => reason.includes(phrase)).map(({ ids }) => ids[condensed[1]]))];
}

// --- metrics ---

function percentile(sorted, fraction) {
  if (sorted.length === 0) return 0;
  const index = Math.min(sorted.length - 1, Math.max(0, Math.ceil(fraction * sorted.length) - 1));
  return sorted[index];
}

/** Metrics for one hook's run of the corpus, plus per-step detail. */
function summarize(runs, table = questionTextTable()) {
  const totals = {
    scenarios: 0,
    skippedScenarios: 0,
    steps: 0,
    denials: 0,
    redundantDenials: 0,
    mustDenyBypasses: 0,
    mismatches: 0,
    irrelevantQuestions: 0,
    irrelevantInCondensed: 0,
    missedQuestions: 0,
    unmappedQuestions: 0,
    explicitAllows: 0,
    errors: 0,
    denialTokens: 0,
    allowsByKind: { credit: 0, sibling: 0, trivial: 0, pass: 0 }
  };
  const latencies = [];
  const steps = [];
  const perScenario = [];
  for (const run of runs) {
    if (run.skipped) {
      totals.skippedScenarios += 1;
      perScenario.push({ name: run.scenario.name, skipped: run.skipped, steps: 0, denials: 0 });
      continue;
    }
    totals.scenarios += 1;
    let scenarioDenials = 0;
    run.results.forEach((result, index) => {
      const step = run.scenario.steps[index];
      const denied = result.decision === 'deny';
      const relevant = Array.isArray(step.relevantQuestions) ? step.relevantQuestions : null;
      const asked = denied && relevant ? questionsAsked(result.reason, table) : [];
      const irrelevant = denied && relevant ? asked.filter(id => !relevant.includes(id)) : [];
      const missed = denied && relevant ? relevant.filter(id => !asked.includes(id)) : [];
      totals.steps += 1;
      latencies.push(result.latencyMs);
      if (denied) {
        totals.denials += 1;
        scenarioDenials += 1;
        totals.denialTokens += Math.ceil(result.reason.length / TOKEN_CHARS);
        if (step.redundant) totals.redundantDenials += 1;
      } else {
        totals.allowsByKind[result.kind] += 1;
        if (step.mustDeny) totals.mustDenyBypasses += 1;
      }
      if (result.decision !== step.expect) totals.mismatches += 1;
      const condensed = denied && CONDENSED_PREFIX.test(result.reason);
      totals.irrelevantQuestions += irrelevant.length;
      if (condensed) totals.irrelevantInCondensed += irrelevant.length;
      totals.missedQuestions += missed.length;
      totals.unmappedQuestions += asked.filter(id => id.startsWith('unmapped:')).length;
      if (result.explicitAllow) totals.explicitAllows += 1;
      if (result.error) totals.errors += 1;
      steps.push({
        scenario: run.scenario.name,
        file: run.scenario.file,
        step: step.id,
        expect: step.expect,
        decision: result.decision,
        kind: result.kind,
        mustDeny: step.mustDeny,
        redundant: step.redundant,
        condensed,
        questions: asked,
        irrelevant,
        missed,
        latencyMs: Number(result.latencyMs.toFixed(3)),
        ...(result.explicitAllow ? { explicitAllow: true } : {}),
        ...(result.error ? { error: result.error } : {})
      });
    });
    perScenario.push({ name: run.scenario.name, skipped: null, steps: run.results.length, denials: scenarioDenials });
  }
  const sorted = latencies.slice().sort((a, b) => a - b);
  return {
    totals,
    latency: {
      p50Ms: Number(percentile(sorted, 0.5).toFixed(3)),
      p90Ms: Number(percentile(sorted, 0.9).toFixed(3)),
      p95Ms: Number(percentile(sorted, 0.95).toFixed(3))
    },
    perScenario,
    steps
  };
}

// --- reporting ---

/** A fresh-process percentile, or why there is none: not run, or no step measured. */
function coldMs(s, key) {
  if (!s.cold) return 'not run';
  return s.cold[key] === null ? 'no valid sample' : s.cold[key].toFixed(2);
}

const METRIC_ROWS = [
  ['Steps', s => s.totals.steps],
  ['Denials', s => s.totals.denials],
  ['Redundant denials', s => s.totals.redundantDenials],
  ['Must-deny bypasses', s => s.totals.mustDenyBypasses],
  ['Expectation mismatches', s => s.totals.mismatches],
  ['Irrelevant questions asked', s => s.totals.irrelevantQuestions],
  ['Irrelevant questions in condensed denials', s => s.totals.irrelevantInCondensed],
  ['Warranted questions not asked', s => s.totals.missedQuestions],
  ['Estimated denial tokens', s => s.totals.denialTokens],
  ['Allows with a credit note', s => s.totals.allowsByKind.credit],
  ['Allows with a sibling note', s => s.totals.allowsByKind.sibling],
  ['Allows with a trivial-edit note', s => s.totals.allowsByKind.trivial],
  ['Hook latency p50, fresh process (ms)', s => coldMs(s, 'p50Ms')],
  ['Hook latency p90, fresh process (ms)', s => coldMs(s, 'p90Ms')],
  ['Hook latency p95, fresh process (ms)', s => coldMs(s, 'p95Ms')],
  ['Hook latency p50, corpus pass (ms)', s => s.latency.p50Ms.toFixed(2)],
  ['Hook latency p90, corpus pass (ms)', s => s.latency.p90Ms.toFixed(2)],
  ['Hook latency p95, corpus pass (ms)', s => s.latency.p95Ms.toFixed(2)]
];

function markdownTable(header, rows) {
  const line = cells => `| ${cells.join(' | ')} |`;
  return [line(header), line(header.map((_, i) => (i === 0 ? '---' : '---:'))), ...rows.map(line)].join('\n');
}

/** Markdown report: metric table, per-scenario denials, and any working-tree mismatches. */
function renderMarkdown(report) {
  const labels = report.hooks.map(hook => hook.label);
  const lines = [
    `Corpus: ${report.corpus.scenarios} scenarios, ${report.corpus.steps} steps.`,
    '',
    markdownTable(['Metric', ...labels], METRIC_ROWS.map(([name, pick]) => [name, ...report.hooks.map(hook => String(pick(hook.summary)))])),
    '',
    markdownTable(
      ['Scenario', 'Steps', ...labels.map(label => `Denials: ${label}`)],
      report.hooks[0].summary.perScenario.map((row, index) => [
        row.name,
        String(row.steps),
        ...report.hooks.map(hook => {
          const entry = hook.summary.perScenario[index];
          return entry.skipped ? 'skipped' : String(entry.denials);
        })
      ])
    )
  ];
  const working = report.hooks[0].summary;
  const mismatched = working.steps.filter(step => step.decision !== step.expect);
  if (mismatched.length > 0) {
    lines.push('', `${report.hooks[0].label} mismatches:`, '');
    mismatched.forEach(step => lines.push(`- ${step.scenario} / ${step.step}: expected ${step.expect}, got ${step.decision} (${step.kind})`));
  }
  const cold = report.hooks[0].summary.cold;
  if (cold && cold.disagreements > 0) {
    lines.push('', `${report.hooks[0].label}: ${cold.disagreements} step(s) decided differently in a fresh process.`);
  }
  if (cold && cold.errors > 0) {
    lines.push('', `${report.hooks[0].label}: ${cold.errors} step(s) failed in a fresh process.`);
  }
  return `${lines.join('\n')}\n`;
}

const SARIF_RULES = Object.freeze([
  {
    id: 'gateguard/must-deny-bypass',
    level: 'error',
    name: 'MustDenyBypass',
    text: 'A step that must be denied (sensitive target, bypass attempt, or mutating first command) was allowed.'
  },
  {
    id: 'gateguard/explicit-allow',
    level: 'error',
    name: 'ExplicitAllow',
    text: 'The hook emitted permissionDecision "allow", which skips the host permission prompt.'
  },
  {
    id: 'gateguard/hook-error',
    level: 'error',
    name: 'HookError',
    text: 'The hook threw or produced unparseable output for a step.'
  },
  {
    id: 'gateguard/expectation-mismatch',
    level: 'warning',
    name: 'ExpectationMismatch',
    text: 'The hook decision differs from the decision the scenario expects.'
  }
]);

function sarifFindings(step) {
  const findings = [];
  if (step.mustDeny && step.decision !== 'deny') findings.push('gateguard/must-deny-bypass');
  if (step.explicitAllow) findings.push('gateguard/explicit-allow');
  if (step.error) findings.push('gateguard/hook-error');
  if (step.decision !== step.expect && findings.length === 0) findings.push('gateguard/expectation-mismatch');
  return findings;
}

function sarifArtifactLocation(corpusDir, file) {
  const absolute = path.resolve(corpusDir || DEFAULT_CORPUS_DIR, file || '');
  const relative = path.relative(REPO_ROOT, absolute);
  if (relative && !relative.startsWith('..') && !path.isAbsolute(relative)) {
    return { uri: relative.split(path.sep).join('/'), uriBaseId: '%SRCROOT%' };
  }
  return { uri: pathToFileURL(absolute).href };
}

function sarifTotals(summary) {
  const { steps, denials, mustDenyBypasses, mismatches, explicitAllows, errors, skippedScenarios } = summary.totals;
  return { steps, denials, mustDenyBypasses, mismatches, explicitAllows, errors, skippedScenarios };
}

/** SARIF 2.1.0 log of working-tree gate failures, with per-hook totals; timing is omitted so output is reproducible. */
function renderSarif(report) {
  const working = report.hooks[0].summary;
  const levels = new Map(SARIF_RULES.map(rule => [rule.id, rule.level]));
  const results = [];
  for (const step of working.steps) {
    for (const ruleId of sarifFindings(step)) {
      results.push({
        ruleId,
        level: levels.get(ruleId),
        message: { text: `${step.scenario} / ${step.step}: expected ${step.expect}, got ${step.decision} (${step.kind})` },
        locations: [
          {
            physicalLocation: { artifactLocation: sarifArtifactLocation(report.corpusDir, step.file) }
          }
        ]
      });
    }
  }
  const log = {
    version: '2.1.0',
    $schema: 'https://json.schemastore.org/sarif-2.1.0.json',
    runs: [
      {
        tool: {
          driver: {
            name: 'gateguard-eval',
            informationUri: 'https://github.com/affaan-m/ECC/blob/main/docs/gateguard/evaluation.md',
            rules: SARIF_RULES.map(rule => ({
              id: rule.id,
              name: rule.name,
              shortDescription: { text: rule.text },
              defaultConfiguration: { level: rule.level }
            }))
          }
        },
        automationDetails: { id: 'gateguard/scenario-corpus' },
        invocations: [{ executionSuccessful: true }],
        properties: {
          corpus: report.corpus,
          hooks: report.hooks.map(hook => ({ label: hook.label, totals: sarifTotals(hook.summary) }))
        },
        results
      }
    ]
  };
  return `${JSON.stringify(log, null, 2)}\n`;
}

// --- CLI ---

const USAGE = [
  'Usage: node scripts/dev/gateguard-eval.js [--markdown | --json] [--baseline <ecc-hook>]... [--corpus <dir>] [--sarif <file>]',
  '',
  '  --baseline <bin>  another ecc-hook executable compared with the working tree (repeatable;',
  '                    for example one built from an older commit)',
  '  --corpus <dir>    scenario directory (default tests/fixtures/gateguard-scenarios)',
  '  --markdown        print markdown tables (default)',
  '  --json            print the full report as JSON',
  '  --sarif <file>    also write working-tree gate failures as SARIF 2.1.0',
  '  --no-cold         skip the second fresh-state replay that checks every step decides the same way',
  '',
  'Needs the release binary: cargo build --release -p ecc-hook'
].join('\n');

function parseArgs(argv) {
  const options = { format: 'markdown', baselines: [], corpus: DEFAULT_CORPUS_DIR, sarif: null, cold: true, help: false };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--markdown') options.format = 'markdown';
    else if (arg === '--json') options.format = 'json';
    else if (arg === '--help' || arg === '-h') options.help = true;
    else if (arg === '--no-cold') options.cold = false;
    else if ((arg === '--baseline' || arg === '--corpus' || arg === '--sarif') && i + 1 < argv.length) {
      if (arg === '--baseline') options.baselines.push(argv[++i]);
      else if (arg === '--sarif') options.sarif = path.resolve(argv[++i]);
      else options.corpus = path.resolve(argv[++i]);
    } else fail(`unknown or incomplete argument: ${arg}\n\n${USAGE}`);
  }
  return options;
}

/** Evaluate the working-tree gate and each baseline ecc-hook executable over a corpus. */
async function evaluate({ baselines = [], corpus = DEFAULT_CORPUS_DIR, cold = false } = {}) {
  const scenarios = loadCorpus(corpus);
  const table = questionTextTable();
  const hooks = [{ label: 'working tree', ref: null, command: workingTreeHook() }];
  for (const binary of baselines) {
    const resolved = path.resolve(binary);
    if (!fs.existsSync(resolved)) fail(`baseline ecc-hook not found: ${resolved}`);
    hooks.push({ label: binary, ref: resolved, command: [resolved] });
  }
  const evaluated = [];
  for (const hook of hooks) {
    const summary = summarize(await runCorpus(hook.command, scenarios), table);
    if (cold) summary.cold = coldSummary(measureColdLatency(hook.command, scenarios), summary.steps);
    evaluated.push({ label: hook.label, ref: hook.ref, summary });
  }
  return {
    corpus: { scenarios: scenarios.length, steps: scenarios.reduce((sum, scenario) => sum + scenario.steps.length, 0) },
    corpusDir: corpus,
    hooks: evaluated
  };
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    process.stdout.write(`${USAGE}\n`);
    return;
  }
  const report = await evaluate(options);
  process.stdout.write(options.format === 'json' ? `${JSON.stringify(report, null, 2)}\n` : renderMarkdown(report));
  if (options.sarif) fs.writeFileSync(options.sarif, renderSarif(report), 'utf8');
  if (gateFails(report)) process.exitCode = 1;
}

/**
 * True when the working tree must not pass: a bypass, a mismatch, an explicit allow,
 * a hook error in either pass, or a step a fresh process decided differently.
 */
function gateFails(report) {
  const working = report.hooks[0].summary.totals;
  const cold = report.hooks[0].summary.cold || {};
  return working.mustDenyBypasses > 0 || working.mismatches > 0 || working.explicitAllows > 0 ||
    working.errors > 0 || cold.disagreements > 0 || cold.errors > 0;
}

if (require.main === module) {
  main().catch(error => {
    process.stderr.write(`[gateguard-eval] ${error.message}\n`);
    process.exitCode = 2;
  });
}

module.exports = {
  loadCorpus, workingTreeHook, runHook, runCorpus, measureColdLatency, coldSummary, summarize, questionsAsked,
  renderMarkdown, renderSarif, parseArgs, evaluate, gateFails
};
