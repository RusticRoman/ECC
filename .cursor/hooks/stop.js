#!/usr/bin/env node
const {
  createStopFormatTypecheckOptions,
  hookEnabled,
  readStdin,
  runNativeHook,
  transformToClaude,
} = require('./adapter');
readStdin().then(raw => {
  const input = JSON.parse(raw || '{}');
  const claudeInput = transformToClaude(input);
  const sharedOptions = {
    env: claudeInput.session_id
      ? { CLAUDE_SESSION_ID: claudeInput.session_id }
      : {},
  };

  if (hookEnabled('stop:session-end', ['minimal', 'standard', 'strict'])) {
    runNativeHook('stop:session-end', claudeInput, sharedOptions);
  }
  if (hookEnabled('stop:evaluate-session', ['minimal', 'standard', 'strict'])) {
    runNativeHook('stop:evaluate-session', claudeInput, sharedOptions);
  }
  if (hookEnabled('stop:cost-tracker', ['minimal', 'standard', 'strict'])) {
    runNativeHook('stop:cost-tracker', claudeInput, sharedOptions);
  }
  if (hookEnabled('stop:format-typecheck', ['standard', 'strict'])) {
    runNativeHook(
      'stop:format-typecheck',
      claudeInput,
      createStopFormatTypecheckOptions(sharedOptions.env)
    );
  }
  if (hookEnabled('stop:check-console-log', ['standard', 'strict'])) {
    runNativeHook('stop:check-console-log', claudeInput, {
      ...sharedOptions,
      forwardStderr: true,
    });
  }

  process.stdout.write(raw);
}).catch(() => process.exit(0));
