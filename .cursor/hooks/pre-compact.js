#!/usr/bin/env node
const { readStdin, runNativeHook, transformToClaude, hookEnabled } = require('./adapter');
readStdin().then(raw => {
  try {
    const claudeInput = JSON.parse(raw || '{}');
    if (hookEnabled('pre:compact', ['standard', 'strict'])) {
      runNativeHook('pre:compact', transformToClaude(claudeInput));
    }
  } catch {
    // PreCompact is advisory; malformed payloads fail open.
  }
  process.stdout.write(raw);
}).catch(() => process.exit(0));
