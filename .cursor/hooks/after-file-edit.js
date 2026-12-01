#!/usr/bin/env node
const { hookEnabled, readStdin, runNativeHook, transformToClaude } = require('./adapter');
readStdin().then(raw => {
  try {
    const input = JSON.parse(raw);
    const claudeInput = transformToClaude(input, {
      tool_input: { file_path: input.file_path || input.path || input.file || '' }
    });
    const claudeStr = JSON.stringify(claudeInput);

    // Accumulate edited paths for batch format+typecheck at stop time.
    if (hookEnabled('post:edit:accumulator', ['standard', 'strict'])) {
      runNativeHook('post:edit:accumulator', claudeStr);
    }
    if (hookEnabled('post:edit:console-warn', ['standard', 'strict'])) {
      runNativeHook('post:edit:console-warn', claudeStr, { forwardStderr: true });
    }
    if (hookEnabled('post:edit:design-quality-check', ['standard', 'strict'])) {
      runNativeHook('post:edit:design-quality-check', claudeStr, { forwardStderr: true });
    }
  } catch {
    // Cursor post-event hooks fail open on malformed or partial payloads.
  }
  process.stdout.write(raw);
}).catch(() => process.exit(0));
