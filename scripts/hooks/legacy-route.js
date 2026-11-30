#!/usr/bin/env node
'use strict';

const fs = require('fs');
const path = require('path');

const STD = 'standard,strict';
const ALL = 'minimal,standard,strict';

const flags = (id, script, profiles = STD) => ({ kind: 'flags', id, script, profiles });
const lifecycle = (id, script, profiles, budget) => ({ kind: 'lifecycle', id, script, profiles, budget });

const ROUTES = {
  'pre:bash:dispatcher': { kind: 'bootstrap', script: 'scripts/hooks/pre-bash-dispatcher.js' },
  'pre:powershell:gateguard-fact-force': flags('pre:powershell:gateguard-fact-force', 'scripts/hooks/gateguard-fact-force.js'),
  'pre:write:doc-file-warning': flags('pre:write:doc-file-warning', 'scripts/hooks/doc-file-warning.js'),
  'pre:edit-write:suggest-compact': flags('pre:edit-write:suggest-compact', 'scripts/hooks/suggest-compact.js'),
  'pre:observe:continuous-learning': flags('pre:observe', 'scripts/hooks/observe-runner.js'),
  'pre:governance-capture': flags('pre:governance-capture', 'scripts/hooks/governance-capture.js'),
  'pre:config-protection': flags('pre:config-protection', 'scripts/hooks/config-protection.js'),
  'pre:mcp-health-check': flags('pre:mcp-health-check', 'scripts/hooks/mcp-health-check.js'),
  'pre:edit-write:gateguard-fact-force': flags('pre:edit-write:gateguard-fact-force', 'scripts/hooks/gateguard-fact-force.js'),
  'pre:hookify-runtime': flags('pre:hookify-runtime', 'scripts/hooks/hookify-runtime.js', ALL),
  'prompt:hookify-runtime': flags('prompt:hookify-runtime', 'scripts/hooks/hookify-runtime.js', ALL),
  'user-prompt:context-gate': flags('user-prompt:context-gate', 'scripts/hooks/context-gate.js'),
  'pre:compact': flags('pre:compact', 'scripts/hooks/pre-compact.js'),
  'session:start': { kind: 'bootstrap', script: 'scripts/hooks/session-start-bootstrap.js' },
  'session-start:plan-canvas-sessions': flags('session-start:plan-canvas-sessions', 'scripts/hooks/plan-canvas-sessions.js'),
  'post:dispatcher:sync': { kind: 'direct', mode: 'sync' },
  'post:dispatcher:async': { kind: 'direct', mode: 'async' },
  'post:mcp-health-check': flags('post:mcp-health-check', 'scripts/hooks/mcp-health-check.js'),
  'post:skill:track': flags('post:skill:track', 'scripts/hooks/skill-run-tracker.js'),
  'stop:hookify-runtime': lifecycle('stop:hookify-runtime', 'scripts/hooks/hookify-runtime.js', ALL, '10000'),
  'stop:plan-canvas-pending': lifecycle('stop:plan-canvas-pending', 'scripts/hooks/plan-canvas-pending.js', ALL, '30000'),
  'stop:format-typecheck': lifecycle('stop:format-typecheck', 'scripts/hooks/stop-format-typecheck.js', STD, '300000'),
  'stop:check-console-log': lifecycle('stop:check-console-log', 'scripts/hooks/check-console-log.js', STD, '30000'),
  'stop:session-end': lifecycle('stop:session-end', 'scripts/hooks/session-end.js', ALL, '30000'),
  'stop:evaluate-session': lifecycle('stop:evaluate-session', 'scripts/hooks/evaluate-session.js', ALL, '30000'),
  'stop:cost-tracker': lifecycle('stop:cost-tracker', 'scripts/hooks/cost-tracker.js', ALL, '30000'),
  'stop:desktop-notify': lifecycle('stop:desktop-notify', 'scripts/hooks/desktop-notify.js', STD, '30000'),
  'session:end:marker': lifecycle('session:end:marker', 'scripts/hooks/session-end-marker.js', ALL, '30000'),
};

function resolveRoot() {
  const configured = String(process.env.CLAUDE_PLUGIN_ROOT || '').trim();
  return configured || path.resolve(__dirname, '..', '..');
}

function argvFor(route, root) {
  const hooksDir = path.join(root, 'scripts', 'hooks');
  if (route.kind === 'bootstrap') {
    const target = path.join(hooksDir, 'plugin-hook-bootstrap.js');
    return { target, argv: [target, 'node', route.script] };
  }
  if (route.kind === 'flags') {
    const target = path.join(hooksDir, 'plugin-hook-bootstrap.js');
    return {
      target,
      argv: [target, 'node', 'scripts/hooks/run-with-flags.js', route.id, route.script, route.profiles],
    };
  }
  if (route.kind === 'lifecycle') {
    const target = path.join(hooksDir, 'lifecycle-hook-bootstrap.js');
    return { target, argv: [target, route.id, route.script, route.profiles, route.budget] };
  }
  const target = path.join(hooksDir, 'posttooluse-dispatcher.js');
  return { target, argv: [target, route.mode] };
}

function main(hookId) {
  const route = Object.prototype.hasOwnProperty.call(ROUTES, hookId) ? ROUTES[hookId] : null;
  if (!route) {
    process.stderr.write('[ecc-hook] unknown hook id\n');
    process.exitCode = 0;
    return;
  }
  const root = resolveRoot();
  process.env.CLAUDE_PLUGIN_ROOT = root;
  const { target, argv } = argvFor(route, root);
  if (route.kind === 'lifecycle' && !fs.existsSync(target)) {
    process.stderr.write('[Hook] lifecycle bootstrap unavailable; skipping hook\n');
    return;
  }
  process.argv.splice(1, process.argv.length - 1, ...argv);
  try {
    require(target).cli();
  } catch (error) {
    process.stderr.write(`[Hook] ${hookId} failed to start: ${error && error.message ? error.message : error}\n`);
    process.exitCode = 0;
  }
}

if (require.main === module) main(process.argv[2]);

module.exports = { ROUTES, argvFor, main };
