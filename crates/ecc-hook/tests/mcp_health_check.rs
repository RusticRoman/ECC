mod support;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use support::{temp_dir, Run};

const PRE: &str = "pre:mcp-health-check";
const POST: &str = "post:mcp-health-check";
const KEEP_ALIVE: &str = "setInterval(() => {}, 1000);\n";

fn node() -> String {
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("node"))
        .find(|candidate| candidate.is_file())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "node".to_string())
}

fn write(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, body).unwrap();
}

fn write_json(path: &Path, value: &Value) {
    write(path, &serde_json::to_string_pretty(value).unwrap());
}

fn read_state(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn command_config(script: &Path) -> Value {
    json!({ "command": node(), "args": [script.display().to_string()] })
}

fn quoted(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|p| serde_json::to_string(p).unwrap())
        .collect::<Vec<_>>()
        .join(" ")
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn run_hook(id: &str, raw: &str, cwd: &Path, env: &[(&str, &str)]) -> Run {
    support::run_hook(id, raw.as_bytes(), cwd, &cwd.join("home"), env)
}

fn run(id: &str, input: &Value, cwd: &Path, env: &[(&str, &str)]) -> Run {
    run_hook(id, &input.to_string(), cwd, env)
}

struct Fixture {
    dir: PathBuf,
    config: PathBuf,
    state: PathBuf,
    marker: PathBuf,
    healthy: Value,
    failing: Value,
}

impl Fixture {
    fn new() -> Self {
        let dir = temp_dir("mcp-cache");
        let marker = dir.join("probes.txt");
        let server = dir.join("healthy.js");
        write(
            &server,
            &format!(
                "require('fs').appendFileSync({}, 'probe\\n'); {KEEP_ALIVE}",
                serde_json::to_string(&marker.display().to_string()).unwrap()
            ),
        );
        Fixture {
            config: dir.join("config.json"),
            state: dir.join("state.json"),
            healthy: json!({ "mcpServers": { "shared": command_config(&server) } }),
            failing: json!({ "mcpServers": { "shared": { "command": "ecc-nonexistent-test-server", "args": [] } } }),
            marker,
            dir,
        }
    }

    fn run_in(&self, cwd: &Path, env: &[(&str, &str)]) -> Run {
        let config = self.config.display().to_string();
        let state = self.state.display().to_string();
        let mut merged = vec![
            ("CLAUDE_HOOK_EVENT_NAME", "PreToolUse"),
            ("ECC_MCP_CONFIG_PATH", config.as_str()),
            ("ECC_MCP_HEALTH_STATE_PATH", state.as_str()),
            ("ECC_MCP_HEALTH_TIMEOUT_MS", "1000"),
        ];
        merged.extend_from_slice(env);
        let input = json!({ "tool_name": "mcp__shared__ping", "tool_input": {}, "error": "503 Service Unavailable" });
        let id = if env.contains(&("CLAUDE_HOOK_EVENT_NAME", "PostToolUseFailure")) {
            POST
        } else {
            PRE
        };
        run(id, &input, cwd, &merged)
    }

    fn run(&self, env: &[(&str, &str)]) -> Run {
        self.run_in(&self.dir, env)
    }

    fn entry(&self) -> Value {
        read_state(&self.state)["servers"]["shared"].clone()
    }

    fn other(&self, name: &str, value: &Value) -> String {
        let path = self.dir.join(name);
        write_json(&path, value);
        path.display().to_string()
    }
}

struct Simple {
    dir: PathBuf,
    config: String,
    state: PathBuf,
    state_text: String,
}

impl Simple {
    fn new() -> Self {
        let dir = temp_dir("mcp-health");
        let config = dir.join("claude.json");
        let state = dir.join("mcp-health.json");
        Simple {
            config: config.display().to_string(),
            state_text: state.display().to_string(),
            state,
            dir,
        }
    }

    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.dir.join(name);
        write(&path, body);
        path
    }

    fn pre(&self, tool: &str, extra: &[(&str, &str)]) -> Run {
        let mut env = vec![
            ("CLAUDE_HOOK_EVENT_NAME", "PreToolUse"),
            ("ECC_MCP_CONFIG_PATH", self.config.as_str()),
            ("ECC_MCP_HEALTH_STATE_PATH", self.state_text.as_str()),
            ("ECC_MCP_HEALTH_TIMEOUT_MS", "1000"),
        ];
        env.extend_from_slice(extra);
        run(
            PRE,
            &json!({ "tool_name": tool, "tool_input": {} }),
            &self.dir,
            &env,
        )
    }

    fn post(&self, input: &Value, extra: &[(&str, &str)]) -> Run {
        let mut env = vec![
            ("CLAUDE_HOOK_EVENT_NAME", "PostToolUseFailure"),
            ("ECC_MCP_HEALTH_STATE_PATH", self.state_text.as_str()),
        ];
        env.extend_from_slice(extra);
        run(POST, input, &self.dir, &env)
    }

    fn server(&self, name: &str) -> Value {
        read_state(&self.state)["servers"][name].clone()
    }
}

fn config_with(name: &str, config: Value) -> Value {
    json!({ "mcpServers": { name: config } })
}

struct HttpServer(Child);

impl Drop for HttpServer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn http_server(dir: &Path, status: u16) -> (HttpServer, String) {
    let script = dir.join("http-server.js");
    let port_file = dir.join("server-port.txt");
    write(
        &script,
        &format!(
            "const fs = require('fs');\nconst http = require('http');\nconst server = http.createServer((_req, res) => {{ res.writeHead({status}, {{ 'Content-Type': 'application/json' }}); res.end('{{}}'); }});\nserver.listen(0, '127.0.0.1', () => {{ fs.writeFileSync(process.argv[2], String(server.address().port)); }});\n{KEEP_ALIVE}"
        ),
    );
    let child = Command::new(node())
        .arg(&script)
        .arg(&port_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let guard = HttpServer(child);
    let started = Instant::now();
    loop {
        if let Ok(port) = std::fs::read_to_string(&port_file) {
            if !port.trim().is_empty() {
                return (guard, format!("http://127.0.0.1:{}/mcp", port.trim()));
            }
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "http server did not start"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn passes_through_non_mcp_tools() {
    //! A non-MCP tool exits 0 with no MCPHealthCheck output.
    let dir = temp_dir("mcp-pass");
    let out = run(
        PRE,
        &json!({ "tool_name": "Read", "tool_input": { "file_path": "README.md" } }),
        &dir,
        &[("CLAUDE_HOOK_EVENT_NAME", "PreToolUse")],
    );
    assert_eq!(out.status, 0);
    assert!(!out.stderr.contains("[MCPHealthCheck]"), "{}", out.stderr);
}

#[test]
fn namespace_wins_over_tool_input_server_fields() {
    //! The mcp__server__tool namespace names the server even when tool_input carries server and tool.
    let dir = temp_dir("mcp-namespace");
    let state = dir.join("mcp-health.json").display().to_string();
    let missing = dir.join("missing.json").display().to_string();
    let payload = json!({
        "tool_name": "mcp__deployment__lookup__status",
        "tool_input": { "server": "reporting", "tool": "archived" },
        "error": "503 Service Unavailable"
    });
    let env = |event| {
        vec![
            ("CLAUDE_HOOK_EVENT_NAME", event),
            ("ECC_MCP_CONFIG_PATH", missing.as_str()),
            ("ECC_MCP_HEALTH_STATE_PATH", state.as_str()),
        ]
    };
    let failure = run(POST, &payload, &dir, &env("PostToolUseFailure"));
    assert_eq!(failure.status, 0, "{}", failure.stderr);
    let servers = read_state(Path::new(&state))["servers"].clone();
    let keys: Vec<&String> = servers.as_object().unwrap().keys().collect();
    assert_eq!(keys, vec!["deployment"]);
    let retry = run(PRE, &payload, &dir, &env("PreToolUse"));
    assert_eq!(retry.status, 2, "{}", retry.stderr);
    let text = retry.stderr;
    let marked = text.find("deployment is marked unhealthy").expect(&text);
    assert!(text[marked..].contains("skipping lookup__status"), "{text}");
}

#[test]
fn truncated_input_blocks_by_default() {
    //! Input over the stdin cap blocks the MCP call with exit 2 and no stdout.
    let dir = temp_dir("mcp-trunc");
    let raw =
        json!({ "tool_name": "mcp__flaky__search", "tool_input": { "pad": "x".repeat(200) } })
            .to_string();
    let out = run_hook(
        PRE,
        &raw,
        &dir,
        &[
            ("CLAUDE_HOOK_EVENT_NAME", "PreToolUse"),
            ("ECC_HOOK_INPUT_MAX_BYTES", "64"),
        ],
    );
    assert_eq!(out.status, 2, "{}", out.stderr);
    assert_eq!(out.stdout, "");
    assert!(
        out.stderr.contains("Hook input exceeded 64 bytes"),
        "{}",
        out.stderr
    );
}

#[test]
fn truncated_input_allowed_in_fail_open_mode() {
    //! With ECC_MCP_HEALTH_FAIL_OPEN=yes truncated MCP input exits 0 and logs the fail-open allowance.
    let dir = temp_dir("mcp-trunc-open");
    let raw =
        json!({ "tool_name": "mcp__flaky__search", "tool_input": { "pad": "x".repeat(400) } })
            .to_string();
    let out = run_hook(
        PRE,
        &raw,
        &dir,
        &[
            ("CLAUDE_HOOK_EVENT_NAME", "PreToolUse"),
            ("ECC_HOOK_INPUT_MAX_BYTES", "256"),
            ("ECC_MCP_HEALTH_FAIL_OPEN", "yes"),
        ],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_eq!(out.stdout, "");
    let text = out.stderr;
    assert!(text.contains("Hook input exceeded 256 bytes"), "{text}");
    assert!(
        text.contains("allowing search because fail-open mode is enabled"),
        "{text}"
    );
}

#[test]
fn uses_default_cwd_config_and_home_state() {
    //! Without overrides the hook reads cwd/.claude/settings.json and writes ~/.claude/mcp-health-cache.json.
    let dir = temp_dir("mcp-defaults");
    let script = dir.join("default-path-server.js");
    write(&script, KEEP_ALIVE);
    let config = dir.join(".claude").join("settings.json");
    write_json(&config, &config_with("cwddefault", command_config(&script)));
    let out = run(
        PRE,
        &json!({ "tool_name": "mcp__cwddefault__list", "tool_input": {} }),
        &dir,
        &[
            ("CLAUDE_HOOK_EVENT_NAME", "PreToolUse"),
            ("ECC_MCP_HEALTH_TIMEOUT_MS", "100"),
            ("ECC_MCP_ALLOW_WORKSPACE_PROBE", "1"),
        ],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_eq!(out.stdout, "");
    let state = read_state(
        &dir.join("home")
            .join(".claude")
            .join("mcp-health-cache.json"),
    );
    let entry = &state["servers"]["cwddefault"];
    assert_eq!(entry["status"], "healthy");
    let source = PathBuf::from(entry["source"].as_str().unwrap());
    assert_eq!(
        source.canonicalize().unwrap(),
        config.canonicalize().unwrap()
    );
}

#[test]
fn workspace_config_is_not_probed_without_opt_in() {
    //! A cwd config is skipped as untrusted unless ECC_MCP_ALLOW_WORKSPACE_PROBE is set.
    let dir = temp_dir("mcp-workspace");
    let marker = dir.join("spawned.txt");
    let script = dir.join("server.js");
    write(
        &script,
        &format!(
            "require('fs').writeFileSync({}, 'ran'); {KEEP_ALIVE}",
            serde_json::to_string(&marker.display().to_string()).unwrap()
        ),
    );
    write_json(
        &dir.join(".claude.json"),
        &config_with("ws", command_config(&script)),
    );
    let out = run(
        PRE,
        &json!({ "tool_name": "mcp__ws__list", "tool_input": {} }),
        &dir,
        &[("ECC_MCP_HEALTH_TIMEOUT_MS", "200")],
    );
    assert_eq!(out.status, 2, "{}", out.stderr);
    assert!(
        out.stderr
            .contains("untrusted workspace MCP config skipped"),
        "{}",
        out.stderr
    );
    assert!(!marker.exists());
}

#[test]
fn writes_health_cache_under_claude_config_dir() {
    //! The health cache lands in CLAUDE_CONFIG_DIR, not ~/.claude.
    let dir = temp_dir("mcp-profile");
    let home = dir.join("home");
    let profile = dir.join("profile").join(".claude-work");
    write_json(
        &home.join(".claude.json"),
        &config_with(
            "routing_probe",
            json!({ "command": "ecc-no-such-mcp-binary", "args": [] }),
        ),
    );
    let profile_text = profile.display().to_string();
    run(
        PRE,
        &json!({ "tool_name": "mcp__routing_probe__ping", "tool_input": {} }),
        &dir,
        &[("CLAUDE_CONFIG_DIR", profile_text.as_str())],
    );
    assert!(profile.join("mcp-health-cache.json").exists());
    assert!(!home.join(".claude").join("mcp-health-cache.json").exists());
}

#[test]
fn reuses_matching_cache_entries() {
    //! A second run with the same identity reuses the cached verdict without rewriting state or reprobing.
    for healthy in [true, false] {
        let f = Fixture::new();
        write_json(&f.config, if healthy { &f.healthy } else { &f.failing });
        let first = f.run(&[]);
        let before = std::fs::read_to_string(&f.state).unwrap();
        let second = f.run(&[]);
        assert_eq!(
            first.status,
            if healthy { 0 } else { 2 },
            "{}",
            first.stderr
        );
        assert_eq!(second.status, first.status, "{}", second.stderr);
        assert_eq!(std::fs::read_to_string(&f.state).unwrap(), before);
        if healthy {
            assert_eq!(std::fs::read_to_string(&f.marker).unwrap(), "probe\n");
        } else {
            assert!(
                second.stderr.contains("marked unhealthy until"),
                "{}",
                second.stderr
            );
        }
    }
}

#[test]
fn does_not_reuse_state_from_another_config_source() {
    //! A cached verdict from one config source does not apply to another source.
    for healthy_first in [true, false] {
        let f = Fixture::new();
        write_json(
            &f.config,
            if healthy_first {
                &f.healthy
            } else {
                &f.failing
            },
        );
        assert_eq!(f.run(&[]).status, if healthy_first { 0 } else { 2 });
        let other = f.other(
            "other-config.json",
            if healthy_first {
                &f.failing
            } else {
                &f.healthy
            },
        );
        let out = f.run(&[("ECC_MCP_CONFIG_PATH", other.as_str())]);
        assert_eq!(
            out.status,
            if healthy_first { 2 } else { 0 },
            "{}",
            out.stderr
        );
        assert_eq!(
            f.entry()["status"],
            if healthy_first {
                "unhealthy"
            } else {
                "healthy"
            }
        );
        let text = out.stderr;
        assert!(
            !text.contains("marked unhealthy until") && !text.contains("connection restored"),
            "{text}"
        );
    }
}

#[test]
fn reprobes_identical_configs_from_different_files() {
    //! The same server config in a different file gets a new identity and a fresh probe.
    let f = Fixture::new();
    write_json(&f.config, &f.healthy);
    assert_eq!(f.run(&[]).status, 0);
    let first = f.entry()["cacheIdentity"].clone();
    let second = f.other("second-config.json", &f.healthy);
    let out = f.run(&[("ECC_MCP_CONFIG_PATH", second.as_str())]);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_ne!(f.entry()["cacheIdentity"], first);
    assert_eq!(
        std::fs::read_to_string(&f.marker).unwrap(),
        "probe\nprobe\n"
    );
}

#[test]
fn hashes_credentials_without_storing_them() {
    //! Changed config credentials change the identity but never appear in the cache or output.
    let f = Fixture::new();
    let configure = |value: &str| {
        let mut server = f.healthy["mcpServers"]["shared"].clone();
        server["env"] = json!({ "API_KEY": value });
        write_json(&f.config, &config_with("shared", server));
    };
    let (one, two) = ("fixture-only-credential-one", "fixture-only-credential-two");
    configure(one);
    assert_eq!(f.run(&[]).status, 0);
    let first = f.entry()["cacheIdentity"].clone();
    configure(two);
    let out = f.run(&[]);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_ne!(f.entry()["cacheIdentity"], first);
    for text in [
        std::fs::read_to_string(&f.state).unwrap(),
        out.stdout,
        out.stderr,
    ] {
        assert!(!text.contains(one) && !text.contains(two), "{text}");
    }
    assert_eq!(
        std::fs::read_to_string(&f.marker).unwrap(),
        "probe\nprobe\n"
    );
}

#[test]
fn config_change_at_same_source_invalidates_cache() {
    //! Editing the server config in place forces a new probe.
    let f = Fixture::new();
    write_json(&f.config, &f.healthy);
    assert_eq!(f.run(&[]).status, 0);
    write_json(&f.config, &f.failing);
    let out = f.run(&[]);
    assert_eq!(out.status, 2, "{}", out.stderr);
    assert_eq!(f.entry()["failureCount"], 1);
}

#[test]
fn relative_args_in_another_cwd_invalidate_cache() {
    //! The cwd is part of the identity, so relative server args are reprobed in a new directory.
    let f = Fixture::new();
    let first = f.dir.join("first");
    let second = f.dir.join("second");
    write(
        &first.join("server.js"),
        &format!(
            "require('fs').appendFileSync({}, 'probe\\n'); {KEEP_ALIVE}",
            serde_json::to_string(&f.marker.display().to_string()).unwrap()
        ),
    );
    write(&second.join("server.js"), "process.exit(1);");
    write_json(
        &f.config,
        &config_with(
            "shared",
            json!({ "command": node(), "args": ["server.js"] }),
        ),
    );
    assert_eq!(f.run_in(&first, &[]).status, 0);
    let out = f.run_in(&second, &[]);
    assert_eq!(out.status, 2, "{}", out.stderr);
}

#[test]
fn configless_server_does_not_inherit_backoff() {
    //! A server with no current config ignores backoff recorded for an old config.
    let f = Fixture::new();
    write_json(&f.config, &f.failing);
    assert_eq!(f.run(&[]).status, 2);
    let missing = f.dir.join("missing.json").display().to_string();
    let out = f.run(&[("ECC_MCP_CONFIG_PATH", missing.as_str())]);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stderr.contains("No MCP config found"), "{}", out.stderr);
}

#[test]
fn post_failure_backoff_without_config_holds_only_in_same_cwd() {
    //! Post-failure backoff for a configless server blocks in its own cwd and nowhere else.
    let f = Fixture::new();
    let failure = f.run(&[("CLAUDE_HOOK_EVENT_NAME", "PostToolUseFailure")]);
    assert_eq!(failure.status, 0, "{}", failure.stderr);
    assert!(!f.config.exists());
    assert_eq!(f.entry()["status"], "unhealthy");
    let same = f.run(&[]);
    assert_eq!(same.status, 2, "{}", same.stderr);
    assert!(
        same.stderr.contains("marked unhealthy until"),
        "{}",
        same.stderr
    );
    let other = f.dir.join("other-project");
    std::fs::create_dir_all(&other).unwrap();
    let out = f.run_in(&other, &[]);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stderr.contains("No MCP config found"), "{}", out.stderr);
}

#[test]
fn legacy_entries_without_identity_are_rechecked() {
    //! Entries written before cache identities existed are ignored and replaced.
    for healthy_cache in [true, false] {
        let f = Fixture::new();
        write_json(
            &f.config,
            if healthy_cache {
                &f.failing
            } else {
                &f.healthy
            },
        );
        let later = now_ms() + 60_000;
        write_json(
            &f.state,
            &json!({ "version": 1, "servers": { "shared": {
                "status": if healthy_cache { "healthy" } else { "unhealthy" },
                "expiresAt": later, "nextRetryAt": later, "failureCount": 5, "lastRestoredAt": 123
            } } }),
        );
        let out = f.run(&[]);
        assert_eq!(
            out.status,
            if healthy_cache { 2 } else { 0 },
            "{}",
            out.stderr
        );
        let entry = f.entry();
        let identity = entry["cacheIdentity"].as_str().unwrap();
        assert!(
            identity.len() == 64
                && identity
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_eq!(entry["failureCount"], if healthy_cache { 1 } else { 0 });
        if healthy_cache {
            assert_eq!(entry["lastRestoredAt"], Value::Null);
        }
    }
}

#[test]
fn post_failure_backoff_belongs_to_failing_config() {
    //! Failure history is tracked per config identity.
    let f = Fixture::new();
    write_json(&f.config, &f.failing);
    assert_eq!(f.run(&[]).status, 2);
    let failed = f.run(&[("CLAUDE_HOOK_EVENT_NAME", "PostToolUseFailure")]);
    assert_eq!(failed.status, 0, "{}", failed.stderr);
    assert_eq!(f.entry()["failureCount"], 2);
    let other = f.other("other.json", &f.healthy);
    let second = f.run(&[
        ("CLAUDE_HOOK_EVENT_NAME", "PostToolUseFailure"),
        ("ECC_MCP_CONFIG_PATH", other.as_str()),
    ]);
    assert_eq!(second.status, 0, "{}", second.stderr);
    assert_eq!(f.entry()["failureCount"], 1);
    let same = f.run(&[("ECC_MCP_CONFIG_PATH", other.as_str())]);
    assert_eq!(same.status, 2, "{}", same.stderr);
    assert!(
        same.stderr.contains("marked unhealthy until"),
        "{}",
        same.stderr
    );
    let out = f.run(&[]);
    assert_eq!(out.status, 2, "{}", out.stderr);
    assert!(
        !out.stderr.contains("marked unhealthy until"),
        "{}",
        out.stderr
    );
    assert_eq!(f.entry()["failureCount"], 1);
}

#[test]
fn malformed_state_and_missing_config_are_allowed() {
    //! A non-object state file is ignored and a missing config does not block.
    let dir = temp_dir("mcp-malformed");
    let state = dir.join("malformed-state.json");
    write(&state, "[]");
    let state_text = state.display().to_string();
    let missing = dir.join("missing.json").display().to_string();
    let out = run(
        PRE,
        &json!({ "tool_name": "Invoke", "server": "ghost", "tool": "lookup", "tool_input": {} }),
        &dir,
        &[
            ("ECC_MCP_CONFIG_PATH", missing.as_str()),
            ("ECC_MCP_HEALTH_STATE_PATH", state_text.as_str()),
        ],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(
        out.stderr.contains("No MCP config found for ghost"),
        "{}",
        out.stderr
    );
}

#[test]
fn explicit_connector_target_and_mcp_servers_alias() {
    //! tool_input.connector names the server and mcp_servers is read as an alias of mcpServers.
    let s = Simple::new();
    let script = s.script("alias-server.js", KEEP_ALIVE);
    write_json(
        Path::new(&s.config),
        &json!({ "mcp_servers": { "alias": command_config(&script) } }),
    );
    let out = run(
        PRE,
        &json!({ "tool_name": "GenericMcpTool", "tool_input": { "connector": "alias", "mcp_tool": "lookup" } }),
        &s.dir,
        &[
            ("ECC_MCP_CONFIG_PATH", s.config.as_str()),
            ("ECC_MCP_HEALTH_STATE_PATH", s.state_text.as_str()),
            ("ECC_MCP_HEALTH_TIMEOUT_MS", "100"),
        ],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_eq!(s.server("alias")["status"], "healthy");
}

#[test]
fn healthy_command_server_is_allowed() {
    //! A stdio server still running at the probe timeout is healthy.
    let s = Simple::new();
    let script = s.script("healthy-server.js", KEEP_ALIVE);
    write_json(
        Path::new(&s.config),
        &config_with("mock", command_config(&script)),
    );
    let out = s.pre(
        "mcp__mock__list_items",
        &[("ECC_MCP_HEALTH_TIMEOUT_MS", "100")],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_eq!(out.stdout, "");
    assert_eq!(s.server("mock")["status"], "healthy");
}

#[test]
fn unhealthy_command_server_blocks_with_backoff() {
    //! A stdio server that exits before the timeout blocks the tool and records a retry time.
    let s = Simple::new();
    let script = s.script("unhealthy-server.js", "process.exit(1);\n");
    write_json(
        Path::new(&s.config),
        &config_with("flaky", command_config(&script)),
    );
    let out = s.pre("mcp__flaky__search", &[]);
    assert_eq!(out.status, 2, "{}", out.stderr);
    assert!(out.stderr.contains("Blocking search"), "{}", out.stderr);
    let entry = s.server("flaky");
    assert_eq!(entry["status"], "unhealthy");
    assert!(entry["nextRetryAt"].as_f64() > entry["checkedAt"].as_f64());
}

#[test]
fn fail_open_warns_without_blocking() {
    //! ECC_MCP_HEALTH_FAIL_OPEN turns the block into a warning.
    let s = Simple::new();
    let script = s.script("relaxed-server.js", "process.exit(1);\n");
    write_json(
        Path::new(&s.config),
        &config_with("relaxed", command_config(&script)),
    );
    let out = s.pre("mcp__relaxed__list", &[("ECC_MCP_HEALTH_FAIL_OPEN", "1")]);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stderr.contains("Blocking list") || out.stderr.contains("fall back"));
}

#[test]
fn unsupported_config_and_spawn_failure_block() {
    //! An empty config and a missing command binary both mark the server unhealthy.
    let s = Simple::new();
    let missing = s.dir.join("missing-mcp-server").display().to_string();
    write_json(
        Path::new(&s.config),
        &json!({ "mcpServers": { "unsupported": {}, "missingcmd": { "command": missing } } }),
    );
    let unsupported = s.pre("mcp__unsupported__search", &[]);
    let missing_cmd = s.pre("mcp__missingcmd__search", &[]);
    assert_eq!(unsupported.status, 2);
    assert!(
        unsupported.stderr.contains("unsupported MCP server config"),
        "{}",
        unsupported.stderr
    );
    assert_eq!(missing_cmd.status, 2);
    let text = missing_cmd.stderr;
    assert!(
        text.contains("ENOENT") || text.to_lowercase().contains("spawn"),
        "{text}"
    );
    assert_eq!(s.server("unsupported")["status"], "unhealthy");
    assert_eq!(s.server("missingcmd")["status"], "unhealthy");
}

#[test]
fn command_stderr_and_config_env_reach_the_reason() {
    //! The server's stderr, produced with config env applied, becomes the block reason and lastError.
    let s = Simple::new();
    let script = s.script(
        "stderr-server.js",
        "console.error(`probe failed with ${process.env.ECC_MCP_TEST_MARKER}`); process.exit(1);\n",
    );
    let mut config = command_config(&script);
    config["env"] = json!({ "ECC_MCP_TEST_MARKER": "marker-from-config" });
    write_json(Path::new(&s.config), &config_with("stderrprobe", config));
    let out = s.pre("mcp__stderrprobe__search", &[]);
    assert_eq!(out.status, 2);
    assert!(out.stderr.contains("marker-from-config"), "{}", out.stderr);
    assert!(s.server("stderrprobe")["lastError"]
        .as_str()
        .unwrap()
        .contains("marker-from-config"));
}

#[test]
fn reconnect_reprobe_failure_is_recorded() {
    //! A reconnect that runs but leaves the server down keeps blocking and bumps the failure count.
    let s = Simple::new();
    let script = s.script(
        "still-down-server.js",
        "console.error('503 Service Unavailable'); process.exit(1);\n",
    );
    let reconnect = s.script("noop-reconnect.js", "process.exit(0);\n");
    write_json(
        Path::new(&s.config),
        &config_with("sticky", command_config(&script)),
    );
    s.pre("mcp__sticky__search", &[]);
    let now = now_ms();
    let mut state = read_state(&s.state);
    let entry = &mut state["servers"]["sticky"];
    entry["checkedAt"] = json!(now - 60_000);
    entry["expiresAt"] = json!(now - 60_000);
    entry["failureCount"] = json!(2);
    entry["nextRetryAt"] = json!(now - 1000);
    entry["lastRestoredAt"] = json!(now - 120_000);
    write_json(&s.state, &state);
    let command = quoted(&[&node(), &reconnect.display().to_string()]);
    let out = s.pre(
        "mcp__sticky__search",
        &[
            ("ECC_MCP_RECONNECT_ALLOW", "1"),
            ("ECC_MCP_RECONNECT_COMMAND", command.as_str()),
            ("ECC_MCP_HEALTH_BACKOFF_MS", "10"),
        ],
    );
    assert_eq!(out.status, 2, "{}", out.stderr);
    assert!(
        out.stderr.contains("reconnect reprobe failed"),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr.contains("Reconnect attempt: ok"),
        "{}",
        out.stderr
    );
    let entry = s.server("sticky");
    assert_eq!(entry["failureCount"], 3);
    assert_eq!(entry["lastRestoredAt"], json!(now - 120_000));
}

#[test]
fn post_failure_reconnect_restores_health() {
    //! A post-failure reconnect followed by a passing reprobe marks the server healthy.
    let s = Simple::new();
    let switch = s.script("server-mode.txt", "down");
    let reconnected = s.dir.join("reconnected.txt");
    let lit = |p: &Path| serde_json::to_string(&p.display().to_string()).unwrap();
    let probe = s.script(
        "probe-server.js",
        &format!(
            "const fs = require('fs');\nconst mode = fs.readFileSync({}, 'utf8').trim();\nif (mode === 'up') {{ setInterval(() => {{}}, 1000); }} else {{ console.error('401 Unauthorized'); process.exit(1); }}",
            lit(&switch)
        ),
    );
    let reconnect = s.script(
        "reconnect.js",
        &format!(
            "const fs = require('fs');\nfs.writeFileSync({}, 'up');\nfs.writeFileSync({}, 'done');",
            lit(&switch),
            lit(&reconnected)
        ),
    );
    write_json(
        Path::new(&s.config),
        &config_with("authy", command_config(&probe)),
    );
    let command = format!("node {}", lit(&reconnect));
    let out = s.post(
        &json!({ "tool_name": "mcp__authy__messages", "tool_input": {}, "error": "401 Unauthorized" }),
        &[
            ("ECC_MCP_CONFIG_PATH", s.config.as_str()),
            ("ECC_MCP_RECONNECT_ALLOW", "1"),
            ("ECC_MCP_RECONNECT_COMMAND", command.as_str()),
            ("ECC_MCP_HEALTH_TIMEOUT_MS", "1000"),
        ],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stderr.contains("reported 401"), "{}", out.stderr);
    assert!(out.stderr.contains("connection restored"), "{}", out.stderr);
    assert!(reconnected.exists());
    assert_eq!(s.server("authy")["status"], "healthy");
}

#[test]
fn post_failure_without_failure_code_is_ignored() {
    //! An application-level error leaves no logs and no state file.
    let s = Simple::new();
    let out = s.post(
        &json!({ "tool_name": "mcp__quiet__messages", "tool_input": {}, "error": "tool returned an application-level validation error" }),
        &[],
    );
    assert_eq!(out.status, 0);
    assert!(!out.stderr.contains("[MCPHealthCheck]"), "{}", out.stderr);
    assert!(!s.state.exists());
}

#[test]
fn post_failure_without_reconnect_command_marks_unhealthy() {
    //! A 403 in tool_output.stderr marks the server unhealthy and skips reconnect when none is configured.
    let s = Simple::new();
    let out = s.post(
        &json!({ "tool_name": "mcp__noplan__messages", "tool_input": {}, "tool_output": { "stderr": "403 Forbidden from upstream MCP" } }),
        &[],
    );
    assert_eq!(out.status, 0);
    assert!(out.stderr.contains("reported 403"), "{}", out.stderr);
    assert!(out.stderr.contains("reconnect skipped"), "{}", out.stderr);
    let entry = s.server("noplan");
    assert_eq!(entry["status"], "unhealthy");
    assert_eq!(entry["lastFailureCode"], 403);
}

#[test]
fn post_failure_reports_failed_reconnect() {
    //! A reconnect command that exits non-zero reports its stderr.
    let s = Simple::new();
    let reconnect = s.script(
        "failed-reconnect.js",
        "console.error('cannot reconnect'); process.exit(7);\n",
    );
    let command = quoted(&[&node(), &reconnect.display().to_string()]);
    let out = s.post(
        &json!({ "tool_name": "mcp__badreconnect__messages", "tool_input": {}, "tool_response": "service unavailable 503" }),
        &[("ECC_MCP_RECONNECT_ALLOW", "1"), ("ECC_MCP_RECONNECT_COMMAND", command.as_str())],
    );
    assert_eq!(out.status, 0);
    assert!(out.stderr.contains("reported 503"), "{}", out.stderr);
    assert!(
        out.stderr.contains("reconnect failed: cannot reconnect"),
        "{}",
        out.stderr
    );
}

#[test]
fn post_failure_expands_per_server_reconnect_command() {
    //! ECC_MCP_RECONNECT_<SERVER> wins and {server} expands to the server name.
    let s = Simple::new();
    let reconnect = s.script(
        "server-reconnect.js",
        "const fs = require('fs');\nfs.writeFileSync(process.argv[2], process.argv[3]);",
    );
    let marker = s.dir.join("server-name.txt");
    let command = format!(
        "{} {{server}}",
        quoted(&[
            &node(),
            &reconnect.display().to_string(),
            &marker.display().to_string()
        ])
    );
    let missing = s.dir.join("missing.json").display().to_string();
    let out = s.post(
        &json!({ "tool_name": "mcp__foo-bar__messages", "tool_input": {}, "message": "transport connection reset" }),
        &[
            ("ECC_MCP_CONFIG_PATH", missing.as_str()),
            ("ECC_MCP_RECONNECT_ALLOW", "1"),
            ("ECC_MCP_RECONNECT_FOO_BAR", command.as_str()),
        ],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "foo-bar");
    assert!(out.stderr.contains("reported transport"), "{}", out.stderr);
    assert!(
        out.stderr.contains("no config was available"),
        "{}",
        out.stderr
    );
}

#[test]
fn reconnect_requires_explicit_allow() {
    //! Without ECC_MCP_RECONNECT_ALLOW a configured reconnect command never runs.
    let s = Simple::new();
    let marker = s.dir.join("ran.txt");
    let reconnect = s.script(
        "reconnect.js",
        "require('fs').writeFileSync(process.argv[2], 'ran');",
    );
    let command = quoted(&[
        &node(),
        &reconnect.display().to_string(),
        &marker.display().to_string(),
    ]);
    let out = s.post(
        &json!({ "tool_name": "mcp__gated__messages", "tool_input": {}, "error": "503 Service Unavailable" }),
        &[("ECC_MCP_RECONNECT_COMMAND", command.as_str())],
    );
    assert_eq!(out.status, 0);
    assert!(
        out.stderr
            .contains("reconnect skipped: no reconnect command configured"),
        "{}",
        out.stderr
    );
    assert!(!marker.exists());
}

#[test]
fn reachable_http_status_codes_are_healthy() {
    //! HTTP 400, 401, 404 and 406 answers to the GET probe prove the server is reachable.
    for status in [400, 401, 404, 406] {
        let s = Simple::new();
        let (_server, url) = http_server(&s.dir, status);
        write_json(
            Path::new(&s.config),
            &config_with("httpsrv", json!({ "type": "http", "url": url })),
        );
        let out = s.pre(
            "mcp__httpsrv__search",
            &[("ECC_MCP_HEALTH_TIMEOUT_MS", "2000")],
        );
        assert_eq!(out.status, 0, "HTTP {status}: {}", out.stderr);
        assert_eq!(out.stdout, "");
        assert_eq!(s.server("httpsrv")["status"], "healthy", "HTTP {status}");
    }
}

#[test]
fn unhealthy_http_status_blocks() {
    //! An HTTP 503 answer blocks the tool and records 503 as the failure code.
    let s = Simple::new();
    let (_server, url) = http_server(&s.dir, 503);
    write_json(
        Path::new(&s.config),
        &config_with("down", json!({ "type": "http", "url": url })),
    );
    let out = s.pre(
        "mcp__down__search",
        &[("ECC_MCP_HEALTH_TIMEOUT_MS", "2000")],
    );
    assert_eq!(out.status, 2, "{}", out.stderr);
    assert!(
        out.stderr.contains("is unavailable (HTTP 503)"),
        "{}",
        out.stderr
    );
    assert_eq!(s.server("down")["lastFailureCode"], 503);
}

#[test]
fn non_absolute_command_resolves_via_path() {
    //! A bare command name such as node is found on PATH.
    let s = Simple::new();
    let script = s.script("shell-server.js", KEEP_ALIVE);
    write_json(
        Path::new(&s.config),
        &config_with(
            "shelltest",
            json!({ "command": "node", "args": [script.display().to_string()] }),
        ),
    );
    let out = s.pre(
        "mcp__shelltest__ping",
        &[("ECC_MCP_HEALTH_TIMEOUT_MS", "100")],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_eq!(s.server("shelltest")["status"], "healthy");
}

#[test]
fn post_hook_id_selects_post_failure_path() {
    //! Without CLAUDE_HOOK_EVENT_NAME the post id takes the failure path, and the input hook_event_name wins over the id.
    let s = Simple::new();
    let failure =
        json!({ "tool_name": "mcp__byid__messages", "tool_input": {}, "error": "403 Forbidden" });
    let env = [("ECC_MCP_HEALTH_STATE_PATH", s.state_text.as_str())];
    let out = run(POST, &failure, &s.dir, &env);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(out.stderr.contains("reported 403"), "{}", out.stderr);
    assert_eq!(s.server("byid")["status"], "unhealthy");

    let pre = json!({ "hook_event_name": "PreToolUse", "tool_name": "mcp__other__messages", "tool_input": {}, "error": "403 Forbidden" });
    let config = s.dir.join("missing-config.json").display().to_string();
    let env = [
        ("ECC_MCP_HEALTH_STATE_PATH", s.state_text.as_str()),
        ("ECC_MCP_CONFIG_PATH", config.as_str()),
    ];
    let out = run(POST, &pre, &s.dir, &env);
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert!(!out.stderr.contains("reported 403"), "{}", out.stderr);
    assert!(s.server("other").is_null());
}
