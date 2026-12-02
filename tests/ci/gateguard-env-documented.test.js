/** #2573: every GATEGUARD_* variable the native gate reads is documented in skills/gateguard/SKILL.md, and no documented one is stale. */

'use strict';

const assert = require('assert');
const fs = require('fs');
const path = require('path');

const repoRoot = path.join(__dirname, '..', '..');
const crateSrc = path.join(repoRoot, 'crates', 'ecc-hook', 'src');
const gateSources = [path.join(crateSrc, 'dispatch.rs'), path.join(crateSrc, 'hooks', 'gateguard_fact_force')];
const skillPath = path.join(repoRoot, 'skills', 'gateguard', 'SKILL.md');

let passed = 0;
let failed = 0;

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

function rustFiles(entry) {
  if (!fs.existsSync(entry)) return [];
  if (fs.statSync(entry).isFile()) return entry.endsWith('.rs') ? [entry] : [];
  return fs.readdirSync(entry).sort().flatMap(name => rustFiles(path.join(entry, name)));
}

function readGateguardEnvNames(source) {
  const names = new Set();
  for (const line of source.split('\n')) {
    if (/^\s*\/\//.test(line)) continue;
    for (const match of line.matchAll(/"(GATEGUARD_[A-Z0-9_]+)"/g)) names.add(match[1]);
  }
  return names;
}

const files = gateSources.flatMap(rustFiles);
const gateSource = files.map(file => fs.readFileSync(file, 'utf8')).join('\n');
const skillDoc = fs.existsSync(skillPath) ? fs.readFileSync(skillPath, 'utf8') : '';
const envNames = readGateguardEnvNames(gateSource);

console.log('\n=== Testing GATEGUARD_* env documentation ===\n');

if (test('gate sources and skill doc both exist', () => {
  assert.ok(files.length > 0, `no Rust sources under ${gateSources.join(', ')}`);
  assert.ok(skillDoc, `missing ${skillPath}`);
})) passed++; else failed++;

if (test('the gate reads at least one GATEGUARD_* variable', () => {
  assert.ok(envNames.size > 0, 'no GATEGUARD_* env reads found - has the gate moved?');
})) passed++; else failed++;

if (test('every GATEGUARD_* variable the gate reads is documented', () => {
  const undocumented = [...envNames].filter(name => !skillDoc.includes(name)).sort();
  assert.deepStrictEqual(undocumented, [], `undocumented in skills/gateguard/SKILL.md: ${undocumented.join(', ')}`);
})) passed++; else failed++;

if (test('the documented knobs are the ones the gate actually reads', () => {
  const documented = [...new Set(skillDoc.match(/GATEGUARD_[A-Z0-9_]+/g) || [])];
  const stale = documented.filter(name => !envNames.has(name)).sort();
  assert.deepStrictEqual(stale, [], `documented but unread by the gate: ${stale.join(', ')}`);
})) passed++; else failed++;

if (test('only whole-literal names in code count as reads', () => {
  const fixture = [
    'let a = env.get("GATEGUARD_REAL_ONE");',
    '    "GATEGUARD_REAL_TWO",',
    '// env.get("GATEGUARD_IN_COMMENT")',
    'const HINT: &str = "set GATEGUARD_IN_MESSAGE=1";',
    'const GATEGUARD_HOOKS: [&str; 3] = [];'
  ].join('\n');
  assert.deepStrictEqual([...readGateguardEnvNames(fixture)].sort(), ['GATEGUARD_REAL_ONE', 'GATEGUARD_REAL_TWO']);
})) passed++; else failed++;

console.log(`\nPassed: ${passed}`);
console.log(`Failed: ${failed}\n`);

if (failed > 0) {
  process.exit(1);
}
