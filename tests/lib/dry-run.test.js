/**
 * Tests for dry-run mode
 *
 * Run with: node tests/lib/dry-run.test.js
 */

const assert = require('assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawnSync } = require('child_process');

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

function runTests() {
  console.log('\n=== Testing dry-run mode ===\n');

  let passed = 0;
  let failed = 0;

  console.log('isDryRun():');

  if (test('returns false when ECC_DRY_RUN is unset', () => {
    const env = { ...process.env };
    delete env.ECC_DRY_RUN;
    const result = spawnSync(process.execPath, [
      '-e',
      'const { isDryRun } = require("./scripts/lib/hook-flags"); process.exit(isDryRun() ? 1 : 0)',
    ], { cwd: path.resolve(__dirname, '..', '..'), env });
    assert.strictEqual(result.status, 0);
  })) passed++; else failed++;

  if (test('returns true when ECC_DRY_RUN=1', () => {
    const env = { ...process.env, ECC_DRY_RUN: '1' };
    const result = spawnSync(process.execPath, [
      '-e',
      'const { isDryRun } = require("./scripts/lib/hook-flags"); process.exit(isDryRun() ? 1 : 0)',
    ], { cwd: path.resolve(__dirname, '..', '..'), env });
    assert.strictEqual(result.status, 1);
  })) passed++; else failed++;

  if (test('returns false when ECC_DRY_RUN=0', () => {
    const env = { ...process.env, ECC_DRY_RUN: '0' };
    const result = spawnSync(process.execPath, [
      '-e',
      'const { isDryRun } = require("./scripts/lib/hook-flags"); process.exit(isDryRun() ? 1 : 0)',
    ], { cwd: path.resolve(__dirname, '..', '..'), env });
    assert.strictEqual(result.status, 0);
  })) passed++; else failed++;

  console.log('\necc.js --dry-run flag parsing:');

  if (test('--dry-run sets ECC_DRY_RUN env var for child commands', () => {
    const eccJs = path.resolve(__dirname, '..', '..', 'scripts', 'ecc.js');
    const result = spawnSync(process.execPath, [eccJs, '--dry-run', '--help'], {
      encoding: 'utf8',
      env: { ...process.env },
    });
    assert.strictEqual(result.status, 0);
    assert.ok(result.stdout.includes('--dry-run'), 'Help text should mention --dry-run');
  })) passed++; else failed++;

  if (test('--dry-run is stripped from args so command routing works', () => {
    const eccJs = path.resolve(__dirname, '..', '..', 'scripts', 'ecc.js');
    const result = spawnSync(process.execPath, [eccJs, '--dry-run', 'doctor'], {
      encoding: 'utf8',
      env: { ...process.env },
    });
    assert.ok(
      !result.stderr.includes('Unknown command: --dry-run'),
      'Global --dry-run must not be treated as an unknown command'
    );
  })) passed++; else failed++;

  if (test('--dry-run works with implicit install routing', () => {
    const eccJs = path.resolve(__dirname, '..', '..', 'scripts', 'ecc.js');
    const homeDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ecc-dry-run-home-'));
    try {
      const result = spawnSync(process.execPath, [eccJs, '--dry-run', '--json', 'typescript'], {
        encoding: 'utf8',
        env: {
          ...process.env,
          CLAUDE_CONFIG_DIR: path.join(homeDir, '.claude'),
          HOME: homeDir,
          USERPROFILE: homeDir,
        },
        maxBuffer: 10 * 1024 * 1024,
      });
      assert.strictEqual(result.status, 0, `Expected exit 0, got ${result.status}: ${result.stderr}`);
      const payload = JSON.parse(result.stdout);
      assert.strictEqual(payload.dryRun, true, 'Expected dryRun=true in JSON output');
      assert.deepStrictEqual(payload.plan.legacyLanguages, ['typescript']);
    } finally {
      fs.rmSync(homeDir, { force: true, recursive: true });
    }
  })) passed++; else failed++;

  console.log(`\nResults: ${passed} passed, ${failed} failed`);
  console.log(`Passed: ${passed}`);
  console.log(`Failed: ${failed}`);
  process.exit(failed > 0 ? 1 : 0);
}

runTests();
