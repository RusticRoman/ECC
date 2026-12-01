use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::common::js::Json;
use crate::node_fallback::run_command;
use crate::output::write_stderr;
use crate::Env;

const BATCH_TIMEOUT: Duration = Duration::from_secs(30);
const SHIM: &str = r#"
const path = require('path');
const root = process.argv[1];
const { calls, options } = JSON.parse(process.argv[2]);
const has = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
const normalize = output => {
  if (typeof output === 'string' || Buffer.isBuffer(output)) return { stdout: String(output), stderr: '', exitCode: 0 };
  if (!output || typeof output !== 'object') return { stdout: null, stderr: '', exitCode: 0 };
  let stdout = null;
  if (has(output, 'stdout')) stdout = String(output.stdout ?? '');
  else if (has(output, 'output')) stdout = String(output.output ?? '');
  else if (has(output, 'additionalContext')) stdout = JSON.stringify({ hookSpecificOutput: { hookEventName: 'PostToolUse', additionalContext: String(output.additionalContext ?? '') } });
  return { stdout, stderr: typeof output.stderr === 'string' ? output.stderr : '', exitCode: Number.isInteger(output.exitCode) ? output.exitCode : 0 };
};
const chunks = [];
process.stdin.on('data', chunk => chunks.push(chunk));
process.stdin.on('end', () => {
  const raw = Buffer.concat(chunks).toString('utf8');
  const results = calls.map(call => {
    try {
      const scriptPath = path.join(root, call.module);
      const hook = require(scriptPath);
      const output = call.mode
        ? hook.run(raw, call.mode)
        : hook.run(raw, { ...options, hookId: call.id, pluginRoot: root, scriptPath, cwd: process.cwd(), env: process.env });
      return normalize(output);
    } catch (error) {
      return { error: String(error && error.message) };
    }
  });
  process.stdout.write('\n' + JSON.stringify(results));
});
"#;

pub struct JsCall<'a> {
    pub id: &'a str,
    pub module: &'a str,
    pub mode: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JsOutcome {
    Done {
        stdout: Option<String>,
        stderr: String,
        exit_code: i32,
    },
    Failed(String),
}

fn outcome(value: &Json) -> JsOutcome {
    if let Some(error) = value.get("error") {
        return JsOutcome::Failed(error.to_js_string());
    }
    JsOutcome::Done {
        stdout: value
            .get("stdout")
            .and_then(Json::as_str)
            .map(str::to_string),
        stderr: value
            .get("stderr")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_string(),
        exit_code: value.get("exitCode").and_then(Json::as_num).unwrap_or(0.0) as i32,
    }
}

pub fn run_batch(
    plugin_root: &Path,
    raw: &str,
    calls: &[JsCall],
    options: Vec<(&str, Json)>,
    env: &Env,
) -> Vec<JsOutcome> {
    if calls.is_empty() {
        return Vec::new();
    }
    let spec = Json::Obj(vec![
        (
            "calls".to_string(),
            Json::Arr(
                calls
                    .iter()
                    .map(|c| {
                        Json::Obj(vec![
                            ("id".to_string(), Json::Str(c.id.to_string())),
                            ("module".to_string(), Json::Str(c.module.to_string())),
                            (
                                "mode".to_string(),
                                c.mode.map_or(Json::Null, |m| Json::Str(m.to_string())),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "options".to_string(),
            Json::Obj(
                options
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
            ),
        ),
    ]);
    let mut command = Command::new("node");
    command
        .arg("-e")
        .arg(SHIM)
        .arg(plugin_root)
        .arg(spec.stringify())
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let result = run_command(command, "node", raw.as_bytes(), Some(BATCH_TIMEOUT));
    write_stderr(&String::from_utf8_lossy(&result.stderr));
    let stdout = String::from_utf8_lossy(&result.stdout);
    let parsed = stdout.rsplit('\n').next().and_then(Json::parse);
    match parsed {
        Some(Json::Arr(items)) if items.len() == calls.len() => items.iter().map(outcome).collect(),
        _ => {
            let reason = result
                .failure_reason("terminated by signal ")
                .unwrap_or_else(|| "node returned no result".to_string());
            calls
                .iter()
                .map(|_| JsOutcome::Failed(reason.clone()))
                .collect()
        }
    }
}
