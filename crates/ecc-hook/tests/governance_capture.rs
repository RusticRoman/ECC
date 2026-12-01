mod support;

use serde_json::{json, Value};
use support::{run_hook, TempDir};

use ecc_hook::common::js::Json;
use ecc_hook::hooks::governance_capture::analyze;

fn events_with(input: &Value, phase: &str, session_id: Option<&str>) -> Vec<Value> {
    let parsed = Json::parse(&input.to_string()).unwrap();
    let session = session_id.map_or(Json::Null, |s| Json::Str(s.to_string()));
    analyze(&parsed, &session, phase, &ecc_hook::Env::new())
        .iter()
        .map(|event| serde_json::from_str(&event.stringify()).unwrap())
        .collect()
}

fn events(input: &Value, phase: &str) -> Vec<Value> {
    events_with(input, phase, None)
}

fn find<'a>(events: &'a [Value], kind: &str) -> Option<&'a Value> {
    events.iter().find(|event| event["eventType"] == kind)
}

fn is_fingerprint(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == 12
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn secret_types(content: &str) -> Vec<String> {
    let found = events(
        &json!({ "tool_name": "Write", "tool_input": content }),
        "pre",
    );
    find(&found, "secret_detected").map_or_else(Vec::new, |event| {
        event["payload"]["secretTypes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect()
    })
}

fn bash_approval(command: &str) -> bool {
    let found = events(
        &json!({ "tool_name": "Bash", "tool_input": { "command": command } }),
        "pre",
    );
    find(&found, "approval_requested").is_some()
}

fn sensitive(path: &str) -> bool {
    let found = events(
        &json!({ "tool_name": "Edit", "tool_input": { "file_path": path } }),
        "pre",
    );
    find(&found, "policy_violation").is_some()
}

fn powershell(command: &str, phase: &str) -> Vec<Value> {
    events(
        &json!({ "tool_name": "PowerShell", "tool_input": { "command": command } }),
        phase,
    )
}

#[test]
fn detects_secret_types() {
    //! AWS keys, generic secrets, private keys and GitHub tokens are detected; clean or empty text is not.
    assert!(secret_types("my key is AKIAIOSFODNN7EXAMPLE").contains(&"aws_key".to_string()));
    assert!(secret_types("api_key = \"sk-proj-abcdefghij1234567890\"")
        .contains(&"generic_secret".to_string()));
    assert!(secret_types("-----BEGIN RSA PRIVATE KEY-----\nMIIE...")
        .contains(&"private_key".to_string()));
    assert!(
        secret_types("token: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghij")
            .contains(&"github_token".to_string())
    );
    assert!(secret_types("This is a normal log message with no secrets.").is_empty());
    assert!(secret_types("").is_empty());
}

#[test]
fn bash_approval_patterns() {
    //! Force push, hard reset, rm -rf and DROP TABLE require approval; git status and empty commands do not.
    for command in [
        "git push origin main --force",
        "git reset --hard HEAD~3",
        "rm -rf /tmp/important",
        "DROP TABLE users",
    ] {
        assert!(bash_approval(command), "{command}");
    }
    assert!(!bash_approval("git status"));
    assert!(!bash_approval(""));
}

#[test]
fn sensitive_path_detection() {
    //! .env files, credentials, ssh keys, .key and .pem paths are sensitive; ordinary files are not.
    for path in [
        ".env",
        ".env.local",
        "/project/.env.production",
        "credentials.json",
        "/home/user/.ssh/id_rsa",
        "server.key",
        "cert.pem",
    ] {
        assert!(sensitive(path), "{path}");
    }
    for path in ["index.js", "README.md", "package.json", ""] {
        assert!(!sensitive(path), "{path}");
    }
}

#[test]
fn analyze_event_payloads() {
    //! Secret, approval, policy and security events carry the JS severities, locations, reasons and fingerprints without raw commands.
    let secret = events(
        &json!({ "tool_name": "Write", "tool_input": { "file_path": "/tmp/config.js", "content": "const key = \"AKIAIOSFODNN7EXAMPLE\";" } }),
        "pre",
    );
    assert_eq!(
        find(&secret, "secret_detected").unwrap()["payload"]["severity"],
        "critical"
    );

    let output = events(
        &json!({
            "tool_name": "Bash",
            "tool_input": { "command": "cat .env" },
            "tool_response": { "stdout": "AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE\n", "stderr": "", "interrupted": false, "isImage": false }
        }),
        "post",
    );
    assert_eq!(
        find(&output, "secret_detected").unwrap()["payload"]["location"],
        "output"
    );

    let approval = events(
        &json!({ "tool_name": "Bash", "tool_input": { "command": "git push origin main --force" } }),
        "pre",
    );
    let payload = &find(&approval, "approval_requested").unwrap()["payload"];
    assert_eq!(payload["severity"], "high");
    assert_eq!(payload["commandName"], "git");
    assert!(is_fingerprint(&payload["commandFingerprint"]), "{payload}");
    assert!(payload.get("command").is_none());

    let elevated = events(
        &json!({ "tool_name": "Bash", "tool_input": { "command": "sudo chmod 600 ~/.ssh/id_rsa" } }),
        "post",
    );
    let payload = &find(&elevated, "security_finding").unwrap()["payload"];
    assert_eq!(payload["commandName"], "sudo");
    assert!(is_fingerprint(&payload["commandFingerprint"]), "{payload}");
    assert!(payload.get("command").is_none());

    let sudo = events(
        &json!({ "tool_name": "Bash", "tool_input": { "command": "sudo rm -rf /etc/something" } }),
        "post",
    );
    assert_eq!(
        find(&sudo, "security_finding").unwrap()["payload"]["reason"],
        "elevated_privilege_command"
    );

    let policy = events(
        &json!({ "tool_name": "Edit", "tool_input": { "file_path": "/project/.env.production", "old_string": "DB_URL=old", "new_string": "DB_URL=new" } }),
        "pre",
    );
    assert_eq!(
        find(&policy, "policy_violation").unwrap()["payload"]["reason"],
        "sensitive_file_access"
    );

    assert!(events(
        &json!({ "tool_name": "Read", "tool_input": { "file_path": "/project/src/index.js" } }),
        "pre"
    )
    .is_empty());

    let multi = events(
        &json!({ "tool_name": "Bash", "tool_input": { "command": "API_KEY=\"AKIAIOSFODNN7EXAMPLE\" git push --force" } }),
        "pre",
    );
    assert!(find(&multi, "secret_detected").is_some());
    assert!(find(&multi, "approval_requested").is_some());
}

#[test]
fn session_id_and_unique_event_ids() {
    //! Events carry the context session id and distinct ids.
    let first = events_with(
        &json!({ "tool_name": "Write", "tool_input": { "file_path": "/project/.env", "content": "DB_URL=test" } }),
        "pre",
        Some("test-session-123"),
    );
    assert_eq!(first[0]["sessionId"], "test-session-123");
    let a = events(
        &json!({ "tool_name": "Write", "tool_input": { "file_path": ".env", "content": "" } }),
        "pre",
    );
    let b = events(
        &json!({ "tool_name": "Write", "tool_input": { "file_path": ".env.local", "content": "" } }),
        "pre",
    );
    assert_ne!(a[0]["id"], b[0]["id"]);
}

#[test]
#[ignore = "needs task 10a"]
fn powershell_approval_rule_ids() {
    //! PowerShell approvals carry the exact destructive classifier rule ids and never the raw command.
    let encoded: Vec<u8> = "Remove-Item C:/private/encoded-command-sentinel/*"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let encoded = base64_encode(&encoded);
    let force = vec!["powershell.remove-item.force"];
    let dynamic = vec!["powershell.dynamic-execution"];
    let cases: Vec<(String, Vec<&str>)> = vec![
        ("Remove-Item -Recurse -Force C:/private/remove-command-sentinel".into(), vec!["powershell.remove-item.recurse", "powershell.remove-item.force"]),
        ("Remove-Item C:/private/wildcard-command-sentinel/*".into(), vec!["powershell.remove-item.wildcard"]),
        ("Remove-Item @deleteParams".into(), vec!["powershell.remove-item.splat"]),
        ("Get-ChildItem C:/private/pipeline-command-sentinel -Recurse | Remove-Item".into(), vec!["powershell.remove-item.pipeline-recurse"]),
        ("Clear-Content C:/private/clear-command-sentinel.txt".into(), vec!["powershell.clear-content"]),
        ("Clear-Disk -Number 2 -RemoveData -Confirm:$false".into(), vec!["powershell.clear-disk"]),
        ("Format-Volume -DriveLetter D -Force".into(), vec!["powershell.format-volume"]),
        ("[System.IO.Directory]::Delete('C:/private/dotnet-command-sentinel', $true)".into(), vec!["powershell.dotnet.directory-delete"]),
        ("[IO.File]::Delete('C:/private/file-command-sentinel.txt')".into(), vec!["powershell.dotnet.file-delete"]),
        ("cmd /c rd /s /q C:/private/cmd-command-sentinel".into(), vec!["powershell.cmd.recursive-delete"]),
        ("pwsh -Command \"Remove-Item -Force C:/private/nested-command-sentinel\"".into(), force.clone()),
        ("pwsh -Command:\"Remove-Item -Force C:/private/inline-command-sentinel\"".into(), force.clone()),
        ("$payload='Remove-Item -Force C:/private/expanded-command-sentinel'; pwsh -Command \"Write-Output ready; $payload\"".into(), force.clone()),
        ("$cmd='Remove-Item'; Set-Alias zap $cmd; zap -Force C:/private/alias-command-sentinel".into(), force.clone()),
        ("$cmd='Remove-Item'; Set-Alias -Name zap $cmd; zap -Force C:/private/alias-command-sentinel".into(), force.clone()),
        ("Set-Alias -Name zap Remove-Item; zap -Force C:/private/alias-command-sentinel".into(), force.clone()),
        ("Set-Alias -Name zap $cmd; zap -Force C:/private/alias-command-sentinel".into(), dynamic.clone()),
        ("$cmd='Remove-Item'; Set-Alias -Scope Global -Name zap $cmd; zap -Force C:/private/alias-command-sentinel".into(), force.clone()),
        ("$cmd='Remove-Item'; New-Alias -Description demo -Name zap $cmd; zap -Force C:/private/alias-command-sentinel".into(), force.clone()),
        ("$cmd='Remove-Item'; sal -Option AllScope -Name zap $cmd; zap -Force C:/private/alias-command-sentinel".into(), force.clone()),
        ("Set-Alias -Unknown demo -Name zap Write-Output; zap ok".into(), dynamic.clone()),
        ("$payload='Remove-Item -Force C:/private/stdin-command-sentinel'; $payload | pwsh -Command -".into(), force.clone()),
        ("Set-Alias zap $cmd; zap -Force C:/private/alias-command-sentinel; $cmd='Write-Output'".into(), dynamic.clone()),
        ("$payload | pwsh -Command -; $payload='Write-Output ok'".into(), dynamic.clone()),
        ("pwsh -Command \"Write-Output ready; $runtimePayload\"".into(), dynamic.clone()),
        ("pwsh -Command \"$payload\"; $payload = \"Write-Output ok\"".into(), dynamic.clone()),
        ("pwsh -Command $runtimePayload -Force C:/private/runtime-command-sentinel".into(), dynamic.clone()),
        (format!("pwsh -EncodedCommand {encoded}"), vec!["powershell.remove-item.wildcard"]),
        (format!("pwsh -EncodedCommand:{encoded}"), vec!["powershell.remove-item.wildcard"]),
        ("Write-Output \"$(Remove-Item -Force C:/private/subexpression-command-sentinel)\"".into(), force.clone()),
        ("<# ignored <# #> Remove-Item -Force C:/private/comment-command-sentinel".into(), force.clone()),
        ("function cleanup { Remove-Item -Force C:/private/function-command-sentinel }; $(cleanup)".into(), force.clone()),
        ("cmd /c pwsh -Command \"Remove-Item -Force C:/private/cmd-pwsh-sentinel\"".into(), force.clone()),
        ("Invoke-Expression $runtimeValue".into(), dynamic.clone()),
        ("git switch --discard-changes".into(), vec!["gateguard.bash-compatible-destructive"]),
    ];
    for (command, expected) in cases {
        let found = powershell(&command, "pre");
        let event = find(&found, "approval_requested")
            .unwrap_or_else(|| panic!("{command} should raise approval_requested"));
        let payload = &event["payload"];
        assert_eq!(payload["toolName"], "PowerShell");
        let mut matched: Vec<&str> = payload["matchedPatterns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        matched.sort_unstable();
        let mut expected = expected;
        expected.sort_unstable();
        assert_eq!(matched, expected, "{command}");
        assert!(is_fingerprint(&payload["commandFingerprint"]), "{payload}");
        assert!(payload.get("command").is_none());
        let quoted = serde_json::to_string(&command).unwrap();
        assert!(
            !event.to_string().contains(&quoted[1..quoted.len() - 1]),
            "{command}"
        );
    }
}

#[test]
#[ignore = "needs task 10a"]
fn powershell_benign_text_and_redaction() {
    //! Literal or benign PowerShell raises no approval; tool casing normalizes and assignment or quoted prefixes are redacted.
    for command in [
        "Get-ChildItem C:/tmp",
        "Get-Date",
        "Remove-Item C:/tmp/notes.txt",
        "Write-Output '$(Remove-Item -Force C:/tmp/demo)'",
        "Write-Output \"`$(Remove-Item -Force C:/tmp/demo)\"",
    ] {
        assert!(
            find(&powershell(command, "pre"), "approval_requested").is_none(),
            "{command}"
        );
    }

    let command = "$label='governance-private-marker'; Remove-Item -Force C:/tmp/demo";
    for tool in ["PowerShell", "powershell", "POWERSHELL"] {
        let found = events(
            &json!({ "tool_name": tool, "tool_input": { "command": command } }),
            "pre",
        );
        let payload =
            &find(&found, "approval_requested").unwrap_or_else(|| panic!("{tool}"))["payload"];
        assert_eq!(payload["toolName"], "PowerShell");
        assert_eq!(payload["commandName"], Value::Null);
        assert!(!Value::Array(found.clone())
            .to_string()
            .contains("governance-private-marker"));
    }

    let found = powershell(
        "'quoted-private-marker' ; Remove-Item -Force C:/tmp/demo",
        "pre",
    );
    assert_eq!(
        find(&found, "approval_requested").unwrap()["payload"]["commandName"],
        Value::Null
    );
    assert!(!Value::Array(found)
        .to_string()
        .contains("quoted-private-marker"));
}

#[test]
#[ignore = "needs task 10a"]
fn powershell_elevation_findings() {
    //! PowerShell elevation commands raise security_finding without leaking the raw command; quoted prose does not.
    for command in [
        "Start-Process -Verb RunAs cmd -ArgumentList elevation-command-sentinel",
        "Start-Process \u{2013}Verb RunAs cmd",
        "Start-Process -Verb $(\"RunAs\") cmd",
        "Start-Process -Verb (\"RunAs\") cmd",
        "saps pwsh -Verb RunAs",
        "start pwsh -Verb RunAs",
        "runas.exe /user:Administrator cmd",
        "sudo chmod 600 C:/private/native-elevation-sentinel",
        "$script:aclResult = Set-Acl -Path C:/private/scoped-assignment-sentinel -AclObject $acl",
        "Set-Acl -Path C:/private/acl-command-sentinel -AclObject $acl",
        "takeown /f C:/private/ownership-command-sentinel",
        "& 'Set-Acl' -Path C:/private/call-operator-sentinel -AclObject $acl",
        "Microsoft.PowerShell.Security\\Set-Acl -Path C:/private/module-sentinel -AclObject $acl",
        "Set`-Acl -Path C:/private/backtick-sentinel -AclObject $acl",
        "Write-Output $(Set-Acl -Path C:/private/subexpression-sentinel -AclObject $acl)",
    ] {
        let found = powershell(command, "post");
        let event = find(&found, "security_finding")
            .unwrap_or_else(|| panic!("{command} should raise security_finding"));
        let payload = &event["payload"];
        assert_eq!(payload["toolName"], "PowerShell");
        assert_eq!(payload["reason"], "elevated_privilege_command");
        assert!(is_fingerprint(&payload["commandFingerprint"]), "{payload}");
        assert!(payload.get("command").is_none());
        let quoted = serde_json::to_string(command).unwrap();
        assert!(
            !event.to_string().contains(&quoted[1..quoted.len() - 1]),
            "{command}"
        );
    }
    assert!(find(
        &powershell("Write-Output 'Start-Process -Verb RunAs cmd'", "post"),
        "security_finding"
    )
    .is_none());
}

#[test]
fn run_gating_and_truncation_event() {
    //! The hook emits nothing when the flag is off, survives invalid JSON, and logs hook_input_truncated without the raw command.
    let home = TempDir::new("governance-capture");
    let input =
        json!({ "tool_name": "Bash", "tool_input": { "command": "git push --force" } }).to_string();
    let off = run_hook(
        "pre:governance-capture",
        input.as_bytes(),
        home.path(),
        home.path(),
        &[],
    );
    assert_eq!(off.status, 0);
    assert!(!off.stderr.contains("[governance]"), "{}", off.stderr);
    assert!(!off.stdout.contains("[governance]"));

    let on = [
        ("ECC_GOVERNANCE_CAPTURE", "1"),
        ("CLAUDE_HOOK_EVENT_NAME", "PreToolUse"),
    ];
    let clean =
        json!({ "tool_name": "Read", "tool_input": { "file_path": "index.js" } }).to_string();
    let quiet = run_hook(
        "pre:governance-capture",
        clean.as_bytes(),
        home.path(),
        home.path(),
        &on,
    );
    assert_eq!(quiet.status, 0);
    assert!(!quiet.stderr.contains("[governance]"), "{}", quiet.stderr);

    let invalid = run_hook(
        "pre:governance-capture",
        b"not valid json",
        home.path(),
        home.path(),
        &on,
    );
    assert_eq!(invalid.status, 0);
    assert!(
        !invalid.stderr.contains("[governance]"),
        "{}",
        invalid.stderr
    );

    let flagged = run_hook(
        "pre:governance-capture",
        input.as_bytes(),
        home.path(),
        home.path(),
        &on,
    );
    assert_eq!(flagged.status, 0);
    assert!(
        flagged
            .stderr
            .contains("\"eventType\":\"approval_requested\""),
        "{}",
        flagged.stderr
    );

    let big = json!({
        "tool_name": "Bash",
        "tool_input": { "command": "rm -rf /tmp/important" },
        "padding": "x".repeat(4096)
    })
    .to_string();
    let mut env = on.to_vec();
    env.push(("ECC_HOOK_INPUT_MAX_BYTES", "1024"));
    let truncated = run_hook(
        "pre:governance-capture",
        big.as_bytes(),
        home.path(),
        home.path(),
        &env,
    );
    assert_eq!(truncated.status, 0);
    assert!(
        truncated
            .stderr
            .contains("\"eventType\":\"hook_input_truncated\""),
        "{}",
        truncated.stderr
    );
    assert!(
        truncated.stderr.contains("\"sizeLimitBytes\":1024"),
        "{}",
        truncated.stderr
    );
    assert!(
        !truncated.stderr.contains("rm -rf /tmp/important"),
        "{}",
        truncated.stderr
    );
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
