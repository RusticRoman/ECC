#!/usr/bin/env node
const { readStdin, runNativeHook, transformToClaude, hookEnabled } = require('./adapter');
readStdin().then(raw => {
  const input = JSON.parse(raw || '{}');
  const claudeInput = transformToClaude(input);
  if (hookEnabled('session:end:marker', ['minimal', 'standard', 'strict'])) {
    runNativeHook('session:end:marker', claudeInput);
  }
  process.stdout.write(raw);
}).catch(() => process.exit(0));
