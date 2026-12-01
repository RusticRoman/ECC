mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use support::{run_hook, temp_dir};

const HOOK: &str = "pre:observe:continuous-learning";

fn plugin_root_with_fake_observe() -> PathBuf {
    let root = temp_dir("observe-runner");
    let script = root.join("skills/continuous-learning-v2/hooks/observe.sh");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(
        &script,
        "#!/usr/bin/env bash\ninput=\"$(cat)\"\nprintf \"phase=%s input=%s root=%s\" \"$1\" \"$input\" \"${CLAUDE_PLUGIN_ROOT:-}\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    root
}

fn root_env(root: &Path) -> String {
    root.display().to_string()
}

#[test]
fn invokes_observe_script_with_phase_stdin_and_plugin_root() {
    //! The runner runs observe.sh with the phase from the hook id, the raw stdin and the plugin root.
    let root = plugin_root_with_fake_observe();
    let text = root_env(&root);
    let out = run_hook(
        HOOK,
        b"payload",
        &root,
        &root.join("home"),
        &[
            ("CLAUDE_PLUGIN_ROOT", &text),
            ("ECC_PLUGIN_ROOT", &text),
            ("BASH", "/bin/sh"),
        ],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_eq!(out.stdout, format!("phase=pre input=payload root={text}"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fails_open_when_no_shell_runtime_is_available() {
    //! With no BASH and an empty PATH the runner skips observation, exits 0 and writes no stdout.
    let root = plugin_root_with_fake_observe();
    let text = root_env(&root);
    let out = run_hook(
        HOOK,
        b"payload",
        &root,
        &root.join("home"),
        &[
            ("CLAUDE_PLUGIN_ROOT", &text),
            ("ECC_PLUGIN_ROOT", &text),
            ("BASH", ""),
            ("PATH", ""),
        ],
    );
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, "");
    assert!(out.stderr.contains("shell runtime unavailable"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reports_a_missing_observe_script() {
    //! A plugin root without observe.sh is reported on stderr and never blocks the tool call.
    let root = temp_dir("observe-runner-missing");
    let text = root_env(&root);
    let out = run_hook(
        HOOK,
        b"payload",
        &root,
        &root.join("home"),
        &[("CLAUDE_PLUGIN_ROOT", &text), ("ECC_PLUGIN_ROOT", &text)],
    );
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, "");
    assert!(out.stderr.contains(&format!(
        "[Hook] observe script not found: {text}/skills/continuous-learning-v2/hooks/observe.sh"
    )));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn hanging_shell_probe_times_out() {
    //! A BASH runtime whose `-c :` probe hangs is abandoned after the timeout and the next shell runs observe.sh.
    let root = plugin_root_with_fake_observe();
    let text = root_env(&root);
    let hang = root.join("hang.sh");
    std::fs::write(&hang, "#!/bin/sh\nexec sleep 5\n").unwrap();
    std::fs::set_permissions(&hang, std::fs::Permissions::from_mode(0o755)).unwrap();
    let hang_text = hang.display().to_string();
    let started = std::time::Instant::now();
    let out = run_hook(
        HOOK,
        b"payload",
        &root,
        &root.join("home"),
        &[
            ("CLAUDE_PLUGIN_ROOT", &text),
            ("ECC_PLUGIN_ROOT", &text),
            ("BASH", &hang_text),
            ("ECC_OBSERVE_RUNNER_TIMEOUT_MS", "500"),
        ],
    );
    assert_eq!(out.status, 0, "{}", out.stderr);
    assert_eq!(out.stdout, format!("phase=pre input=payload root={text}"));
    assert!(started.elapsed() < std::time::Duration::from_secs(4));
    let _ = std::fs::remove_dir_all(&root);
}
