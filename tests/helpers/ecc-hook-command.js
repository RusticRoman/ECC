'use strict';

const PLACEHOLDER = '${CLAUDE_PLUGIN_ROOT}';

function launcherCommand(hookId, root = PLACEHOLDER) {
  return `[ -x "${root}/bin/ecc-hook" ] && exec "${root}/bin/ecc-hook" ${hookId}; echo "[ecc-hook] ECC plugin root unavailable; skipping hook" >&2`;
}

const LAUNCHER_COMMAND = /^\[ -x "\$\{CLAUDE_PLUGIN_ROOT\}\/bin\/ecc-hook" \] && exec "\$\{CLAUDE_PLUGIN_ROOT\}\/bin\/ecc-hook" ([a-z0-9:-]+); echo "\[ecc-hook\] ECC plugin root unavailable; skipping hook" >&2$/;

module.exports = { LAUNCHER_COMMAND, launcherCommand };
