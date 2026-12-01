use std::collections::HashSet;
use std::time::Instant;

use ecc_hook::gateguard::powershell_destructive::{
    classify_powershell_destructive_command, CLEAR_CONTENT, CLEAR_DISK, CMD_RECURSIVE_DELETE,
    DOTNET_DIRECTORY_DELETE, DOTNET_FILE_DELETE, DYNAMIC_EXECUTION, FORMAT_VOLUME,
    PIPELINE_RECURSE, REMOVE_FORCE, REMOVE_RECURSE, REMOVE_SPLAT, REMOVE_WILDCARD, RULE_IDS,
    SCAN_DEPTH_EXCEEDED,
};

const BUILD_SLOWDOWN: f64 = if cfg!(debug_assertions) { 10.0 } else { 1.0 };

fn classify(command: &str) -> Vec<String> {
    let findings = classify_powershell_destructive_command(command);
    assert!(
        findings.iter().all(|rule| !rule.is_empty()),
        "every finding must be a non-empty rule-id string"
    );
    let unique: HashSet<&String> = findings.iter().collect();
    assert_eq!(
        unique.len(),
        findings.len(),
        "findings must be unique: {findings:?}"
    );
    findings
}

fn expect_rules(command: &str, expected: &[&str]) {
    let mut actual = classify(command);
    actual.sort();
    let mut expected: Vec<String> = expected.iter().map(|rule| rule.to_string()).collect();
    expected.sort();
    assert_eq!(actual, expected, "unexpected findings for {command:?}");
}

fn expect_safe(command: &str) {
    expect_rules(command, &[]);
}

fn utf16le_base64(value: &str) -> String {
    units_base64(&value.encode_utf16().collect::<Vec<u16>>())
}

fn units_base64(units: &[u16]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if index <= chunk.len() {
                out.push(ALPHABET[((n >> shift) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// exported rule ids match the JS RULE_IDS map
#[test]
fn exports_every_rule_id() {
    assert_eq!(
        RULE_IDS,
        [
            "powershell.remove-item.recurse",
            "powershell.remove-item.force",
            "powershell.remove-item.wildcard",
            "powershell.remove-item.splat",
            "powershell.remove-item.pipeline-recurse",
            "powershell.clear-content",
            "powershell.clear-disk",
            "powershell.format-volume",
            "powershell.dotnet.directory-delete",
            "powershell.dotnet.file-delete",
            "powershell.cmd.recursive-delete",
            "powershell.dynamic-execution",
            "powershell.scan-depth-exceeded",
        ]
    );
}

/// test helper encodes UTF-16LE base64 like Buffer.from(value, 'utf16le')
#[test]
fn utf16le_base64_helper_matches_node_buffer() {
    assert_eq!(utf16le_base64("ab"), "YQBiAA==");
    assert_eq!(utf16le_base64("abc"), "YQBiAGMA");
}

/// a lone UTF-16 surrogate in an EncodedCommand payload still decodes and scans, as Node utf16le does
#[test]
fn encoded_command_with_lone_surrogate_is_still_scanned() {
    let mut units: Vec<u16> = "Remove-Item -Recurse C:/tmp/demo #"
        .encode_utf16()
        .collect();
    units.push(0xD800);
    expect_rules(
        &format!("pwsh -EncodedCommand {}", units_base64(&units)),
        &[REMOVE_RECURSE],
    );
}

/// deeply nested New-Object type-name groups stay bounded instead of overflowing the stack
#[test]
fn deep_new_object_type_groups_stay_bounded() {
    let depth = 100_000;
    classify(&format!(
        "New-Object {}'Demo'{}",
        "(".repeat(depth),
        ")".repeat(depth)
    ));
}

/// returns deterministic, unique rule IDs when a rule matches repeatedly
#[test]
fn returns_deterministic_unique_rule_ids_when_a_rule_matches_repeatedly() {
    let command = "Remove-Item -Force C:/one; Remove-Item -Force C:/two";
    let first = classify(command);
    let second = classify(command);
    assert_eq!(first, second);
    assert_eq!(first, vec![REMOVE_FORCE.to_string()]);
}

/// binds alias auxiliary parameters independently of their layout
#[test]
fn binds_alias_auxiliary_parameters_independently_of_their_layout() {
    let parameters = [
        "-Scope Global",
        "-Sc:Global",
        "-Description demo",
        "-Desc:demo",
        "-Option AllScope",
        "-Opt:AllScope",
        "-Option ReadOnly, Private",
        "-Force",
        "-Fo:$false",
        "-PassThru",
        "-Pass:$false",
        "-Verbose",
        "-vb:$false",
        "-Debug",
        "-db:$false",
        "-Confirm:$false",
        "-cf:$false",
        "-WhatIf:$false",
        "-wi:$false",
        "-ErrorAction Stop",
        "-ea:Stop",
        "-WarningAction Continue",
        "-wa:Continue",
        "-InformationAction Continue",
        "-infa:Continue",
        "-ProgressAction Continue",
        "-proga:Continue",
        "-ErrorVariable errors",
        "-ev:errors",
        "-WarningVariable warnings",
        "-wv:warnings",
        "-InformationVariable info",
        "-iv:info",
        "-OutVariable output",
        "-ov:output",
        "-OutBuffer 1",
        "-ob:1",
        "-PipelineVariable item",
        "-pv:item",
    ];
    for command in ["Set-Alias", "New-Alias", "sal", "nal"] {
        for parameter in parameters {
            for args in [
                format!("{parameter} -Name zap $cmd"),
                format!("-Name zap {parameter} $cmd"),
                format!("-Name zap $cmd {parameter}"),
                format!("{parameter} zap -Value $cmd"),
                format!("{parameter} zap $cmd"),
            ] {
                let definition = format!("{command} {args}");
                expect_rules(
                    &format!("$cmd='Remove-Item'; {definition}; zap -Force C:/tmp/demo"),
                    &[REMOVE_FORCE],
                );
                expect_rules(
                    &format!("{definition}; zap -Force C:/tmp/demo"),
                    &[DYNAMIC_EXECUTION],
                );
                expect_safe(&format!("$cmd='Write-Output'; {definition}; zap ok"));
                expect_safe(&definition);
            }
        }
    }
    expect_rules(
        "Set-Alias -Scope Global -Name zap Remove-Item; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
}

/// bounds deeply nested encoded commands and reports conservative evidence
#[test]
fn bounds_deeply_nested_encoded_commands_and_reports_conservative_evidence() {
    let mut command = "Remove-Item -Recurse C:/tmp/demo".to_string();
    for _ in 0..8 {
        command = format!("pwsh -EncodedCommand {}", utf16le_base64(&command));
    }
    expect_rules(&command, &[SCAN_DEPTH_EXCEEDED]);
}

/// scans malformed InvokeScript string arguments in bounded time
#[test]
fn scans_malformed_invokescript_string_arguments_in_bounded_time() {
    let command = format!(
        "$ExecutionContext.InvokeCommand.InvokeScript(\"{}",
        "`!".repeat(10000)
    );
    let assignment = format!("$payload = \"{}", "`!".repeat(10000));
    let started = Instant::now();
    expect_rules(&command, &[DYNAMIC_EXECUTION]);
    expect_safe(&assignment);
    assert!(
        started.elapsed().as_secs_f64() * 1000.0 < 4000.0 * BUILD_SLOWDOWN,
        "malformed string scan should remain below hook timeout"
    );
}

/// scans large comments and unmatched openers in bounded time
#[test]
fn scans_large_comments_and_unmatched_openers_in_bounded_time() {
    let started = Instant::now();
    expect_rules(
        &format!(
            "<# {} #>\nRemove-Item -Force C:/tmp/demo",
            "$(".repeat(40000)
        ),
        &[REMOVE_FORCE],
    );
    expect_safe(&"$(".repeat(40000));
    expect_safe(&"()".repeat(10000));
    assert!(
        started.elapsed().as_secs_f64() * 1000.0 < 2000.0 * BUILD_SLOWDOWN,
        "large malformed input should remain bounded"
    );
}

/// resolves long invoked-function chains within the hook time budget
#[test]
fn resolves_long_invoked_function_chains_within_the_hook_time_budget() {
    let definitions: Vec<String> = (0..20001)
        .map(|index| {
            let body = if index == 20000 {
                "Remove-Item -Force C:/tmp/demo".to_string()
            } else {
                format!("f{}", index + 1)
            };
            format!("function f{index} {{ {body} }}")
        })
        .collect();
    let started = Instant::now();
    expect_rules(&format!("{}; f0", definitions.join("; ")), &[REMOVE_FORCE]);
    assert!(
        started.elapsed().as_secs_f64() * 1000.0 < 4000.0 * BUILD_SLOWDOWN,
        "function resolution should remain below hook timeout"
    );
}

/// scans many sibling executable containers within the hook time budget
#[test]
fn scans_many_sibling_executable_containers_within_the_hook_time_budget() {
    let command = (0..40000)
        .map(|index| {
            if index == 39999 {
                "$(Remove-Item -Force C:/tmp/demo)"
            } else {
                "$(Write-Output safe)"
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let started = Instant::now();
    expect_rules(&command, &[REMOVE_FORCE]);
    assert!(
        started.elapsed().as_secs_f64() * 1000.0 < 4000.0 * BUILD_SLOWDOWN,
        "sibling containers should remain bounded"
    );
}

/// handles empty and non-string commands
#[test]
fn handles_empty_and_non_string_commands() {
    expect_safe("");
    expect_safe("   ");
}

/// classifies recursive and force parameters independently
#[test]
fn classifies_recursive_and_force_parameters_independently() {
    expect_rules(
        "Remove-Item -Recurse -Force C:/tmp/demo",
        &[REMOVE_RECURSE, REMOVE_FORCE],
    );
    expect_rules("Remove-Item -Recurse C:/tmp/demo", &[REMOVE_RECURSE]);
    expect_rules("Remove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
}

/// classifies PowerShell parameter abbreviations case-insensitively
#[test]
fn classifies_powershell_parameter_abbreviations_case_insensitively() {
    expect_rules(
        "REMOVE-ITEM -Rec -Fo C:/tmp/demo",
        &[REMOVE_RECURSE, REMOVE_FORCE],
    );
}

/// normalizes every PowerShell command-parameter dash character
#[test]
fn normalizes_every_powershell_command_parameter_dash_character() {
    expect_rules("Remove-Item \u{2013}Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules("Remove-Item \u{2014}Recurse C:/tmp/demo", &[REMOVE_RECURSE]);
    expect_rules("Remove-Item \u{2015}Force C:/tmp/demo", &[REMOVE_FORCE]);
}

/// normalizes PowerShell backtick obfuscation after finding executable ranges
#[test]
fn normalizes_powershell_backtick_obfuscation_after_finding_executable_ranges() {
    expect_rules("Rem`ove-Item -Rec`urse C:/tmp/demo", &[REMOVE_RECURSE]);
}

/// classifies recursive Remove-Item aliases
#[test]
fn classifies_recursive_remove_item_aliases() {
    expect_rules("ri -Recurse C:/tmp/demo", &[REMOVE_RECURSE]);
    expect_rules("rm -Recurse C:/tmp/demo", &[REMOVE_RECURSE]);
    expect_rules("rmdir -Recurse C:/tmp/demo", &[REMOVE_RECURSE]);
    expect_rules("rd -Recurse C:/tmp/demo", &[REMOVE_RECURSE]);
    expect_rules("del -Recurse C:/tmp/demo", &[REMOVE_RECURSE]);
    expect_rules("erase -Recurse C:/tmp/demo", &[REMOVE_RECURSE]);
    expect_rules(
        "rp -Force HKCU:/Software/Demo -Name setting",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Remove-ItemProperty -Force HKCU:/Software/Demo -Name setting",
        &[REMOVE_FORCE],
    );
}

/// classifies wildcard targets, including quoted provider paths
#[test]
fn classifies_wildcard_targets_including_quoted_provider_paths() {
    expect_rules("Remove-Item C:/build/*", &[REMOVE_WILDCARD]);
    expect_rules("Remove-Item \"C:/build/file?.tmp\"", &[REMOVE_WILDCARD]);
}

/// classifies splatted Remove-Item parameters
#[test]
fn classifies_splatted_remove_item_parameters() {
    expect_rules("Remove-Item @deleteParams", &[REMOVE_SPLAT]);
}

/// classifies Clear-Content, Clear-Disk, and Format-Volume
#[test]
fn classifies_clear_content_clear_disk_and_format_volume() {
    expect_rules("Clear-Content C:/tmp/log.txt", &[CLEAR_CONTENT]);
    expect_rules(
        "Clear-Disk -Number 2 -RemoveData -Confirm:$false",
        &[CLEAR_DISK],
    );
    expect_rules("Format-Volume -DriveLetter D -Force", &[FORMAT_VOLUME]);
}

/// classifies .NET directory and file deletion
#[test]
fn classifies_net_directory_and_file_deletion() {
    expect_rules(
        "[System.IO.Directory]::Delete('C:/tmp/demo', $true)",
        &[DOTNET_DIRECTORY_DELETE],
    );
    expect_rules(
        "[IO.File]::Delete('C:/tmp/demo.txt')",
        &[DOTNET_FILE_DELETE],
    );
    expect_rules(
        "[IO.Fi`le]::Delete('C:/tmp/demo.txt')",
        &[DOTNET_FILE_DELETE],
    );
}

/// classifies recursive cmd.exe deletion reached through PowerShell
#[test]
fn classifies_recursive_cmd_exe_deletion_reached_through_powershell() {
    expect_rules("cmd /c rd /s /q C:/tmp/demo", &[CMD_RECURSIVE_DELETE]);
    expect_rules(
        "cmd.exe /c del /s /q C:/tmp/demo/*",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules("cmd /c \"rd /s /q C:/tmp/demo\"", &[CMD_RECURSIVE_DELETE]);
    expect_rules("cmd /c @rd /s /q C:/tmp/demo", &[CMD_RECURSIVE_DELETE]);
    expect_rules("cmd /c --% rd /s /q C:/tmp/demo", &[CMD_RECURSIVE_DELETE]);
    expect_rules(
        "cmd /c if exist C:/tmp/demo rd /s /q C:/tmp/demo",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules("cmd /c \"(rd /s /q C:/tmp/demo)\"", &[CMD_RECURSIVE_DELETE]);
    expect_rules("cmd /c (rd /s /q C:/tmp/demo)", &[CMD_RECURSIVE_DELETE]);
    expect_rules(
        "cmd /c if /i \"x\"==\"x\" rd /s /q C:/tmp/demo",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules(
        "cmd /c for %i in (1) do rd /s /q C:/tmp/demo",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules("cmd /c call rd /s /q C:/tmp/demo", &[CMD_RECURSIVE_DELETE]);
    expect_rules(
        "cmd /c start /wait rd /s /q C:/tmp/demo",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules(
        "cmd /c if exist C:/never echo safe else rd /s /q C:/tmp/demo",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules("cmd /c if exist C:/never echo safe else if exist C:/never echo safe else rd /s /q C:/tmp/demo", &[CMD_RECURSIVE_DELETE]);
    expect_rules(
        "cmd /c for %i in (1) do if exist C:/never echo safe else rd /s /q C:/tmp/demo",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules(
        "cmd /c call call rd /s /q C:/tmp/demo",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules(
        "cmd /c start \"job\" /wait cmd /c rd /s /q C:/tmp/demo",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules("cmd /c >nul rd /s /q C:/tmp/demo", &[CMD_RECURSIVE_DELETE]);
    expect_rules(
        "cmd /c if /i \"x\" EQU \"x\" rd /s /q C:/tmp/demo",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules(
        "cmd /c if 1 NEQ 2 rd /s /q C:/tmp/demo",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules(
        "cmd /c if /i \"x\" EQU \"x\" if 1 NEQ 2 rd /s /q C:/tmp/demo",
        &[CMD_RECURSIVE_DELETE],
    );
}

/// classifies pipeline recursion evidence upstream of Remove-Item
#[test]
fn classifies_pipeline_recursion_evidence_upstream_of_remove_item() {
    expect_rules(
        "Get-ChildItem C:/tmp -Recurse | Remove-Item",
        &[PIPELINE_RECURSE],
    );
}

/// does not resolve earlier invocations from later scalar assignments
#[test]
fn does_not_resolve_earlier_invocations_from_later_scalar_assignments() {
    expect_rules(
        "pwsh -Command \"$payload\"; $payload = 'Write-Output ok'",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "pwsh -Command:$payload; $payload = 'Write-Output ok'",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "pwsh -EncodedCommand:$payload; $payload = 'Write-Output ok'",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "Invoke-Expression $payload; $payload = 'Write-Output ok'",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "& $payload; $payload = 'Write-Output ok'",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "pwsh -Command \"$payload\"; $payload = \"Remove-Item -Force C:/tmp/demo\"",
        &[DYNAMIC_EXECUTION],
    );
    expect_safe("$payload = \"Write-Output ok\"; pwsh -Command \"$payload\"");
}

/// resolves scalar values supplied to aliases and shell stdin
#[test]
fn resolves_scalar_values_supplied_to_aliases_and_shell_stdin() {
    expect_rules(
        "$cmd='Remove-Item'; Set-Alias zap $cmd; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cmd='Remove-Item'; New-Alias -Name zap -Value $cmd; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cmd='Remove-Item'; Set-Alias -Name zap -Value:$cmd; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cmd='Remove-Item'; Set-Alias zap \"$cmd\"; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$payload='Remove-Item -Force C:/tmp/demo'; $payload | pwsh -Command -",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$payload='Remove-Item -Force C:/tmp/demo'; Write-Output $payload | pwsh -Command -",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$payload='Remove-Item -Force C:/tmp/demo'; \"$payload\" | pwsh -Command -",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$payload='Remove-Item -Force C:/tmp/demo'; Write-Output \"$payload\" | pwsh -Command -",
        &[REMOVE_FORCE],
    );
    expect_safe("Set-Alias zap $runtimeCommand");
    expect_safe("$cmd='Write-Output'; Set-Alias zap $cmd; zap ok");
    expect_safe("$payload='Write-Output ok'; $payload | pwsh -Command -");
    expect_safe("$payload='Remove-Item -Force C:/tmp/demo'; '$payload' | pwsh -Command -");
    expect_safe("$cmd='Remove-Item'; Set-Alias zap '$cmd'; zap -Force C:/tmp/demo");
}

/// binds remaining alias positional arguments after named parameters
#[test]
fn binds_remaining_alias_positional_arguments_after_named_parameters() {
    expect_rules(
        "$cmd='Remove-Item'; Set-Alias -Name zap $cmd; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Set-Alias -Name zap $cmd; zap -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "Set-Alias -Name zap $cmd; zap -Force C:/tmp/demo; $cmd='Write-Output'",
        &[DYNAMIC_EXECUTION],
    );
    expect_safe("$cmd='Write-Output'; Set-Alias -Name zap $cmd; zap ok");
    expect_safe("Set-Alias -Name zap $cmd");
    expect_rules(
        "$cmd='Remove-Item'; New-Alias -Name:zap $cmd; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "New-Alias -Name:zap $cmd; zap -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "New-Alias -Name:zap $cmd; zap -Force C:/tmp/demo; $cmd='Write-Output'",
        &[DYNAMIC_EXECUTION],
    );
    expect_safe("$cmd='Write-Output'; New-Alias -Name:zap $cmd; zap ok");
    expect_safe("New-Alias -Name:zap $cmd");
    expect_rules(
        "$cmd='Remove-Item'; Set-Alias -Value $cmd zap; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Set-Alias -Value $cmd zap; zap -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "Set-Alias -Value $cmd zap; zap -Force C:/tmp/demo; $cmd='Write-Output'",
        &[DYNAMIC_EXECUTION],
    );
    expect_safe("$cmd='Write-Output'; Set-Alias -Value $cmd zap; zap ok");
    expect_safe("Set-Alias -Value $cmd zap");
    expect_rules(
        "$cmd='Remove-Item'; New-Alias zap -Value:$cmd; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "New-Alias zap -Value:$cmd; zap -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "New-Alias zap -Value:$cmd; zap -Force C:/tmp/demo; $cmd='Write-Output'",
        &[DYNAMIC_EXECUTION],
    );
    expect_safe("$cmd='Write-Output'; New-Alias zap -Value:$cmd; zap ok");
    expect_safe("New-Alias zap -Value:$cmd");
    expect_rules(
        "Set-Alias -Name zap Remove-Item; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Set-Alias -Value Remove-Item zap; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_safe("$cmd='Remove-Item'; Set-Alias -Name zap '$cmd'; zap -Force C:/tmp/demo");
}

/// gates invoked aliases with unsupported or ambiguous parameter binding
#[test]
fn gates_invoked_aliases_with_unsupported_or_ambiguous_parameter_binding() {
    expect_rules(
        "Set-Alias -Unknown demo -Name zap Write-Output; zap ok",
        &[DYNAMIC_EXECUTION],
    );
    expect_safe("Set-Alias -Unknown demo -Name zap Write-Output; Write-Output ok");
    expect_rules(
        "Set-Alias -Unknown demo zap Write-Output; zap ok",
        &[DYNAMIC_EXECUTION],
    );
    expect_safe("Set-Alias -Unknown demo zap Write-Output; Write-Output ok");
    expect_rules(
        "Set-Alias -Name zap -V Write-Output; zap ok",
        &[DYNAMIC_EXECUTION],
    );
    expect_safe("Set-Alias -Name zap -V Write-Output; Write-Output ok");
    expect_rules(
        "Set-Alias -Name zap -Option AllScope extra Write-Output; zap ok",
        &[DYNAMIC_EXECUTION],
    );
    expect_safe("Set-Alias -Name zap -Option AllScope extra Write-Output; Write-Output ok");
    expect_rules(
        "Set-Alias -Name zap @parameters; zap ok",
        &[DYNAMIC_EXECUTION],
    );
    expect_safe("Set-Alias -Name zap @parameters; Write-Output ok");
}

/// gates unresolved aliases and stdin without using later or reassigned scalars
#[test]
fn gates_unresolved_aliases_and_stdin_without_using_later_or_reassigned_scalars() {
    expect_rules(
        "Set-Alias zap $cmd; zap -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "Set-Alias zap $cmd; zap -Force C:/tmp/demo; $cmd='Write-Output'",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "$cmd='Remove-Item'; Set-Alias zap $cmd; $cmd='Write-Output'; zap -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules("$payload | pwsh -Command -", &[DYNAMIC_EXECUTION]);
    expect_rules(
        "Write-Output $payload | pwsh -Command -",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "$payload | pwsh -Command -; $payload='Write-Output ok'",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules("$payload='Remove-Item -Force C:/tmp/demo'; $payload | pwsh -Command -; $payload='Write-Output ok'", &[DYNAMIC_EXECUTION]);
}

/// classifies powershell and pwsh command payloads recursively
#[test]
fn classifies_powershell_and_pwsh_command_payloads_recursively() {
    expect_rules(
        "powershell -Command \"Remove-Item -Recurse C:/tmp/demo\"",
        &[REMOVE_RECURSE],
    );
    expect_rules("pwsh -c 'Remove-Item -Force C:/tmp/demo'", &[REMOVE_FORCE]);
    expect_rules(
        "cmd /c pwsh -Command \"Remove-Item -Force C:/tmp/demo\"",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "'Remove-Item -Force C:/tmp/demo' | pwsh -Command -",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Write-Output 'Remove-Item -Force C:/tmp/demo' | pwsh -Command -",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "@('Remove-Item -Force C:/tmp/demo') | pwsh -Command -",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "@'\nRemove-Item -Force C:/tmp/demo\n'@ | pwsh -Command -",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "@'\nRemove-Item -Force C:/tmp/demo\n'@ | pwsh -NoProfile -Command -",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Write-Output \"[IO.File]::Delete('C:/tmp/demo')\" | pwsh -Command -",
        &[DOTNET_FILE_DELETE],
    );
    expect_rules(
        "pwsh -CommandWithArgs \"Remove-Item -Force C:/tmp/demo\"",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "pwsh -cwa \"Remove-Item -Force C:/tmp/demo\"",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "pwsh -Command:\"Remove-Item -Force C:/tmp/demo\"",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "pwsh -Command:Remove-Item -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Start-Process pwsh -ArgumentList '-NoProfile -Command \"Remove-Item -Force C:/tmp/demo\"'",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Start-Process pwsh -ArgumentList '-NoProfile','-Command','Remove-Item -Force C:/tmp/demo'",
        &[REMOVE_FORCE],
    );
    expect_rules("Start-Process -FilePath pwsh -ArgumentList '-NoProfile', '-Command', 'Remove-Item -Force C:/tmp/demo'", &[REMOVE_FORCE]);
    expect_rules(
        "saps pwsh -ArgumentList '-NoProfile','-c','Remove-Item -Force C:/tmp/demo'",
        &[REMOVE_FORCE],
    );
    expect_rules("Start-Process pwsh -ArgumentList @('-NoProfile','-Command','Remove-Item -Force C:/tmp/demo')", &[REMOVE_FORCE]);
    expect_rules(
        "Start-Process pwsh '-Command \"Remove-Item -Force C:/tmp/demo\"'",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Start-Process pwsh -Args '-Command \"Remove-Item -Force C:/tmp/demo\"'",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Start-Process -FilePath:pwsh -ArgumentList '-Command \"Remove-Item -Force C:/tmp/demo\"'",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Start-Process pwsh -ArgumentList:'-Command \"Remove-Item -Force C:/tmp/demo\"'",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Start-Process -Fi:pwsh -Arg:'-Command \"Remove-Item -Force C:/tmp/demo\"'",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Start-Process -ArgumentList '-Command \"Remove-Item -Force C:/tmp/demo\"' -FilePath pwsh",
        &[REMOVE_FORCE],
    );
    expect_rules("Start-Process -WindowStyle Hidden pwsh -ArgumentList '-Command \"Remove-Item -Force C:/tmp/demo\"'", &[REMOVE_FORCE]);
    expect_rules("Start-Process -WorkingDirectory C:/tmp pwsh -ArgumentList '-Command \"Remove-Item -Force C:/tmp/demo\"'", &[REMOVE_FORCE]);
    expect_rules(
        "Start-Process pwsh '-NoProfile','-Command','Remove-Item -Force C:/tmp/demo'",
        &[REMOVE_FORCE],
    );
    expect_rules("Start-Process pwsh -ArgumentList @('-NoProfile',('-Command'),('Remove-Item -Force C:/tmp/demo'))", &[REMOVE_FORCE]);
    expect_rules(
        "Start-Process cmd -ArgumentList '/c rd /s /q C:/tmp/demo'",
        &[CMD_RECURSIVE_DELETE],
    );
    expect_rules("$params=@{FilePath='pwsh';ArgumentList='-Command \"Remove-Item -Force C:/tmp/demo\"'}; Start-Process @params", &[DYNAMIC_EXECUTION]);
    expect_rules("$global:params=@{FilePath='pwsh';ArgumentList='-Command \"Remove-Item -Force C:/tmp/demo\"'}; Start-Process @global:params", &[DYNAMIC_EXECUTION]);
    expect_rules(
        "$shell='pwsh'; 'Remove-Item -Force C:/tmp/demo' | & $shell -Command -",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "@'\nRemove-Item -Force C:/tmp/demo\n'@ | & pwsh -Command -",
        &[REMOVE_FORCE],
    );
}

/// classifies UTF-16LE EncodedCommand payloads
#[test]
fn classifies_utf_16le_encodedcommand_payloads() {
    expect_rules(
        "pwsh -EncodedCommand UgBlAG0AbwB2AGUALQBJAHQAZQBtACAAQwA6AC8AdABtAHAALwBkAGUAbQBvAC8AKgA=",
        &[REMOVE_WILDCARD],
    );
    expect_rules(
        "pwsh -EncodedCommand:UgBlAG0AbwB2AGUALQBJAHQAZQBtACAAQwA6AC8AdABtAHAALwBkAGUAbQBvAC8AKgA=",
        &[REMOVE_WILDCARD],
    );
    expect_rules("$payload='UgBlAG0AbwB2AGUALQBJAHQAZQBtACAAQwA6AC8AdABtAHAALwBkAGUAbQBvAC8AKgA='; pwsh -EncodedCommand:$payload", &[REMOVE_WILDCARD]);
    expect_rules("pwsh -EncodedCommand $runtimePayload", &[DYNAMIC_EXECUTION]);
    expect_safe("$payload='UgBlAG0AbwB2AGUALQBJAHQAZQBtACAAQwA6AC8AdABtAHAALwBkAGUAbQBvAC8AKgA='; pwsh -EncodedCommand:`$payload");
    expect_safe("$payload='UgBlAG0AbwB2AGUALQBJAHQAZQBtACAAQwA6AC8AdABtAHAALwBkAGUAbQBvAC8AKgA='; pwsh -EncodedCommand:'$payload'");
}

/// ignores an invalid EncodedCommand payload without throwing
#[test]
fn ignores_an_invalid_encodedcommand_payload_without_throwing() {
    classify("pwsh -EncodedCommand %%%not-base64%%%");
    expect_safe("pwsh -EncodedCommand %%%not-base64%%%");
}

/// classifies destructive commands in executable PowerShell containers
#[test]
fn classifies_destructive_commands_in_executable_powershell_containers() {
    expect_rules("& { Remove-Item -Force C:/tmp/demo }", &[REMOVE_FORCE]);
    expect_rules(
        "if ($true) { Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "ForEach-Object { Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules("@(Remove-Item -Force C:/tmp/demo)", &[REMOVE_FORCE]);
    expect_rules("(Remove-Item -Force C:/tmp/demo)", &[REMOVE_FORCE]);
    expect_rules(
        "pwsh -Command \"& { Remove-Item -Force C:/tmp/demo }\"",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "pwsh -Command { Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "switch ($x) { default { Remove-Item -Force C:/tmp/demo } }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "switch ($x) { 'match' { Remove-Item -Force C:/tmp/demo } }",
        &[REMOVE_FORCE],
    );
    expect_rules("& ({ Remove-Item -Force C:/tmp/demo })", &[REMOVE_FORCE]);
    expect_rules("& $( { Remove-Item -Force C:/tmp/demo } )", &[REMOVE_FORCE]);
    expect_rules(
        "Invoke-Command -ScriptBlock ({ Remove-Item -Force C:/tmp/demo })",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "ForEach-Object -Process ({ Remove-Item -Force C:/tmp/demo })",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "function cleanup { Remove-Item -Force C:/tmp/demo }; cleanup",
        &[REMOVE_FORCE],
    );
}

/// preserves executable context through spacing and nested grouping
#[test]
fn preserves_executable_context_through_spacing_and_nested_grouping() {
    expect_rules("&                                                                                                                                                                                                                                                                                                            { Remove-Item -Force C:/tmp/demo }", &[REMOVE_FORCE]);
    expect_rules("& (({ Remove-Item -Force C:/tmp/demo }))", &[REMOVE_FORCE]);
    expect_rules(
        "pwsh -Command (({ Remove-Item -Force C:/tmp/demo }))",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "{ Remove-Item -Force C:/tmp/demo }.Invoke()",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "{ Remove-Item -Force C:/tmp/demo }.InvokeReturnAsIs()",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "{ Remove-Item -Force C:/tmp/demo }.Inv`oke()",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "{ Remove-Item -Force C:/tmp/demo }.'Invoke'()",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "{ Remove-Item -Force C:/tmp/demo }.InvokeWithContext($null, $null, @())",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "{ Remove-Item -Force C:/tmp/demo } `\n.Invoke()",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "{ Remove-Item -Force C:/tmp/demo }.GetNewClosure().Invoke()",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "{ Remove-Item -Force C:/tmp/demo }.GetNewClosure().GetNewClosure().Invoke()",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "{ Remove-Item -Force C:/tmp/demo }.'GetNewClosure'().Invoke()",
        &[REMOVE_FORCE],
    );
}

/// classifies invoked functions and filters across executable containers
#[test]
fn classifies_invoked_functions_and_filters_across_executable_containers() {
    expect_rules(
        "function cleanup { Remove-Item -Force C:/tmp/demo }; if ($true) { cleanup }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "function cleanup { Remove-Item -Force C:/tmp/demo }; $(cleanup)",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "filter cleanup { Remove-Item -Force C:/tmp/demo }; 1 | cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "1 | foreach { Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "1 | where { Remove-Item -Force C:/tmp/demo; $true }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "1 | Microsoft.PowerShell.Core\\ForEach-Object { Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
}

/// distinguishes foreach statements from the pipeline alias
#[test]
fn distinguishes_foreach_statements_from_the_pipeline_alias() {
    expect_safe("foreach ($r in 'aaaaaaaaaaaaa') { $r }");
    expect_safe("foreach ($r in 'aaaaaaaaaaaaaa') { $r }");
    expect_safe("foreach ($s in 'BTCUSDT','ETHUSDT','SOLUSDT') { $s }");
    expect_rules(
        "foreach ($r in 'aaaaaaaaaaaaaa') { Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "foreach ($r in 'aaaaaaaaaaaaaa') {}; Remove-Item -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "1 | foreach { Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "1 | foreach ({ Remove-Item -Force C:/tmp/demo })",
        &[REMOVE_FORCE],
    );
}

/// foreach headers and nested bodies retain destructive scanning
#[test]
fn foreach_headers_and_nested_bodies_retain_destructive_scanning() {
    expect_rules(
        "foreach ($x in $(Remove-Item -Force C:/tmp/demo)) { $x }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "foreach ($x in (Remove-Item -Force C:/tmp/demo)) { $x }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "FoReAcH  \n ($x in @(\"a\")) { Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules("Get-Date; foreach ($x in \"a\") { foreach ($y in \"b\") { Remove-Item -Force C:/tmp/demo } }", &[REMOVE_FORCE]);
    expect_safe("FoReAcH \n ($x in @(\"a\", \"b\")) { $x }");
    expect_safe("Get-Date; foreach ($x in \"a\") { $x }");
    expect_safe("foreach ($x in @({ Remove-Item -Force C:/tmp/demo })) { $x }");
    expect_safe("Write-Output \"foreach ($x in Remove-Item -Force C:/tmp/demo)\"");
}

/// short dynamic groups preserve following command boundaries
#[test]
fn short_dynamic_groups_preserve_following_command_boundaries() {
    expect_rules(
        "iex ($a)\nRemove-Item -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION, REMOVE_FORCE],
    );
    expect_rules(
        "iex ($a) | Remove-Item -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION, REMOVE_FORCE],
    );
    expect_rules(
        "& ($a); iex ($b); Remove-Item -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION, REMOVE_FORCE],
    );
}

/// resolved scalar output longer than its group preserves following commands
#[test]
fn resolved_scalar_output_longer_than_its_group_preserves_following_commands() {
    expect_rules(
        "$name='Remove-Item'; & $($name) -Force C:/tmp/demo; Clear-Content C:/tmp/demo",
        &[REMOVE_FORCE, CLEAR_CONTENT],
    );
}

/// classifies invoked static script-block variables but leaves assignments inert
#[test]
fn classifies_invoked_static_script_block_variables_but_leaves_assignments_inert() {
    expect_safe("$cleanup = { Remove-Item -Force C:/tmp/demo }");
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; & $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; $cleanup.Invoke()",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "${cleanup} = { Remove-Item -Force C:/tmp/demo }; & ${cleanup}",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; Invoke-Command -ScriptBlock $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; 1 | ForEach-Object -Process $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; Start-Job -ScriptBlock $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; Measure-Command -Expression $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; Register-EngineEvent x -Action $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; Invoke-Command $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; 1 | ForEach-Object $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; Start-Job $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; Measure-Command $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; $cleanup.GetNewClosure().Invoke()",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "${cleanup} = { Remove-Item -Force C:/tmp/demo }; ${cleanup}.GetNewClosure().Invoke()",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; icm -ScriptBlock $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; sajb -ScriptBlock $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; Trace-Command demo -Expression $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; Invoke-Command -NoNewScope $cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cleanup = { Remove-Item -Force C:/tmp/demo }; 1 | ForEach-Object -Begin {} $cleanup",
        &[REMOVE_FORCE],
    );
}

/// classifies static command results reached through the call operator
#[test]
fn classifies_static_command_results_reached_through_the_call_operator() {
    expect_rules("& ('Remove-Item') -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules("& $('Remove-Item') -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules("& (('Remove-Item')) -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules("& $(( 'Remove-Item')) -Force C:/tmp/demo", &[REMOVE_FORCE]);
}

/// classifies assignments, hashtables, and multiline executable blocks
#[test]
fn classifies_assignments_hashtables_and_multiline_executable_blocks() {
    expect_rules("$x = Remove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules(
        "$h = @{ x = $(Remove-Item -Force C:/tmp/demo) }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "if ($true)\n{ Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "switch ($x)\n{ default { Remove-Item -Force C:/tmp/demo } }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "function cleanup\n{ Remove-Item -Force C:/tmp/demo }; cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "if ($true) `\n{ Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$null = Clear-Disk -Number 2 -RemoveData -Confirm:$false",
        &[CLEAR_DISK],
    );
}

/// classifies compact, scoped, indexed, property, and return execution
#[test]
fn classifies_compact_scoped_indexed_property_and_return_execution() {
    expect_rules("$result=Remove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules(
        "[object]$result=Remove-Item -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$script:x = Remove-Item -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules("${x} = Remove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules("$x[0] = Remove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules("$x.Value = Remove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules("$x,$y = Remove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules("return Remove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules(
        "$script:cleanup = { Remove-Item -Force C:/tmp/demo }; & $script:cleanup",
        &[REMOVE_FORCE],
    );
}

/// classifies named function blocks and sibling consumer blocks
#[test]
fn classifies_named_function_blocks_and_sibling_consumer_blocks() {
    expect_rules(
        "function cleanup { begin { Remove-Item -Force C:/tmp/demo } }; cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "function cleanup { process { Remove-Item -Force C:/tmp/demo } }; 1 | cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "workflow cleanup { Remove-Item -Force C:/tmp/demo }; cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "1 | ForEach-Object { Write-Output safe } { Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Trace-Command demo -Expression { Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Register-EngineEvent demo -Action { Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Register-EngineEvent demo -Action:{ Remove-Item -Force C:/tmp/demo }",
        &[REMOVE_FORCE],
    );
    expect_rules("class Cleanup { static [void] Run() { Remove-Item -Force C:/tmp/demo } }; [Cleanup]::Run()", &[REMOVE_FORCE]);
    expect_rules(
        "class Cleanup { Cleanup() { Remove-Item -Force C:/tmp/demo } }; [Cleanup]::new()",
        &[REMOVE_FORCE],
    );
    expect_rules("class Cleanup { Cleanup() { Remove-Item -Force C:/tmp/demo } }; New-Object -TypeName Cleanup", &[REMOVE_FORCE]);
    expect_rules(
        "class Cleanup { Cleanup() { Remove-Item -Force C:/tmp/demo } }; New-Object Cleanup",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "class Cleanup { Cleanup() { Remove-Item -Force C:/tmp/demo } }; New-Object ([Cleanup])",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "class Cleanup { Cleanup() { Remove-Item -Force C:/tmp/demo } }; New-Object ('Cleanup')",
        &[REMOVE_FORCE],
    );
    expect_rules("class Cleanup { Cleanup() { Remove-Item -Force C:/tmp/demo } }; [Activator]::CreateInstance([Cleanup])", &[REMOVE_FORCE]);
    expect_rules("$type = 'Cleanup'; class Cleanup { Cleanup() { Remove-Item -Force C:/tmp/demo } }; New-Object $type", &[REMOVE_FORCE]);
}

/// classifies static execution primitives
#[test]
fn classifies_static_execution_primitives() {
    expect_rules("iex 'Remove-Item -Force C:/tmp/demo'", &[REMOVE_FORCE]);
    expect_rules(
        "Invoke-Expression 'Remove-Item -Force C:/tmp/demo'",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "& ([scriptblock]::Create('Remove-Item -Force C:/tmp/demo'))",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "Invoke-Expression @'\nRemove-Item -Force C:/tmp/demo\n'@",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "[scriptblock]::Create(@'\nRemove-Item -Force C:/tmp/demo\n'@).Invoke()",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "& (@'\nRemove-Item\n'@) -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cmd = 'Remove-Item -Force C:/tmp/demo'; Invoke-Expression $cmd",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cmd='Remove-Item -Force C:/tmp/demo'; iex $cmd",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$cmd = 'Remove-Item -Force C:/tmp/demo'; & ([scriptblock]::Create($cmd))",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$name = 'Remove-Item'; & $name -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules("$args = '-Command \"Remove-Item -Force C:/tmp/demo\"'; Start-Process pwsh -ArgumentList $args", &[REMOVE_FORCE]);
    expect_rules(
        "$payload = 'Remove-Item -Force C:/tmp/demo'; pwsh -Command $payload",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$payload = 'Remove-Item -Force C:/tmp/demo'; pwsh -Command \"$payload\"",
        &[REMOVE_FORCE],
    );
    expect_rules("$payload = 'Remove-Item -Force C:/tmp/demo'; pwsh -Command \"Write-Output ready; $payload\"", &[REMOVE_FORCE]);
    expect_rules("$payload = 'Remove-Item -Force C:/tmp/demo'; pwsh -Command \"Write-Output ready; $($payload)\"", &[REMOVE_FORCE]);
    expect_rules(
        "$payload = 'Remove-Item -Force C:/tmp/demo'; pwsh -Command:$payload",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$payload = 'Remove-Item'; pwsh -Command $payload -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$payload = \"Remove-Item `\n-Force C:/tmp/demo\"; pwsh -Command $payload",
        &[REMOVE_FORCE],
    );
    expect_rules("Invoke-Expression $runtimeValue", &[DYNAMIC_EXECUTION]);
    expect_rules("pwsh -Command $runtimeValue", &[DYNAMIC_EXECUTION]);
    expect_rules(
        "pwsh -Command \"Write-Output ready; $runtimeValue\"",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "pwsh -Command \"Write-Output ready; $($runtimeValue)\"",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "pwsh -Command $runtimeValue -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION],
    );
    expect_safe("$payload = 'Remove-Item -Force C:/tmp/demo'; pwsh -Command '$payload'");
    expect_safe(
        "$payload = 'Remove-Item -Force C:/tmp/demo'; pwsh -Command \"Write-Output `$payload\"",
    );
    expect_safe("$payload = 'Remove-Item -Force C:/tmp/demo'; pwsh -Command:`$payload");
    expect_safe("$payload = 'Remove-Item -Force C:/tmp/demo'; pwsh -Command:'$payload'");
    expect_rules(
        "Start-Process pwsh -ArgumentList $runtimeArgs",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "$cmd='Remove-'; $cmd+='Item'; & $cmd -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "$verb='Remove'; $cmd=\"${verb}-Item\"; & $cmd -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "& (Get-Command Remove-Item) -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "iex ($a); Remove-Item -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION, REMOVE_FORCE],
    );
    expect_rules(
        "Invoke-Expression ($a); Remove-Item -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION, REMOVE_FORCE],
    );
    expect_rules(
        "& ($a); Remove-Item -Force C:/tmp/demo",
        &[DYNAMIC_EXECUTION, REMOVE_FORCE],
    );
    expect_rules(
        "iex ('Remove-'+'Item -Force C:/tmp/demo')",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules(
        "iex ('{0}-Item -Force C:/tmp/demo' -f 'Remove')",
        &[DYNAMIC_EXECUTION],
    );
    expect_rules("$cleanup={ Remove-Item -Force C:/tmp/demo }; Invoke-Command -ScriptBlock (Get-Variable cleanup -ValueOnly)", &[DYNAMIC_EXECUTION]);
    expect_rules(
        "Set-Alias zap Remove-Item; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "New-Alias -Name zap -Value Remove-Item; zap -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "$ExecutionContext.InvokeCommand.InvokeScript('Remove-Item -Force C:/tmp/demo')",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "${ExecutionContext}.InvokeCommand.InvokeScript('Remove-Item -Force C:/tmp/demo')",
        &[REMOVE_FORCE],
    );
    expect_rules("$ExecutionContext.InvokeCommand.InvokeScript(\"Write-Output safe; `\nRemove-Item -Force C:/tmp/demo\")", &[REMOVE_FORCE]);
    expect_rules("$ExecutionContext.InvokeCommand.InvokeScript(\"Write-Output safe; `\rRemove-Item -Force C:/tmp/demo\")", &[REMOVE_FORCE]);
}

/// classifies command names composed from static subexpression output
#[test]
fn classifies_command_names_composed_from_static_subexpression_output() {
    expect_rules(
        "Remove-$(Write-Output Item) -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules("Clear-$(echo Disk) -Number 2", &[CLEAR_DISK]);
    expect_rules("Format-$(echo Volume) -DriveLetter D", &[FORMAT_VOLUME]);
    expect_rules("r$(echo m) -Force C:/tmp/demo", &[REMOVE_FORCE]);
}

/// classifies executable containers inside EncodedCommand payloads
#[test]
fn classifies_executable_containers_inside_encodedcommand_payloads() {
    expect_rules("pwsh -EncodedCommand JgAgAHsAIABSAGUAbQBvAHYAZQAtAEkAdABlAG0AIAAtAEYAbwByAGMAZQAgAEMAOgAvAHQAbQBwAC8AZABlAG0AbwAgAH0A", &[REMOVE_FORCE]);
}

/// classifies destructive commands in unquoted subexpressions
#[test]
fn classifies_destructive_commands_in_unquoted_subexpressions() {
    expect_rules(
        "Write-Output $(Remove-Item -Force C:/tmp/demo)",
        &[REMOVE_FORCE],
    );
}

/// classifies destructive commands in double-quoted subexpressions
#[test]
fn classifies_destructive_commands_in_double_quoted_subexpressions() {
    expect_rules(
        "Write-Output \"$(Remove-Item -Recurse C:/tmp/demo)\"",
        &[REMOVE_RECURSE],
    );
}

/// classifies recursively nested subexpressions
#[test]
fn classifies_recursively_nested_subexpressions() {
    expect_rules(
        "Write-Output \"$(Write-Output $(Remove-Item -Force C:/tmp/demo))\"",
        &[REMOVE_FORCE],
    );
}

/// classifies sibling subexpressions without duplicating rule IDs
#[test]
fn classifies_sibling_subexpressions_without_duplicating_rule_ids() {
    expect_rules(
        "Write-Output $(Remove-Item -Force C:/one) $(Remove-Item -Force C:/two)",
        &[REMOVE_FORCE],
    );
}

/// keeps quoted delimiters inside subexpressions from splitting commands
#[test]
fn keeps_quoted_delimiters_inside_subexpressions_from_splitting_commands() {
    expect_rules(
        "Write-Output $(Write-Output \"safe;|&\"; Remove-Item -Force \"C:/tmp/a;b/*\")",
        &[REMOVE_FORCE, REMOVE_WILDCARD],
    );
}

/// keeps a quoted closing parenthesis inside a subexpression body
#[test]
fn keeps_a_quoted_closing_parenthesis_inside_a_subexpression_body() {
    expect_rules(
        "Write-Output $(Write-Output \")\"; Remove-Item -Force C:/tmp/demo)",
        &[REMOVE_FORCE],
    );
}

/// keeps double-quoted apostrophes from suppressing executable subexpressions
#[test]
fn keeps_double_quoted_apostrophes_from_suppressing_executable_subexpressions() {
    expect_rules(
        "Write-Output \"it's $(Remove-Item -Force C:/tmp/demo)\"",
        &[REMOVE_FORCE],
    );
}

/// treats subexpression text inside single quotes as literal
#[test]
fn treats_subexpression_text_inside_single_quotes_as_literal() {
    expect_safe("Write-Output '$(Remove-Item -Force C:/tmp/demo)'");
}

/// treats a backtick-escaped subexpression inside double quotes as literal
#[test]
fn treats_a_backtick_escaped_subexpression_inside_double_quotes_as_literal() {
    expect_safe("Write-Output \"`$(Remove-Item -Force C:/tmp/demo)\"");
}

/// respects literal and expandable PowerShell here-strings
#[test]
fn respects_literal_and_expandable_powershell_here_strings() {
    expect_safe("@'\nliteral's Remove-Item -Force C:/tmp/demo\n'@");
    expect_safe("Write-Output \"@'\nRemove-Item -Force C:/tmp/demo\n'@\"");
    expect_rules(
        "@\"\n$(Remove-Item -Force C:/tmp/demo)\n\"@",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "@\"\n\" # $(Remove-Item -Force C:/tmp/demo)\n\"@",
        &[REMOVE_FORCE],
    );
    expect_safe("@\"\n\" # literal Remove-Item -Force C:/tmp/demo\n\"@");
}

/// normalizes PowerShell smart quotes before lexical analysis
#[test]
fn normalizes_powershell_smart_quotes_before_lexical_analysis() {
    expect_rules(
        "& \u{2018}Remove-Item\u{2019} -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "& \u{201a}Remove-Item\u{201a} -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "& \u{201b}Remove-Item\u{201b} -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_rules(
        "& \u{201e}Remove-Item\u{201e} -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_safe("Write-Output \u{2018}$(Remove-Item -Force C:/tmp/demo)\u{2019}");
    expect_safe("Write-Output \u{201a}$(Remove-Item -Force C:/tmp/demo)\u{201a}");
}

/// does not treat a backslash as an escape for an executable subexpression
#[test]
fn does_not_treat_a_backslash_as_an_escape_for_an_executable_subexpression() {
    expect_rules(
        "Write-Output \\$(Remove-Item -Force C:/tmp/demo)",
        &[REMOVE_FORCE],
    );
}

/// handles backtick line continuations before destructive parameters
#[test]
fn handles_backtick_line_continuations_before_destructive_parameters() {
    expect_rules("Remove-Item `\n-Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules("Remove-Item `\r\n-Force C:/tmp/demo", &[REMOVE_FORCE]);
}

/// ignores comment syntax without letting it poison following parser state
#[test]
fn ignores_comment_syntax_without_letting_it_poison_following_parser_state() {
    expect_rules("# (\nRemove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules("<# ( #>\nRemove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules(
        "<# ignored <# #> Remove-Item -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
    expect_safe("Write-Output safe # ; Remove-Item -Force C:/tmp/demo");
    expect_safe("Write-Output safe# | Remove-Item -Force C:/tmp/demo");
    expect_safe("# [IO.File]::Delete('C:/tmp/demo')");
    expect_rules(
        "# @\"\nRemove-Item -Force C:/tmp/demo\n\"@",
        &[REMOVE_FORCE],
    );
    expect_rules("${a#b}=1; Remove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
    expect_rules("${a<#b}=1; Remove-Item -Force C:/tmp/demo", &[REMOVE_FORCE]);
}

/// allows plain non-recursive, non-forced, non-wildcard Remove-Item
#[test]
fn allows_plain_non_recursive_non_forced_non_wildcard_remove_item() {
    expect_safe("Remove-Item C:/tmp/notes.txt");
}

/// allows benign PowerShell and non-recursive cmd commands
#[test]
fn allows_benign_powershell_and_non_recursive_cmd_commands() {
    expect_safe("Get-ChildItem C:/tmp");
    expect_safe("Get-Date");
    expect_safe("cmd /c del C:/tmp/notes.txt");
    expect_safe("cmd /c echo rd /s /q C:/tmp/demo");
    expect_safe("cmd /c \"echo safe ^& rd /s /q C:/tmp/demo\"");
    expect_safe("function cleanup { Remove-Item -Force C:/tmp/demo }; 'cleanup'");
    expect_safe("Write-Output safe`nRemove-Item -Force C:/tmp/demo");
}

/// allows explicitly false destructive switches and inert script blocks
#[test]
fn allows_explicitly_false_destructive_switches_and_inert_script_blocks() {
    expect_safe("Remove-Item -Force:$false C:/tmp/demo");
    expect_safe("Remove-Item -Force:$null C:/tmp/demo");
    expect_safe("Remove-Item -Recurse:$false C:/tmp/demo");
    expect_safe("Remove-Item '-Force'");
    expect_safe("Remove-Item -LiteralPath 'C:/tmp/file*.txt'");
    expect_safe("{ Remove-Item -Force C:/tmp/demo }");
    expect_safe("function cleanup { Remove-Item -Force C:/tmp/demo }");
}

/// treats backticks literally inside single-quoted strings
#[test]
fn treats_backticks_literally_inside_single_quoted_strings() {
    expect_rules(
        "Write-Output 'safe`'; Remove-Item -Force C:/tmp/demo",
        &[REMOVE_FORCE],
    );
}

/// handles a trailing backtick without throwing or inventing a finding
#[test]
fn handles_a_trailing_backtick_without_throwing_or_inventing_a_finding() {
    classify("Write-Output safe`");
    expect_safe("Write-Output safe`");
}
