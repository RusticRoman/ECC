'use strict';

const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');

// see docs/gateguard/question-effectiveness.md#arms
const ARMS = Object.freeze({
  off: Object.freeze({ gate: false }),
  gate: Object.freeze({ gate: true })
});

const DEFAULT_ARMS = Object.freeze(['off', 'gate']);
const EDIT_GATE_ID = 'pre:edit-write:gateguard-fact-force';
const SHELL_GATE_ID = 'pre:powershell:gateguard-fact-force';

function git(repoRoot, args, spawn = spawnSync) {
  const result = spawn('git', ['-C', repoRoot, ...args], { encoding: 'utf8', shell: false, timeout: 60000 });
  if (result.status !== 0 || result.error) throw new Error(`git ${args[0]} failed: ${String(result.stderr || result.error).trim()}`);
  return result.stdout;
}

/** Resolves a ref to a full commit sha. */
function resolveRef(repoRoot, ref) {
  return git(repoRoot, ['rev-parse', '--verify', `${ref}^{commit}`]).trim();
}

const forwardSlashes = file => file.split(path.sep).join('/');

/** The launcher that runs a checkout's native gate. */
function gateLauncher(root) {
  return path.join(root, 'bin', 'ecc-hook');
}

/** The release binary the launcher runs. */
function nativeBinary(root) {
  return path.join(root, 'target', 'release', process.platform === 'win32' ? 'ecc-hook.exe' : 'ecc-hook');
}

/** Throws unless the checkout at root has a built release binary behind its launcher. */
function requireNativeGate(root) {
  if (!fs.existsSync(gateLauncher(root)) || !fs.existsSync(nativeBinary(root))) {
    throw new Error(`native gate missing under ${root}; run: cargo build --release -p ecc-hook`);
  }
}

/** Claude Code settings registering a checkout's native gate on the edit and shell tools. */
function armSettings(root) {
  if (!root) return { hooks: {} };
  const command = id => `sh "${forwardSlashes(gateLauncher(root))}" ${id}`;
  return {
    hooks: {
      PreToolUse: [
        { matcher: 'Edit|Write|MultiEdit|NotebookEdit', hooks: [{ type: 'command', command: command(EDIT_GATE_ID) }] },
        { matcher: 'Bash|PowerShell', hooks: [{ type: 'command', command: command(SHELL_GATE_ID) }] }
      ]
    }
  };
}

module.exports = { ARMS, DEFAULT_ARMS, EDIT_GATE_ID, SHELL_GATE_ID, resolveRef, gateLauncher, nativeBinary, requireNativeGate, armSettings };
