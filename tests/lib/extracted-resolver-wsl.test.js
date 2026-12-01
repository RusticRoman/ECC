'use strict';
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');
let passed = 0;
let failed = 0;
function test(name, run) {
  try { run(); passed++; console.log(`PASS ${name}`); }
  catch (error) { failed++; console.error(`FAIL ${name}: ${error.stack}`); }
}
// These tests execute extracted JavaScript with simulated POSIX path/OS/filesystem APIs.
test('INLINE_RESOLVE extracted expression converts Windows CLAUDE_CONFIG_DIR on simulated WSL', () => {
  const { INLINE_RESOLVE } = require('../../scripts/lib/resolve-ecc-root');
  // INLINE_RESOLVE is backslash-free, so it embeds verbatim in bash double-quoted `node -e "..."` strings.
  const jsResolveExpr = INLINE_RESOLVE;
  const scriptContent = `
    'use strict';
    const Module = require('module');
    const realOs = require('os');
    const realFs = require('fs');
    const posixPath = require('path').posix;
    const mockedFs = new Proxy(realFs, {
      get(target, prop) {
        if (prop === 'readdirSync') return () => [];
        if (prop === 'readFileSync') {
          return function(fp, enc) {
            if (fp === '/proc/version') return 'Linux version 5.15.0-microsoft-standard-WSL2';
            return target.readFileSync(fp, enc);
          };
        }
        return typeof target[prop] === 'function' ? target[prop].bind(target) : target[prop];
      },
    });
    const mockedOs = new Proxy(realOs, {
      get(target, prop) {
        if (prop === 'platform') return () => 'linux';
        if (prop === 'homedir') return () => '/home/wsluser';
        return typeof target[prop] === 'function' ? target[prop].bind(target) : target[prop];
      },
    });
    const originalLoad = Module._load;
    Module._load = function(request, parent, isMain) {
      if (request === 'fs') return mockedFs;
      if (request === 'os') return mockedOs;
      if (request === 'path') return posixPath;
      if (request.endsWith('/scripts/lib/resolve-ecc-root')) {
        const error = new Error('No installed resolver in this fixture');
        error.code = 'MODULE_NOT_FOUND';
        throw error;
      }
      return originalLoad.call(this, request, parent, isMain);
    };
    process.env.CLAUDE_PLUGIN_ROOT = '';
    process.env.CLAUDE_CONFIG_DIR = 'C:\\\\Users\\\\x\\\\.claude';
    const result = ${jsResolveExpr};
    process.stdout.write(result + '\\n');
  `;

  const result = spawnSync(process.execPath, ['-e', scriptContent], { encoding: 'utf8', timeout: 10000, env: { PATH: process.env.PATH, SystemRoot: process.env.SystemRoot } });
  assert.strictEqual(result.status, 0, `Resolver subprocess failed: ${result.stderr}`);
  assert.strictEqual(result.stdout.trim(), '/mnt/c/Users/x/.claude');
});


console.log(`Passed: ${passed}`);
console.log(`Failed: ${failed}`);
process.exitCode = failed ? 1 : 0;
