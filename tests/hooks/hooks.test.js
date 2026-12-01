/**
 * Tests for hook scripts
 *
 * Run with: node tests/hooks/hooks.test.js
 */

const assert = require('assert');
const { LAUNCHER_COMMAND, launcherCommand } = require('../helpers/ecc-hook-command');
const path = require('path');
const fs = require('fs');
const os = require('os');
const { execFileSync, spawn, spawnSync } = require('child_process');
const { readHooksConfig } = require('../../scripts/lib/hooks-config');

const SKIP_BASH = process.platform === 'win32';

function toBashPath(filePath) {
  if (process.platform !== 'win32') {
    return filePath;
  }

  return String(filePath)
    .replace(/^([A-Za-z]):/, (_, driveLetter) => `/${driveLetter.toLowerCase()}`)
    .replace(/\\/g, '/');
}

function fromBashPath(filePath) {
  if (process.platform !== 'win32') {
    return filePath;
  }

  const rawPath = String(filePath || '');
  if (!rawPath) {
    return rawPath;
  }

  try {
    return execFileSync('bash', ['-lc', 'cygpath -w -- "$1"', 'bash', rawPath], { stdio: ['ignore', 'pipe', 'ignore'] })
      .toString()
      .trim();
  } catch {
    // Fall back to common Git Bash path shapes when cygpath is unavailable.
  }

  const match = rawPath.match(/^\/(?:cygdrive\/)?([A-Za-z])\/(.*)$/) || rawPath.match(/^\/\/([A-Za-z])\/(.*)$/);
  if (match) {
    return `${match[1].toUpperCase()}:\\${match[2].replace(/\//g, '\\')}`;
  }

  if (/^[A-Za-z]:\//.test(rawPath)) {
    return rawPath.replace(/\//g, '\\');
  }

  return rawPath;
}

function normalizeComparablePath(filePath) {
  const nativePath = fromBashPath(filePath);
  if (!nativePath) {
    return nativePath;
  }

  let comparablePath = nativePath;
  try {
    comparablePath = fs.realpathSync.native ? fs.realpathSync.native(nativePath) : fs.realpathSync(nativePath);
  } catch {
    comparablePath = path.resolve(nativePath);
  }

  comparablePath = comparablePath.replace(/[\\/]+/g, '/');
  if (comparablePath.length > 1 && !/^[A-Za-z]:\/$/.test(comparablePath)) {
    comparablePath = comparablePath.replace(/\/+$/, '');
  }

  return process.platform === 'win32' ? comparablePath.toLowerCase() : comparablePath;
}

function sleepMs(ms) {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

// Test helper
function test(name, fn) {
  try {
    fn();
    console.log(`  ✓ ${name}`);
    return true;
  } catch (err) {
    console.log(`  ✗ ${name}`);
    console.log(`    Error: ${err.message}`);
    return false;
  }
}

// Async test helper
async function asyncTest(name, fn) {
  try {
    await fn();
    console.log(`  ✓ ${name}`);
    return true;
  } catch (err) {
    console.log(`  ✗ ${name}`);
    console.log(`    Error: ${err.message}`);
    return false;
  }
}

// Hook scripts write session files, compaction logs, learned skills and
// homunculus data under the home directory, so script runs get an empty home
// instead of the developer's real one unless a test passes its own HOME.
const ISOLATED_HOME = fs.mkdtempSync(path.join(os.tmpdir(), 'hooks-test-home-'));
const ISOLATED_HOME_ENV = { HOME: ISOLATED_HOME, USERPROFILE: ISOLATED_HOME };
process.on('exit', () => fs.rmSync(ISOLATED_HOME, { recursive: true, force: true }));

// Run a script and capture output
function runShellScript(scriptPath, args = [], input = '', env = {}, cwd = process.cwd()) {
  return new Promise((resolve, reject) => {
    const proc = spawn('bash', [toBashPath(scriptPath), ...args], {
      cwd,
      env: { ...process.env, ...ISOLATED_HOME_ENV, ...env },
      stdio: ['pipe', 'pipe', 'pipe']
    });

    let stdout = '';
    let stderr = '';

    if (input) {
      proc.stdin.write(input);
    }
    proc.stdin.end();

    proc.stdout.on('data', data => (stdout += data));
    proc.stderr.on('data', data => (stderr += data));
    proc.on('close', code => resolve({ code, stdout, stderr }));
    proc.on('error', reject);
  });
}

// Create a temporary test directory
function createTestDir() {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'hooks-test-'));
}

// Clean up test directory
function cleanupTestDir(testDir) {
  const retryableCodes = new Set(['EPERM', 'EBUSY', 'ENOTEMPTY']);

  for (let attempt = 0; attempt < 5; attempt++) {
    try {
      fs.rmSync(testDir, { recursive: true, force: true });
      return;
    } catch (error) {
      if (!retryableCodes.has(error.code) || attempt === 4) {
        throw error;
      }
      sleepMs(50 * (attempt + 1));
    }
  }
}

function assertNoProjectDetectionSideEffects(homeDir, testName) {
  const homunculusDir = path.join(homeDir, '.local', 'share', 'ecc-homunculus');
  const registryPath = path.join(homunculusDir, 'projects.json');
  const projectsDir = path.join(homunculusDir, 'projects');

  assert.ok(!fs.existsSync(registryPath), `${testName} should not create projects.json`);

  const projectEntries = fs.existsSync(projectsDir) ? fs.readdirSync(projectsDir).filter(entry => fs.statSync(path.join(projectsDir, entry)).isDirectory()) : [];
  assert.strictEqual(projectEntries.length, 0, `${testName} should not create project directories`);
}

async function assertObserveSkipBeforeProjectDetection(testCase) {
  const observePath = path.join(__dirname, '..', '..', 'skills', 'continuous-learning-v2', 'hooks', 'observe.sh');
  const homeDir = createTestDir();
  const projectDir = createTestDir();

  try {
    const cwd = testCase.cwdSuffix ? path.join(projectDir, testCase.cwdSuffix) : projectDir;
    fs.mkdirSync(cwd, { recursive: true });

    const payload = JSON.stringify({
      tool_name: 'Bash',
      tool_input: { command: 'echo hello' },
      tool_response: 'ok',
      session_id: `session-${testCase.name.replace(/[^a-z0-9]+/gi, '-')}`,
      cwd,
      ...(testCase.payload || {})
    });

    const result = await runShellScript(
      observePath,
      ['post'],
      payload,
      {
        HOME: homeDir,
        USERPROFILE: homeDir,
        ...testCase.env
      },
      projectDir
    );

    assert.strictEqual(result.code, 0, `${testCase.name} should exit successfully, stderr: ${result.stderr}`);
    assertNoProjectDetectionSideEffects(homeDir, testCase.name);
  } finally {
    cleanupTestDir(homeDir);
    cleanupTestDir(projectDir);
  }
}

function runPatchedRunAll(tempRoot) {
  const wrapperPath = path.join(tempRoot, 'run-all-wrapper.js');
  const tempTestsDir = path.join(tempRoot, 'tests');
  let source = fs.readFileSync(path.join(__dirname, '..', 'run-all.js'), 'utf8');
  source = source.replace('const testsDir = __dirname;', `const testsDir = ${JSON.stringify(tempTestsDir)};`);
  fs.writeFileSync(wrapperPath, source);

  const result = spawnSync('node', [wrapperPath], {
    encoding: 'utf8',
    stdio: ['pipe', 'pipe', 'pipe'],
    timeout: 15000
  });

  return {
    code: result.status ?? 1,
    stdout: result.stdout || '',
    stderr: result.stderr || ''
  };
}

// Test suite
async function runTests() {
  console.log('\n=== Testing Hook Scripts ===\n');

  let passed = 0;
  let failed = 0;

  const scriptsDir = path.join(__dirname, '..', '..', 'scripts', 'hooks');

  console.log('\nhooks.json Validation:');
  const { ROUTES: LEGACY_ROUTES } = require('../../scripts/hooks/legacy-route');
    const routeOf = command => LEGACY_ROUTES[(String(command).match(LAUNCHER_COMMAND) || [])[1]] || {};
  const ECC_HOOK_REGISTRY = fs.readFileSync(path.join(__dirname, '..', '..', 'crates', 'ecc-hook', 'src', 'registry.rs'), 'utf8');
  const isNativeCommand = command => {
    const id = (String(command).match(LAUNCHER_COMMAND) || [])[1];
    const escapedId = String(id).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    return Boolean(id) && new RegExp('(id: )?"' + escapedId + '",\\s*(route: )?Route::Native\\(').test(ECC_HOOK_REGISTRY);
  };

  if (
    test('hooks.json is valid JSON', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const content = fs.readFileSync(hooksPath, 'utf8');
      JSON.parse(content); // Will throw if invalid
    })
  )
    passed++;
  else failed++;

  if (
    test('hooks.json has required event types', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = JSON.parse(fs.readFileSync(hooksPath, 'utf8'));

      assert.ok(hooks.hooks.PreToolUse, 'Should have PreToolUse hooks');
      assert.ok(hooks.hooks.PostToolUse, 'Should have PostToolUse hooks');
      assert.ok(hooks.hooks.SessionStart, 'Should have SessionStart hooks');
      assert.ok(hooks.hooks.SessionEnd, 'Should have SessionEnd hooks');
      assert.ok(hooks.hooks.Stop, 'Should have Stop hooks');
      assert.ok(hooks.hooks.PreCompact, 'Should have PreCompact hooks');
    })
  )
    passed++;
  else failed++;

  if (
    test('hooks.json consolidates PreToolUse Bash and all PostToolUse hooks', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = readHooksConfig(hooksPath);

      const preBash = hooks.hooks.PreToolUse.filter(entry => entry.matcher === 'Bash');
      const postEntries = hooks.hooks.PostToolUse;

      assert.strictEqual(preBash.length, 1, 'Should have exactly one PreToolUse Bash dispatcher');
      assert.strictEqual(preBash[0].id, 'pre:bash:dispatcher');
      assert.deepStrictEqual(
        postEntries.map(entry => entry.id),
        ['post:dispatcher:sync', 'post:dispatcher:async'],
        'PostToolUse should have one sync and one async dispatcher'
      );
      assert.ok(postEntries.every(entry => entry.matcher === '.*'));

      const preCommand = Array.isArray(preBash[0].hooks[0].command) ? preBash[0].hooks[0].command.join(' ') : preBash[0].hooks[0].command;

      assert.ok(isNativeCommand(preCommand), 'PreToolUse Bash dispatcher should run natively in ecc-hook');
      assert.ok(isNativeCommand(postEntries[0].hooks[0].command), 'PostToolUse sync dispatcher should run natively in ecc-hook');
      assert.ok(isNativeCommand(postEntries[1].hooks[0].command), 'PostToolUse async dispatcher should run natively in ecc-hook');
    })
  )
    passed++;
  else failed++;

  if (
    test('MCP health-check hooks use anchored ^mcp__ matcher (no wildcard spawns)', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = readHooksConfig(hooksPath);

      const preMcp = hooks.hooks.PreToolUse.filter(entry => JSON.stringify(entry).includes('pre:mcp-health-check'));
      assert.strictEqual(preMcp.length, 1, 'Should define exactly one PreToolUse mcp-health-check entry');
      assert.strictEqual(
        preMcp[0].matcher,
        '^mcp__',
        `PreToolUse mcp-health-check matcher must be anchored '^mcp__' so it only spawns on genuine MCP tool names (got ${preMcp[0].matcher})`
      );

      const postMcp = hooks.hooks.PostToolUseFailure.filter(entry => JSON.stringify(entry).includes('post:mcp-health-check'));
      assert.strictEqual(postMcp.length, 1, 'Should define exactly one PostToolUseFailure mcp-health-check entry');
      assert.strictEqual(
        postMcp[0].matcher,
        '^mcp__',
        `PostToolUseFailure mcp-health-check matcher must be anchored '^mcp__' so it only spawns on genuine MCP tool failures (got ${postMcp[0].matcher})`
      );
    })
  )
    passed++;
  else failed++;

  if (
    test('hooks.json gives PowerShell dedicated GateGuard and governance routes', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = readHooksConfig(hooksPath);
      const powerShellRoutes = hooks.hooks.PreToolUse.filter(entry => entry.matcher === 'PowerShell');
      const governanceRoute = hooks.hooks.PreToolUse.find(entry => entry.id === 'pre:governance-capture');

      assert.strictEqual(
        powerShellRoutes.length,
        1,
        'Should have exactly one dedicated PreToolUse PowerShell route'
      );
      assert.strictEqual(
        powerShellRoutes[0].id,
        'pre:powershell:gateguard-fact-force',
        'PowerShell should use its independently configurable GateGuard hook ID'
      );
      assert.ok(
        powerShellRoutes[0].hooks[0].command.includes('pre:powershell:gateguard-fact-force'),
        'Configured command should preserve the PowerShell GateGuard hook ID'
      );
      assert.ok(
        routeOf(powerShellRoutes[0].hooks[0].command).script === 'scripts/hooks/gateguard-fact-force.js',
        'PowerShell route should invoke GateGuard without Bash-only preflight hooks'
      );
      assert.ok(governanceRoute, 'PreToolUse governance route should exist');
      assert.ok(
        governanceRoute.matcher.split('|').includes('PowerShell'),
        'PreToolUse governance matcher should include PowerShell'
      );
      assert.ok(
        hooks.hooks.PostToolUse.every(entry => entry.matcher === '.*'),
        'Top-level PostToolUse dispatchers should preserve current-main wildcard matchers'
      );
    })
  )
    passed++;
  else failed++;

  if (
    test('hooks.json routes NotebookEdit to the edit-write GateGuard entry only', () => {
      const hooks = readHooksConfig(path.join(__dirname, '..', '..', 'hooks', 'hooks.json'));
      const gateRoute = hooks.hooks.PreToolUse.find(entry => entry.id === 'pre:edit-write:gateguard-fact-force');
      assert.ok(gateRoute, 'edit-write GateGuard route should exist');
      assert.deepStrictEqual(gateRoute.matcher.split('|').sort(), ['Edit', 'MultiEdit', 'NotebookEdit', 'Write']);
      assert.strictEqual(gateRoute.hooks.length, 1, 'the GateGuard entry runs no other hook');
      assert.ok(gateRoute.hooks[0].command.includes('pre:edit-write:gateguard-fact-force'));
      const others = hooks.hooks.PreToolUse.filter(entry => entry !== gateRoute && entry.matcher !== '.*');
      for (const entry of others) {
        assert.ok(!entry.matcher.split('|').includes('NotebookEdit'), `${entry.id} should not start matching NotebookEdit`);
      }
    })
  )
    passed++;
  else failed++;

  if (
    test('configured PowerShell routes enforce denial and emit redacted governance evidence', () => {
      const root = path.join(__dirname, '..', '..');
      const hooks = readHooksConfig(path.join(root, 'hooks', 'hooks.json'));
      const gateRoute = hooks.hooks.PreToolUse.find(entry => entry.id === 'pre:powershell:gateguard-fact-force');
      const governanceRoute = hooks.hooks.PreToolUse.find(entry => entry.id === 'pre:governance-capture');
      const stateDir = createTestDir();
      const command = 'Remove-Item -Force C:/private/configured-route-sentinel';
      const payload = JSON.stringify({
        tool_name: 'PowerShell',
        tool_input: { command }
      });
      const env = {
        ...process.env,
        CLAUDE_PLUGIN_ROOT: root,
        ECC_HOOK_PROFILE: 'standard',
        GATEGUARD_STATE_DIR: stateDir,
        CLAUDE_SESSION_ID: 'ecc039-configured-route-test'
      };
      for (const key of ['ECC_GATEGUARD', 'GATEGUARD_DISABLED', 'GATEGUARD_BASH_ROUTINE_DISABLED', 'ECC_DISABLED_HOOKS']) {
        delete env[key];
      }

      try {
        const gated = spawnSync(gateRoute.hooks[0].command, {
          cwd: root,
          env,
          input: payload,
          encoding: 'utf8',
          shell: true,
          timeout: 15000
        });
        assert.strictEqual(gated.status, 0, gated.stderr);
        assert.strictEqual(
          JSON.parse(gated.stdout).hookSpecificOutput?.permissionDecision,
          'deny',
          'exact configured GateGuard command should deny destructive PowerShell'
        );

        const governed = spawnSync(governanceRoute.hooks[0].command, {
          cwd: root,
          env: {
            ...env,
            ECC_GOVERNANCE_CAPTURE: '1',
            CLAUDE_HOOK_EVENT_NAME: 'PreToolUse'
          },
          input: payload,
          encoding: 'utf8',
          shell: true,
          timeout: 15000
        });
        assert.strictEqual(governed.status, 0, governed.stderr);
        assert.ok(governed.stderr.includes('powershell.remove-item.force'));
        assert.ok(!governed.stderr.includes(command), 'governance evidence should omit raw command text');
      } finally {
        cleanupTestDir(stateDir);
      }
    })
  )
    passed++;
  else failed++;

  if (
    test('all string hook matchers are valid regular expressions', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = JSON.parse(fs.readFileSync(hooksPath, 'utf8'));

      for (const [eventName, hookArray] of Object.entries(hooks.hooks)) {
        for (const entry of hookArray) {
          if (typeof entry.matcher !== 'string') continue;
          assert.doesNotThrow(() => new RegExp(entry.matcher), `${eventName}/${entry.id || 'hook'} should use a valid regex matcher`);
        }
      }
    })
  )
    passed++;
  else failed++;

  if (
    test('SessionEnd marker hook is async and cleanup-safe', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = JSON.parse(fs.readFileSync(hooksPath, 'utf8'));
      const sessionEndHooks = hooks.hooks.SessionEnd.flatMap(entry => entry.hooks);
      const markerHook = sessionEndHooks.find(hook => (String(hook.command).match(LAUNCHER_COMMAND) || [])[1] === 'session:end:marker');

      assert.ok(markerHook, 'SessionEnd should invoke the session:end:marker hook');
      assert.strictEqual(markerHook.async, true, 'SessionEnd marker hook should run async during cleanup');
      assert.ok(Number.isInteger(markerHook.timeout) && markerHook.timeout > 0, 'SessionEnd marker hook should define a timeout');
    })
  )
    passed++;
  else failed++;

  if (
    test('all hook commands use string form for Claude Code schema compatibility', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = JSON.parse(fs.readFileSync(hooksPath, 'utf8'));

      for (const [eventName, hookArray] of Object.entries(hooks.hooks)) {
        for (const entry of hookArray) {
          for (const hook of entry.hooks) {
            assert.strictEqual(typeof hook.command, 'string', `${eventName}/${entry.id || entry.matcher || 'hook'} should use string command form`);
          }
        }
      }
    })
  )
    passed++;
  else failed++;

  if (
    test('hook commands avoid escaped double quotes for Git Bash', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = JSON.parse(fs.readFileSync(hooksPath, 'utf8'));

      for (const [eventName, hookArray] of Object.entries(hooks.hooks)) {
        for (const entry of hookArray) {
          for (const hook of entry.hooks) {
            const commandText = Array.isArray(hook.command) ? hook.command.join(' ') : hook.command;
            assert.ok(!commandText.includes('\\"'), `${eventName}/${entry.id || entry.matcher || 'hook'} should not ship escaped double quotes`);
          }
        }
      }
    })
  )
    passed++;
  else failed++;

  if (
    test('all hook commands use the ecc-hook launcher, node or approved shell wrappers', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = JSON.parse(fs.readFileSync(hooksPath, 'utf8'));

      const checkHooks = hookArray => {
        for (const entry of hookArray) {
          for (const hook of entry.hooks) {
            if (hook.type === 'command') {
              const commandText = Array.isArray(hook.command) ? hook.command.join(' ') : hook.command;
              const commandStart = Array.isArray(hook.command) ? hook.command[0] : hook.command;
              const isNode = commandStart === 'node' || (typeof commandStart === 'string' && commandStart.startsWith('node'));
              const isNpx = commandStart === 'npx' || (typeof commandStart === 'string' && commandStart.startsWith('npx '));
              const isSkillScript = commandText.includes('/skills/') && (/^(bash|sh)\s/.test(commandText) || commandText.includes('/skills/'));
              const isLauncher = LAUNCHER_COMMAND.test(commandText);
              assert.ok(isLauncher || isNode || isNpx || isSkillScript, `Hook command should use node or approved shell wrapper: ${commandText.substring(0, 100)}...`);
            }
          }
        }
      };

      for (const [, hookArray] of Object.entries(hooks.hooks)) {
        checkHooks(hookArray);
      }
    })
  )
    passed++;
  else failed++;

  if (
    test('SessionStart hook uses the launcher without plugin-tree scanning', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = JSON.parse(fs.readFileSync(hooksPath, 'utf8'));
      const sessionStartHook = hooks.hooks.SessionStart?.[0]?.hooks?.[0];

      assert.ok(sessionStartHook, 'Should define a SessionStart hook');
      const commandText = sessionStartHook.command;
      assert.strictEqual(typeof sessionStartHook.command, 'string', 'SessionStart should use string command form for Claude Code compatibility');
      assert.strictEqual(commandText, launcherCommand('session:start'));
      assert.ok(isNativeCommand(commandText), 'SessionStart should run natively in ecc-hook');
      const launcherSrc = fs.readFileSync(path.join(__dirname, '..', '..', 'bin', 'ecc-hook'), 'utf8');
      assert.ok(launcherSrc.includes('CLAUDE_PLUGIN_ROOT'), 'Launcher should export CLAUDE_PLUGIN_ROOT');
      assert.ok(!launcherSrc.includes('find '), 'Should not scan arbitrary plugin paths with find');
      assert.ok(!launcherSrc.includes('head -n 1'), 'Should not pick the first matching plugin path');
    })
  )
    passed++;
  else failed++;
  if (
    test('Stop and SessionEnd hooks route through the lifecycle bootstrap', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = JSON.parse(fs.readFileSync(hooksPath, 'utf8'));
      const stopHooks = (hooks.hooks.Stop || []).flatMap(entry => entry.hooks || []);
      const sessionEndHooks = (hooks.hooks.SessionEnd || []).flatMap(entry => entry.hooks || []);

      for (const hook of [...stopHooks, ...sessionEndHooks]) {
        assert.match(hook.command, LAUNCHER_COMMAND, 'Lifecycle hook should use the launcher');
        if (isNativeCommand(hook.command)) {
          assert.deepStrictEqual(routeOf(hook.command), {}, 'Native lifecycle hook should have no legacy route');
          continue;
        }
        const route = routeOf(hook.command);
        assert.strictEqual(route.kind, 'lifecycle', 'Lifecycle hook should resolve the shared lifecycle bootstrap');
        assert.ok(fs.existsSync(path.join(__dirname, '..', '..', route.script)), `Lifecycle script should exist: ${route.script}`);
        assert.ok(Number.isSafeInteger(Number(route.budget)) && Number(route.budget) > 0, 'Lifecycle hook should carry a positive budget');
      }
    })
  )
    passed++;
  else failed++;
  if (
    test('every hook command maps to a launcher route with an existing script', () => {
      const hooksPath = path.join(__dirname, '..', '..', 'hooks', 'hooks.json');
      const hooks = JSON.parse(fs.readFileSync(hooksPath, 'utf8'));

      const checkHooks = hookArray => {
        for (const entry of hookArray) {
          for (const hook of entry.hooks) {
            assert.match(hook.command, LAUNCHER_COMMAND, `Hook command should use the launcher: ${hook.command}`);
            if (isNativeCommand(hook.command)) {
              continue;
            }
            const route = routeOf(hook.command);
            assert.ok(route.kind, `Launcher id should have a legacy route: ${hook.command}`);
            assert.ok(fs.existsSync(path.join(__dirname, '..', '..', route.script)), `Route script should exist: ${route.script}`);
          }
        }
      };

      for (const [, hookArray] of Object.entries(hooks.hooks)) {
        checkHooks(hookArray);
      }
    })
  )
    passed++;
  else failed++;

  // plugin.json validation
  console.log('\nplugin.json Validation:');

  if (
    test('plugin.json does NOT have explicit hooks declaration', () => {
      // Claude Code automatically loads hooks/hooks.json by convention.
      // Explicitly declaring it in plugin.json causes a duplicate detection error.
      // See: https://github.com/affaan-m/ECC/issues/103
      const pluginPath = path.join(__dirname, '..', '..', '.claude-plugin', 'plugin.json');
      const plugin = JSON.parse(fs.readFileSync(pluginPath, 'utf8'));

      assert.ok(!plugin.hooks, 'plugin.json should NOT have "hooks" field - Claude Code auto-loads hooks/hooks.json');
    })
  )
    passed++;
  else failed++;

  console.log('\nShell wrapper portability:');

  if (
    test('run-with-flags-shell resolves plugin root when CLAUDE_PLUGIN_ROOT is unset', () => {
      const wrapperSource = fs.readFileSync(path.join(scriptsDir, 'run-with-flags-shell.sh'), 'utf8');
      assert.ok(wrapperSource.includes('PLUGIN_ROOT="${CLAUDE_PLUGIN_ROOT:-'), 'Shell wrapper should derive PLUGIN_ROOT from its own script path');
    })
  )
    passed++;
  else failed++;

  if (
    test('continuous-learning shell scripts use resolved Python command instead of hardcoded python3 invocations', () => {
      const observeSource = fs.readFileSync(path.join(__dirname, '..', '..', 'skills', 'continuous-learning-v2', 'hooks', 'observe.sh'), 'utf8');
      const startObserverSource = fs.readFileSync(path.join(__dirname, '..', '..', 'skills', 'continuous-learning-v2', 'agents', 'start-observer.sh'), 'utf8');
      const detectProjectSource = fs.readFileSync(path.join(__dirname, '..', '..', 'skills', 'continuous-learning-v2', 'scripts', 'detect-project.sh'), 'utf8');

      assert.ok(!/python3\s+-c/.test(observeSource), 'observe.sh should not invoke python3 directly');
      assert.ok(!/python3\s+-c/.test(startObserverSource), 'start-observer.sh should not invoke python3 directly');
      assert.ok(observeSource.includes('PYTHON_CMD'), 'observe.sh should resolve Python dynamically');
      assert.ok(startObserverSource.includes('CLV2_PYTHON_CMD'), 'start-observer.sh should reuse detected Python command');
      assert.ok(detectProjectSource.includes('_clv2_resolve_python_cmd'), 'detect-project.sh should provide shared Python resolution');
    })
  )
    passed++;
  else failed++;

  if (
    test('observer-loop uses a configurable max-turn budget with safe default', () => {
      const observerLoopSource = fs.readFileSync(path.join(__dirname, '..', '..', 'skills', 'continuous-learning-v2', 'agents', 'observer-loop.sh'), 'utf8');

      assert.ok(observerLoopSource.includes('ECC_OBSERVER_MAX_TURNS'), 'observer-loop should allow max-turn overrides');
      assert.ok(observerLoopSource.includes('max_turns=$(( analysis_count / 10 ))'), 'observer-loop should auto-scale max_turns from the analysis batch size when no override is set');
      assert.ok(observerLoopSource.includes('if [ "$max_turns" -lt 20 ]; then max_turns=20; fi'), 'observer-loop should clamp the auto-scaled budget to a floor of 20 turns');
      assert.ok(observerLoopSource.includes('if [ "$max_turns" -gt 100 ]; then max_turns=100; fi'), 'observer-loop should clamp the auto-scaled budget to a cap of 100 turns');
      assert.ok(!observerLoopSource.includes('--max-turns 3'), 'observer-loop should not hardcode a 3-turn limit');
      assert.ok(observerLoopSource.includes('ECC_SKIP_OBSERVE=1'), 'observer-loop should suppress observe.sh for automated sessions');
      assert.ok(observerLoopSource.includes('ECC_HOOK_PROFILE=minimal'), 'observer-loop should run automated analysis with the minimal hook profile');
      assert.ok(observerLoopSource.includes('prompt_content="$(cat "$prompt_file" 2>/dev/null || true)"'), 'observer-loop should read prompt_file into memory before claude is spawned');
      assert.ok(observerLoopSource.includes('-p "$prompt_content"'), 'observer-loop should pass in-memory prompt content to claude');
      assert.ok(!observerLoopSource.includes('-p "$(cat "$prompt_file")"'), 'observer-loop should not re-read prompt_file at invocation time');
    })
  )
    passed++;
  else failed++;

  if (
    test('start-observer waits for PID file via poll instead of fixed sleep (#2295)', () => {
      const startObserverSource = fs.readFileSync(path.join(__dirname, '..', '..', 'skills', 'continuous-learning-v2', 'agents', 'start-observer.sh'), 'utf8');

      assert.ok(!/^\s*sleep 2\s*$/m.test(startObserverSource), 'start-observer.sh should not use the fixed `sleep 2` wait after spawning the observer loop');
      assert.ok(/\bseq 1 \d+\b/.test(startObserverSource), 'start-observer.sh should bound PID-file polling to a finite iteration count');
      assert.ok(/\[ -f "\$PID_FILE" \] && break/.test(startObserverSource), 'start-observer.sh should exit polling as soon as $PID_FILE appears');
      assert.ok(/sleep 0\.\d+/.test(startObserverSource), 'start-observer.sh should poll at sub-second intervals so healthy startups do not pay multi-second latency');
    })
  )
    passed++;
  else failed++;

  if (
    test('observer scripts only call homunculus resolvers the shared lib defines (#2452)', () => {
      const skillRoot = path.join(__dirname, '..', '..', 'skills', 'continuous-learning-v2');
      const libSource = fs.readFileSync(path.join(skillRoot, 'scripts', 'lib', 'homunculus-dir.sh'), 'utf8');
      const definedResolvers = new Set([...libSource.matchAll(/^([A-Za-z_][A-Za-z0-9_]*_resolve_homunculus_dir)\(\)/gm)].map((m) => m[1]));
      assert.ok(definedResolvers.size > 0, 'homunculus-dir.sh should define a homunculus resolver function');

      const callers = [
        ['agents', 'start-observer.sh'],
        ['hooks', 'observe.sh'],
        ['scripts', 'detect-project.sh'],
        ['scripts', 'migrate-homunculus.sh']
      ];
      for (const rel of callers) {
        const callerSource = fs.readFileSync(path.join(skillRoot, ...rel), 'utf8');
        for (const match of callerSource.matchAll(/([A-Za-z_][A-Za-z0-9_]*_resolve_homunculus_dir)\b/g)) {
          assert.ok(definedResolvers.has(match[1]), `${rel.join('/')} calls ${match[1]}, which homunculus-dir.sh does not define (stale name breaks daemon boot under set -e)`);
        }
      }
    })
  )
    passed++;
  else failed++;

  if (
    test('observer-loop closes stdin on the backgrounded claude analysis call (#2452)', () => {
      const observerLoopSource = fs.readFileSync(path.join(__dirname, '..', '..', 'skills', 'continuous-learning-v2', 'agents', 'observer-loop.sh'), 'utf8');

      assert.ok(observerLoopSource.includes('-p "$prompt_content" < /dev/null'), 'observer-loop should close stdin on the backgrounded claude call so Git Bash children do not hang on inherited stdin and exit 1');
    })
  )
    passed++;
  else failed++;

  if (SKIP_BASH) {
    console.log('  ⊘ detect-project exports the resolved Python command (skipped on Windows)');
    passed++;
  } else if (
    await asyncTest('detect-project exports the resolved Python command for downstream scripts', async () => {
      const detectProjectPath = path.join(__dirname, '..', '..', 'skills', 'continuous-learning-v2', 'scripts', 'detect-project.sh');
      const shellCommand = [`source "${toBashPath(detectProjectPath)}" >/dev/null 2>&1`, 'printf "%s\\n" "${CLV2_PYTHON_CMD:-}"'].join('; ');

      const shell = process.platform === 'win32' ? 'bash' : 'bash';
      const proc = spawn(shell, ['-lc', shellCommand], {
        env: { ...process.env, ...ISOLATED_HOME_ENV },
        stdio: ['ignore', 'pipe', 'pipe']
      });

      let stdout = '';
      let stderr = '';
      proc.stdout.on('data', data => (stdout += data));
      proc.stderr.on('data', data => (stderr += data));

      const code = await new Promise((resolve, reject) => {
        proc.on('close', resolve);
        proc.on('error', reject);
      });

      assert.strictEqual(code, 0, `detect-project.sh should source cleanly, stderr: ${stderr}`);
      assert.ok(stdout.trim().length > 0, 'CLV2_PYTHON_CMD should export a resolved interpreter path');
    })
  )
    passed++;
  else failed++;

  if (SKIP_BASH) {
    console.log('  ⊘ detect-project writes project metadata (skipped on Windows)');
    passed++;
  } else if (
    await asyncTest('detect-project writes project metadata to the registry and project directory', async () => {
      const testRoot = createTestDir();
      const homeDir = path.join(testRoot, 'home');
      const repoDir = path.join(testRoot, 'repo');
      const detectProjectPath = path.join(__dirname, '..', '..', 'skills', 'continuous-learning-v2', 'scripts', 'detect-project.sh');

      try {
        fs.mkdirSync(homeDir, { recursive: true });
        fs.mkdirSync(repoDir, { recursive: true });
        spawnSync('git', ['init'], { cwd: repoDir, stdio: 'ignore' });
        spawnSync('git', ['remote', 'add', 'origin', 'https://github.com/example/ecc-test.git'], { cwd: repoDir, stdio: 'ignore' });

        const shellCommand = [`cd "${toBashPath(repoDir)}"`, `source "${toBashPath(detectProjectPath)}" >/dev/null 2>&1`, 'printf "%s\\n" "$PROJECT_ID"', 'printf "%s\\n" "$PROJECT_DIR"'].join('; ');

        const proc = spawn('bash', ['-lc', shellCommand], {
          env: {
            ...process.env,
            HOME: homeDir,
            USERPROFILE: homeDir,
            CLAUDE_PROJECT_DIR: ''
          },
          stdio: ['ignore', 'pipe', 'pipe']
        });

        let stdout = '';
        let stderr = '';
        proc.stdout.on('data', data => (stdout += data));
        proc.stderr.on('data', data => (stderr += data));

        const code = await new Promise((resolve, reject) => {
          proc.on('close', resolve);
          proc.on('error', reject);
        });

        assert.strictEqual(code, 0, `detect-project should source cleanly, stderr: ${stderr}`);

        const [projectId, projectDir] = stdout.trim().split(/\r?\n/);
        const registryPath = path.join(homeDir, '.local', 'share', 'ecc-homunculus', 'projects.json');
        const expectedProjectDir = path.join(homeDir, '.local', 'share', 'ecc-homunculus', 'projects', projectId);
        const projectMetadataPath = path.join(expectedProjectDir, 'project.json');

        assert.ok(projectId, 'detect-project should emit a project id');
        assert.ok(projectDir, 'detect-project should emit a project directory');
        assert.ok(fs.existsSync(registryPath), 'projects.json should be created');
        assert.ok(fs.existsSync(projectMetadataPath), 'project.json should be written in the project directory');

        const registry = JSON.parse(fs.readFileSync(registryPath, 'utf8'));
        const metadata = JSON.parse(fs.readFileSync(projectMetadataPath, 'utf8'));
        const comparableMetadataRoot = normalizeComparablePath(metadata.root);
        const comparableRepoDir = normalizeComparablePath(repoDir);
        const comparableProjectDir = normalizeComparablePath(projectDir);
        const comparableExpectedProjectDir = normalizeComparablePath(expectedProjectDir);

        assert.ok(registry[projectId], 'registry should contain the detected project');
        assert.strictEqual(metadata.id, projectId, 'project.json should include the detected id');
        assert.strictEqual(metadata.name, path.basename(repoDir), 'project.json should include the repo name');
        assert.strictEqual(comparableMetadataRoot, comparableRepoDir, `project.json should include the repo root (expected ${comparableRepoDir}, got ${comparableMetadataRoot})`);
        assert.strictEqual(metadata.remote, 'https://github.com/example/ecc-test.git', 'project.json should include the sanitized remote');
        assert.ok(metadata.created_at, 'project.json should include created_at');
        assert.ok(metadata.last_seen, 'project.json should include last_seen');
        assert.strictEqual(
          comparableProjectDir,
          comparableExpectedProjectDir,
          `PROJECT_DIR should point at the project storage directory (expected ${comparableExpectedProjectDir}, got ${comparableProjectDir})`
        );
      } finally {
        cleanupTestDir(testRoot);
      }
    })
  )
    passed++;
  else failed++;

  if (SKIP_BASH) {
    console.log('  ⊘ observe.sh falls back to legacy output fields (skipped on Windows)');
    passed++;
  } else if (
    await asyncTest('observe.sh falls back to legacy output fields when tool_response is null', async () => {
      const homeDir = createTestDir();
      const projectDir = createTestDir();
      const observePath = path.join(__dirname, '..', '..', 'skills', 'continuous-learning-v2', 'hooks', 'observe.sh');
      const payload = JSON.stringify({
        tool_name: 'Bash',
        tool_input: { command: 'echo hello' },
        tool_response: null,
        tool_output: 'legacy output',
        session_id: 'session-123',
        cwd: projectDir
      });

      try {
        const result = await runShellScript(
          observePath,
          ['post'],
          payload,
          {
            HOME: homeDir,
            USERPROFILE: homeDir,
            CLAUDE_PROJECT_DIR: projectDir
          },
          projectDir
        );

        assert.strictEqual(result.code, 0, `observe.sh should exit successfully, stderr: ${result.stderr}`);

        const homunculusDir = path.join(homeDir, '.local', 'share', 'ecc-homunculus');
        const projectsDir = path.join(homunculusDir, 'projects');
        assert.ok(!fs.existsSync(projectsDir) || fs.readdirSync(projectsDir).length === 0, 'observe.sh should not create a project-scoped directory for a non-git cwd');

        const observationsPath = path.join(homunculusDir, 'observations.jsonl');
        const observations = fs.readFileSync(observationsPath, 'utf8').trim().split('\n').filter(Boolean);
        assert.ok(observations.length > 0, 'observe.sh should append at least one observation');

        const observation = JSON.parse(observations[0]);
        assert.strictEqual(observation.output, 'legacy output', 'observe.sh should fall back to legacy tool_output when tool_response is null');
      } finally {
        cleanupTestDir(homeDir);
        cleanupTestDir(projectDir);
      }
    })
  )
    passed++;
  else failed++;

  if (SKIP_BASH) {
    console.log('  \u2298 observe.sh skips non-cli entrypoints (skipped on Windows)');
    passed++;
  } else if (
    await asyncTest('observe.sh skips non-cli entrypoints before project detection side effects', async () => {
      await assertObserveSkipBeforeProjectDetection({
        name: 'non-cli entrypoint',
        env: { CLAUDE_CODE_ENTRYPOINT: 'mcp' }
      });
    })
  )
    passed++;
  else failed++;

  if (SKIP_BASH) {
    console.log('  ⊘ observe.sh skips minimal hook profile (skipped on Windows)');
    passed++;
  } else if (
    await asyncTest('observe.sh skips minimal hook profile before project detection side effects', async () => {
      await assertObserveSkipBeforeProjectDetection({
        name: 'minimal hook profile',
        env: { CLAUDE_CODE_ENTRYPOINT: 'cli', ECC_HOOK_PROFILE: 'minimal' }
      });
    })
  )
    passed++;
  else failed++;

  if (SKIP_BASH) {
    console.log('  ⊘ observe.sh skips cooperative skip env (skipped on Windows)');
    passed++;
  } else if (
    await asyncTest('observe.sh skips cooperative skip env before project detection side effects', async () => {
      await assertObserveSkipBeforeProjectDetection({
        name: 'cooperative skip env',
        env: { CLAUDE_CODE_ENTRYPOINT: 'cli', ECC_SKIP_OBSERVE: '1' }
      });
    })
  )
    passed++;
  else failed++;

  if (SKIP_BASH) {
    console.log('  ⊘ observe.sh skips subagent payloads (skipped on Windows)');
    passed++;
  } else if (
    await asyncTest('observe.sh skips subagent payloads before project detection side effects', async () => {
      await assertObserveSkipBeforeProjectDetection({
        name: 'subagent payload',
        env: { CLAUDE_CODE_ENTRYPOINT: 'cli' },
        payload: { agent_id: 'agent-123' }
      });
    })
  )
    passed++;
  else failed++;

  if (SKIP_BASH) {
    console.log('  ⊘ observe.sh skips configured observer-session paths (skipped on Windows)');
    passed++;
  } else if (
    await asyncTest('observe.sh skips configured observer-session paths before project detection side effects', async () => {
      await assertObserveSkipBeforeProjectDetection({
        name: 'cwd skip path',
        env: {
          CLAUDE_CODE_ENTRYPOINT: 'cli',
          ECC_OBSERVE_SKIP_PATHS: ' observer-sessions , .claude-mem '
        },
        cwdSuffix: path.join('observer-sessions', 'worker')
      });
    })
  )
    passed++;
  else failed++;

  console.log('\nRound 29: run-all.js test runner improvements:');

  if (
    await asyncTest('test runner uses spawnSync to capture stderr on success', async () => {
      const runAllSource = fs.readFileSync(path.join(__dirname, '..', 'run-all.js'), 'utf8');
      assert.ok(runAllSource.includes('spawnSync'), 'Should use spawnSync instead of execSync');
      assert.ok(!runAllSource.includes('execSync'), 'Should not use execSync');
      // Verify it shows stderr
      assert.ok(runAllSource.includes('stderr'), 'Should handle stderr output');
      assert.ok(runAllSource.includes('result.status !== 0'), 'Should treat non-zero child exits as failures');
    })
  )
    passed++;
  else failed++;

  if (
    await asyncTest('test runner discovers nested tests via tests/**/*.test.js glob', async () => {
      const testRoot = createTestDir();
      const testsDir = path.join(testRoot, 'tests');
      const nestedDir = path.join(testsDir, 'nested');
      fs.mkdirSync(nestedDir, { recursive: true });

      fs.writeFileSync(path.join(testsDir, 'top.test.js'), "console.log('Passed: 1\\nFailed: 0');\n");
      fs.writeFileSync(path.join(nestedDir, 'deep.test.js'), "console.log('Passed: 2\\nFailed: 0');\n");
      fs.writeFileSync(path.join(nestedDir, 'ignore.js'), "console.log('Passed: 999\\nFailed: 999');\n");

      try {
        const result = runPatchedRunAll(testRoot);
        assert.strictEqual(result.code, 0, `run-all wrapper should succeed, stderr: ${result.stderr}`);
        assert.ok(result.stdout.includes('Running top.test.js'), 'Should run the top-level test');
        assert.ok(result.stdout.includes('Running nested/deep.test.js'), 'Should run nested .test.js files');
        assert.ok(!result.stdout.includes('ignore.js'), 'Should ignore non-.test.js files');
        assert.ok(result.stdout.includes('Total Tests:    3'), `Should aggregate nested test totals, got: ${result.stdout}`);
      } finally {
        cleanupTestDir(testRoot);
      }
    })
  )
    passed++;
  else failed++;

  console.log('\nRound 90: readStdinJson (timeout fires when stdin stays open):');

  if (
    await asyncTest('readStdinJson resolves with {} when stdin never closes (timeout fires, no data)', async () => {
      // utils.js line 215: setTimeout fires because stdin 'end' never arrives.
      // Line 225: data.trim() is empty → resolves with {}.
      // Exercises: removeAllListeners, process.stdin.unref(), and the empty-data timeout resolution.
      const script = 'const u=require("./scripts/lib/utils");u.readStdinJson({timeoutMs:100}).then(d=>{process.stdout.write(JSON.stringify(d));process.exit(0)})';
      return new Promise((resolve, reject) => {
        const child = spawn('node', ['-e', script], {
          cwd: path.resolve(__dirname, '..', '..'),
          stdio: ['pipe', 'pipe', 'pipe']
        });
        // Don't write anything or close stdin — force the timeout to fire
        let stdout = '';
        child.stdout.on('data', d => (stdout += d));
        const timer = setTimeout(() => {
          child.kill();
          reject(new Error('Test timed out'));
        }, 5000);
        child.on('close', code => {
          clearTimeout(timer);
          try {
            assert.strictEqual(code, 0, 'Should exit 0 via timeout resolution');
            const parsed = JSON.parse(stdout);
            assert.deepStrictEqual(parsed, {}, 'Should resolve with {} when no data received before timeout');
            resolve();
          } catch (err) {
            reject(err);
          }
        });
      });
    })
  )
    passed++;
  else failed++;

  if (
    await asyncTest('readStdinJson resolves with {} when timeout fires with invalid partial JSON', async () => {
      // utils.js lines 224-228: setTimeout fires, data.trim() is non-empty,
      // JSON.parse(data) throws → catch at line 226 resolves with {}.
      const script = 'const u=require("./scripts/lib/utils");u.readStdinJson({timeoutMs:100}).then(d=>{process.stdout.write(JSON.stringify(d));process.exit(0)})';
      return new Promise((resolve, reject) => {
        const child = spawn('node', ['-e', script], {
          cwd: path.resolve(__dirname, '..', '..'),
          stdio: ['pipe', 'pipe', 'pipe']
        });
        // Write partial invalid JSON but don't close stdin — timeout fires with unparseable data
        child.stdin.write('{"incomplete":');
        let stdout = '';
        child.stdout.on('data', d => (stdout += d));
        const timer = setTimeout(() => {
          child.kill();
          reject(new Error('Test timed out'));
        }, 5000);
        child.on('close', code => {
          clearTimeout(timer);
          try {
            assert.strictEqual(code, 0, 'Should exit 0 via timeout resolution');
            const parsed = JSON.parse(stdout);
            assert.deepStrictEqual(parsed, {}, 'Should resolve with {} when partial JSON cannot be parsed');
            resolve();
          } catch (err) {
            reject(err);
          }
        });
      });
    })
  )
    passed++;
  else failed++;

  // Summary
  console.log('\n=== Test Results ===');
  console.log(`Passed: ${passed}`);
  console.log(`Failed: ${failed}`);
  console.log(`Total:  ${passed + failed}\n`);

  process.exit(failed > 0 ? 1 : 0);
}

runTests();
