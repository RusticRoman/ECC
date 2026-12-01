mod support;

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use support::{run_hook, Run, TempDir};

const SESSION_ID: &str = "gateguard-test-session";
const EDIT_HOOK: &str = "pre:edit-write:gateguard-fact-force";
const BASH_HOOK: &str = "pre:bash:dispatcher";
const READ_HEARTBEAT_MS: i64 = 60 * 1000;
const RAW_ECHO_SUPPRESSED: &str = "hook returned raw input as stdout";

struct Gate {
    dir: TempDir,
}

impl Gate {
    fn new() -> Gate {
        let gate = Gate {
            dir: TempDir::new("gateguard"),
        };
        std::fs::create_dir_all(gate.state_dir()).unwrap();
        gate
    }

    fn state_dir(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    fn state_file(&self) -> PathBuf {
        self.state_dir().join(format!("state-{SESSION_ID}.json"))
    }

    fn run_raw(&self, hook: &str, input: &[u8], env: &[(&str, &str)]) -> Run {
        let state_dir = self.state_dir();
        let state_dir = state_dir.to_str().unwrap();
        let mut vars: Vec<(&str, &str)> = vec![
            ("GATEGUARD_EXTERNAL_CONTRACT_QUESTION", ""),
            ("ECC_SHOW_RECOVERY_HINTS", "1"),
            ("ECC_HOOK_PROFILE", "standard"),
            ("GATEGUARD_STATE_DIR", state_dir),
            ("CLAUDE_SESSION_ID", SESSION_ID),
        ];
        vars.extend_from_slice(env);
        let mut run = run_hook(
            hook,
            input,
            self.dir.path(),
            &self.dir.path().join("home"),
            &vars,
        );
        if run.stdout.is_empty() && run.stderr.contains(RAW_ECHO_SUPPRESSED) {
            run.stdout = String::from_utf8_lossy(input).into_owned();
        }
        run
    }

    fn edit(&self, input: &Value, env: &[(&str, &str)]) -> Run {
        self.run_raw(EDIT_HOOK, input.to_string().as_bytes(), env)
    }

    fn bash(&self, input: &Value, env: &[(&str, &str)]) -> Run {
        self.run_raw(BASH_HOOK, input.to_string().as_bytes(), env)
    }

    fn bash_cmd(&self, command: &str, env: &[(&str, &str)]) -> Run {
        self.bash(&bash_input(command), env)
    }

    fn write_state(&self, state: &Value) {
        std::fs::create_dir_all(self.state_dir()).unwrap();
        std::fs::write(self.state_file(), state.to_string()).unwrap();
    }

    fn write_expired_state(&self) {
        self.write_state(&json!({
            "checked": ["some_file.js", "__bash_session__"],
            "last_active": now_ms() - (8 * 60 + 1) * 60 * 1000
        }));
    }

    fn read_state(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.state_file()).unwrap()).unwrap()
    }

    fn checked(&self) -> Vec<String> {
        self.read_state()["checked"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn state_files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.state_dir())
            .map(|entries| {
                entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn bash_input(command: &str) -> Value {
    json!({ "tool_name": "Bash", "tool_input": { "command": command } })
}

fn edit_input(file_path: &str) -> Value {
    json!({
        "tool_name": "Edit",
        "tool_input": { "file_path": file_path, "old_string": "a", "new_string": "b" }
    })
}

fn write_input(file_path: &str) -> Value {
    json!({
        "tool_name": "Write",
        "tool_input": { "file_path": file_path, "content": "x" }
    })
}

fn multi_edit_input(file_paths: &[&str]) -> Value {
    let edits: Vec<Value> = file_paths
        .iter()
        .map(|p| json!({ "file_path": p, "old_string": "a", "new_string": "b" }))
        .collect();
    json!({ "tool_name": "MultiEdit", "tool_input": { "edits": edits } })
}

fn parse_output(stdout: &str) -> Option<Value> {
    serde_json::from_str(stdout).ok()
}

fn decision(run: &Run) -> Option<Value> {
    parse_output(&run.stdout)
        .map(|v| v["hookSpecificOutput"].clone())
        .filter(|v| !v.is_null())
}

fn is_denied(run: &Run) -> bool {
    decision(run).is_some_and(|d| d["permissionDecision"] == "deny")
}

fn assert_denied(run: &Run) -> String {
    assert_eq!(run.status, 0, "exit code should be 0: {}", run.stderr);
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("should produce JSON output: {:?}", run.stdout));
    let out = &output["hookSpecificOutput"];
    assert_eq!(out["permissionDecision"], "deny", "{}", run.stdout);
    out["permissionDecisionReason"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn assert_destructive(run: &Run) -> String {
    let reason = assert_denied(run);
    assert!(reason.contains("Destructive"), "{reason}");
    reason
}

fn assert_allowed(run: &Run, tool: &str) {
    assert_eq!(run.status, 0, "exit code should be 0: {}", run.stderr);
    if run.stdout.trim().is_empty() && tool == "Bash" {
        return;
    }
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("should produce valid JSON output: {:?}", run.stdout));
    if output["hookSpecificOutput"].is_object() {
        assert_ne!(
            output["hookSpecificOutput"]["permissionDecision"], "deny",
            "{}",
            run.stdout
        );
    } else {
        assert_eq!(
            output["tool_name"], tool,
            "pass-through should preserve input"
        );
    }
}

fn assert_passthrough(run: &Run, input: &Value) {
    assert_eq!(run.status, 0, "{}", run.stderr);
    if run.stdout.trim().is_empty() && input["tool_name"] == "Bash" {
        return;
    }
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("allow must be JSON pass-through: {:?}", run.stdout));
    assert_eq!(&output, input, "allow must be actual JSON pass-through");
}

fn assert_not_destructive(run: &Run, command: &str) {
    assert_eq!(run.status, 0, "hook should exit 0 for {command}");
    if run.stdout.trim().is_empty() {
        return;
    }
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("hook should produce JSON output for {command}"));
    let decision = &output["hookSpecificOutput"];
    if decision.is_object() {
        let reason = decision["permissionDecisionReason"]
            .as_str()
            .unwrap_or_default();
        assert!(
            decision["permissionDecision"] != "deny" || !reason.contains("Destructive"),
            "{command} must not be gated as destructive"
        );
    } else {
        assert_eq!(
            output["tool_name"], "Bash",
            "pass-through should preserve input"
        );
    }
}

fn expect_destructive_deny(command: &str) {
    let gate = Gate::new();
    let run = gate.bash_cmd(command, &[]);
    assert_destructive(&run);
}

fn expect_allow(command: &str) {
    let gate = Gate::new();
    gate.write_state(&json!({ "checked": ["__bash_session__"], "last_active": now_ms() }));
    let run = gate.bash_cmd(command, &[]);
    assert_allowed(&run, "Bash");
}

const DD_DESTRUCTIVE: &[&str] = &[
    "/usr/bin/time -q dd of=output",
    "/usr/bin/time --quiet dd if=input",
    "/usr/bin/time --output-file report dd of=output",
    "/usr/bin/time --output-file=report dd of=output",
    "/usr/bin/time --output-file=dd dd of=output",
    "/usr/bin/time --q dd of=output",
    "/usr/bin/time --qui dd if=input",
    "/usr/bin/time --output-f=report dd of=output",
    "/usr/bin/time --o dd dd of=output",
    "/usr/bin/time --a --f dd --o report --p --q --verb dd of=output",
    "/usr/bin/time -qfFORMAT dd of=output",
    "/usr/bin/time -apqvfdd dd if=input",
    "/usr/bin/time -qo dd dd of=output",
    "/usr/bin/time --quiet -- dd of=output",
    "/usr/bin/time --format= --output-file=report --append --portability --quiet --verbose dd of=output",
    "'time' '--quiet' dd of=output",
    "command time --q dd of=output",
    "env time --output-f=report dd of=output",
    "sudo time -q dd of=output",
    "find . -exec time --q dd of=output \\;",
    "timeout 2 /usr/bin/time --q sh -c 'dd of=output'",
    "/usr/bin/time --output-file='dd of=output' sh -c 'dd if=input'",
    "/usr/bin/time --f='dd of=output' stdbuf -oL dd of=output",
    "sh -c '\"time\" --q dd of=output'",
    "time -- /usr/bin/time --q dd of=output",
    "time -- dd of=output",
    "time -p -- dd of=output",
    "time -- command -p dd of=output",
    "time -p -- exec dd if=input",
    "time -- A=1 dd of=output",
    "time -p -- sh -c 'dd of=output'",
    "time -p -- time -- dd of=output",
    "'time' '-p' '--' dd of=output",
    "env time -p -- dd of=output",
    "time -\\\np -- dd of=output",
    "time dd if=input",
    "time -p dd of=output",
    "time command -p dd if=input",
    "time -p exec dd of=output",
    "time A=1 dd of=output",
    "/usr/bin/time dd if=input",
    "/usr/bin/time -f dd dd of=output",
    "/usr/bin/time -o dd -apv dd of=output",
    "/usr/bin/time --format=dd --output=dd --append --portability --verbose dd of=output",
    "\"time\" -f \"%e\" dd of=output",
    "'time' -o report dd if=input",
    "\\time -f dd dd of=output",
    "command time -f dd dd of=output",
    "env time -f dd dd of=output",
    "sudo time -p dd of=output",
    "find . -exec time -f dd dd of=output \\;",
    "time -p sh -c 'dd of=output'",
    "'time' -f dd sh -c 'dd if=input'",
    "stdbuf -i0 -oL -e0 dd of=output",
    "stdbuf --input=0 --output=L --error=0 dd if=input",
    "stdbuf -o L -- dd if=input",
    "ionice dd of=output",
    "ionice -c 2 -n 7 -t dd if=input",
    "ionice -tc2 -n7 dd of=output",
    "ionice --class=idle --classdata=7 --ignore dd of=output",
    "ionice -- dd if=input",
    "setsid dd of=output",
    "setsid -cfw dd if=input",
    "setsid --ctty --fork --wait -- dd of=output",
    "stdbuf -oL sh -c 'dd of=output'",
    "ionice -c2 sh -c 'dd of=output'",
    "setsid -w sh -c 'dd of=output'",
    "time -p stdbuf -oL ionice -c2 setsid -f env -S 'dd of=output'",
    "sudo -u root stdbuf -oL ionice -c2 setsid dd of=output",
    "find . -exec stdbuf -oL setsid dd of=output \\;",
    "find . -exec ionice -c2 setsid dd if=input \\;",
    "sh -c 'time -p stdbuf -oL dd of=output'",
    "setsid sh -c 'cat <<EOF\n$(dd of=output)\nEOF'",
    "dd if=/dev/zero of=/dev/sda",
    "dd of=/dev/sda bs=1M",
    "cat /dev/zero | dd of=/dev/sda",
    "sudo dd of=/dev/sda < /dev/zero",
    "dd bs=1M of=\"./output\"",
    "timeout 60 bash -c 'dd if=/dev/zero of=/dev/sda'",
    "nohup sh -c 'dd if=input'",
    "nice -n 5 sh -c 'dd if=input'",
    "xargs sh -c 'dd if=input'",
    "timeout 2 sh -c 'dd of=output'",
    "nohup sh -c 'echo $(dd of=output)'",
    "nice -n 5 sh -c 'cat <<EOF\n$(dd of=output)\nEOF'",
    "find . -exec dd of=output \\;",
    "dd if=./image of=./out",
    "dd of=./out bs=1M if=\"./image\"",
    "'/bin/dd' if=input of=output",
    "sudo -u root dd if=input",
    "command dd if=input of=output",
    "xargs dd if=input of=output",
    "xargs -- dd if=input",
    "xargs -0 -I{} dd if=input",
    "xargs -n 2 -P4 dd if=input",
    "xargs -a input --delimiter=, dd if=input",
    "xargs --max-args 2 dd if=input",
    "xargs -e dd if=input",
    "xargs -i dd if=input",
    "xargs --replace dd if=input",
    "xargs -J{} dd if=input",
    "timeout 2 dd if=input of=output",
    "timeout -k 1 -s TERM 2s dd if=input",
    "timeout --kill-after=1 --signal=TERM --foreground 2 dd if=input",
    "timeout -- 2 dd if=input",
    "nice dd if=input of=output",
    "nice -n 5 dd if=input",
    "nice --adjustment=-5 dd if=input",
    "nice -5 dd if=input",
    "nice --5 dd if=input",
    "nohup dd if=input of=output",
    "nohup -- dd if=input",
    "command nice -n 2 timeout 3 env A=1 dd if=input",
    "command -p dd if=input",
    "command -- dd if=input",
    "exec dd if=input of=output",
    "exec -a ddname dd if=input",
    "exec -addname dd if=input",
    "exec -cl dd if=input",
    "exec -- dd if=input",
    "A=1 command -p exec -a ddname dd if=input",
    "sudo --user=root dd if=input",
    "sudo -uroot dd if=input",
    "sudo -nu root dd if=input",
    "sudo -nuroot dd if=input",
    "doas -nu root dd if=input",
    "sudo -g staff dd if=input",
    "sudo --group staff dd if=input",
    "sudo -C 3 dd if=input",
    "sudo -D /tmp dd if=input",
    "sudo -- dd if=input",
    "doas -u root dd if=input",
    "env -u FOO dd if=input",
    "env -uFOO dd if=input",
    "env -C /tmp dd if=input",
    "env -C/tmp dd if=input",
    "env --argv0 ddname dd if=input",
    "env -a ddname dd if=input",
    "env -addname dd if=input",
    "env --unset=FOO --chdir=/tmp --argv0=ddname dd if=input",
    "A=1 env B=2 sudo -u root dd if=input",
    "sudo A=1 dd if=input",
    "env -S 'dd if=input of=output'",
    "env --split-string='dd if=input'",
    "env -Sdd if=input",
    "env -iS 'dd if=input'",
    "env -iuFOO dd if=input",
    "env -S 'sudo -u root dd' if=input",
    "env -S 'sh -c \"dd if=input\"'",
    "env -S 'env -S \"dd if=input\"'",
    "env -S 'dd\\_if=input'",
    "env -S 'dd if=input # trailing comment'",
    "env -S 'dd \"if=input\\_file\"'",
    "env -S 'dd \"if=input\\\"quote\"'",
    "echo $(dd if=input of=output)",
    "echo \"$(dd if=./input)\"",
    "echo `dd if=input`",
    "(dd if=input)",
    "{ dd if=input; }",
    "echo $({ (dd if=input); })",
    "sh -c 'echo $(dd if=input)'",
    "sh -c 'echo `dd if=input`'",
    "sh -c '(dd if=input)'",
    "sh -c 'cat <<EOF\n$(dd if=input)\nEOF'",
    "sh -c 'sh <<EOF\ndd if=input\nEOF'",
    "find . -exec dd if=input of=output \\;",
    "printf note; find . -exec dd if=input \\;",
    "echo \"note; passive text\"; find . -exec dd if=input \\;",
    "sh -c 'printf note; find . -exec dd if=input \\;'",
    "find . -exec sudo -u root dd if=input \\;",
    "find . -exec echo {} \\; -exec dd if=input of=output \\;",
    "find . -exec echo {} + -exec dd if=input \\;",
    "find . -exec echo + -exec dd if=argument \\; -exec dd if=actual \\;",
    "find . -execdir dd if=input \\;",
    "find . -ok dd if=input \\;",
    "find . -okdir dd if=input \\;",
    "find . -name -exec -exec dd if=input \\;",
    "find . -printf '-exec' -exec dd if=input \\;",
    "find . -fprintf '-exec' '-exec' -exec dd if=input \\;",
    "cat <<EOF\n$(dd if=input)\nEOF",
    "sh <<EOF\ndd if=input\nEOF",
    "cat <<'EOF'\ndd if=input\nEOF\ndd if=after",
    "sudo -u postgres psql -c \"drop table users\"",
    "env -S 'sudo -u postgres psql' -c 'drop table users'",
    "sh -c 'psql -c \"drop table users\"'",
    "git push --force origin main",
    "git push --force-with-lease origin main",
    "env env env env env env env env env env env env env env env env env env env env env env env env env env env env env env env env env env env env env env env env dd if=input",
    "git reset --hard",
    "git stash clear",
    "git restore tracked.txt",
    "find . -exec 'rm' {} \\;",
];

const DD_PASSIVE: &[&str] = &[
    "/usr/bin/time --v dd of=output",
    "/usr/bin/time --ver dd of=output",
    "/usr/bin/time --quiet=value dd of=output",
    "/usr/bin/time --q=value dd of=output",
    "/usr/bin/time --append=dd dd of=output",
    "/usr/bin/time --portability=dd dd of=output",
    "/usr/bin/time --verbose=dd dd of=output",
    "/usr/bin/time --help dd of=output",
    "/usr/bin/time --h dd of=output",
    "/usr/bin/time --he dd of=output",
    "/usr/bin/time --version dd of=output",
    "/usr/bin/time --vers dd of=output",
    "/usr/bin/time -qV dd of=output",
    "/usr/bin/time --q --help dd of=output",
    "/usr/bin/time --output-file dd echo of=output",
    "/usr/bin/time --output-file=dd echo of=output",
    "/usr/bin/time --output-f=dd echo of=output",
    "/usr/bin/time --o dd echo of=output",
    "/usr/bin/time -qfdd echo of=output",
    "/usr/bin/time --f=dd echo of=output",
    "/usr/bin/time --output-file dd of=output",
    "/usr/bin/time --output-file",
    "/usr/bin/time --quiet --output-file",
    "/usr/bin/time --unknown dd of=output",
    "/usr/bin/time --quieter dd of=output",
    "/usr/bin/time --=dd dd of=output",
    "/usr/bin/time -- -q dd of=output",
    "/usr/bin/time echo --quiet dd of=output",
    "/usr/bin/time --q command dd of=output",
    "/usr/bin/time --q echo 'dd of=output'",
    "/usr/bin/time --output-file='sh -c dd of=output' echo safe",
    "/usr/bin/time -q sh -c 'echo \"dd of=output\"'",
    "echo '/usr/bin/time --q dd of=output'",
    "find . -name 'time --q dd of=output' -print",
    "find . -exec echo time --q dd of=output \\;",
    "time -q dd of=output",
    "time --quiet dd of=output",
    "time --output-file=report dd of=output",
    "time '-p' dd of=output",
    "time \"-p\" dd of=output",
    "time \\-p dd of=output",
    "time -\\p dd of=output",
    "time '--' dd of=output",
    "time \"--\" dd of=output",
    "time \\-- dd of=output",
    "time -p '--' dd of=output",
    "time -p \\-- dd of=output",
    "time -- -p dd of=output",
    "time -p -p dd of=output",
    "time -p'' dd of=output",
    "time --'' dd of=output",
    "time -- command -v dd of=output",
    "time -- echo 'dd of=output'",
    "time echo dd if=input",
    "time -p command -v dd if=input",
    "time command -pV dd of=output",
    "time -p exec -a dd echo of=output",
    "time -f dd of=output",
    "/usr/bin/time -f dd echo of=output",
    "/usr/bin/time --format=dd echo if=input",
    "/usr/bin/time -o dd echo of=output",
    "/usr/bin/time --output=dd echo if=input",
    "/usr/bin/time -afdd echo if=input",
    "/usr/bin/time --help dd of=output",
    "/usr/bin/time --version dd if=input",
    "'time' -f dd echo of=output",
    "\\time -o dd echo if=input",
    "command time -f dd echo if=input",
    "env time command dd of=output",
    "A=1 time command dd of=output",
    "/usr/bin/time command dd of=output",
    "'time' command dd of=output",
    "stdbuf -o dd echo if=input",
    "stdbuf --input=dd echo of=output",
    "stdbuf -edd echo of=output",
    "stdbuf --help dd if=input",
    "stdbuf --version dd of=output",
    "stdbuf -oL echo 'dd of=output'",
    "stdbuf -oL command dd if=input",
    "ionice -c dd echo of=output",
    "ionice --classdata=dd echo if=input",
    "ionice -p 1 dd of=output",
    "ionice -p1 dd if=input",
    "ionice --pid=1 dd of=output",
    "ionice -P 1 dd if=input",
    "ionice --pgid 1 dd of=output",
    "ionice -u 1 dd if=input",
    "ionice --uid=1 dd of=output",
    "ionice -tc2 -p1 dd of=output",
    "ionice -h dd if=input",
    "ionice --help dd of=output",
    "ionice -V dd of=output",
    "ionice --version dd if=input",
    "ionice -c2 echo 'dd if=input'",
    "ionice -c2 command dd of=output",
    "setsid -h dd if=input",
    "setsid --help dd of=output",
    "setsid -V dd of=output",
    "setsid --version dd if=input",
    "setsid -w echo dd of=output",
    "setsid command dd if=input",
    "time -p stdbuf -oL ionice -c2 setsid echo 'dd of=output'",
    "setsid -w sh -c 'echo \"dd of=output\"'",
    "time -p sh -c 'cat <<EOF\ndd of=output\nEOF'",
    "echo 'time dd if=input; setsid dd of=output'",
    "printf '%s' 'stdbuf -oL dd if=input'",
    "find . -name \"time -p dd of=output\" -print",
    "find . -exec echo setsid dd of=output \\;",
    "env -S 'echo time dd if=input; setsid dd of=output'",
    "echo dd if=input",
    "echo dd of=/dev/sda",
    "grep dd of=output file",
    "printf '%s' 'dd of=output'",
    "dd count=0",
    "timeout 2 echo 'sh -c dd of=output'",
    "timeout 2 sh -c 'echo \"dd of=output\"'",
    "nohup sh -c 'cat <<EOF\ndd of=output\nEOF'",
    "nice -n 5 echo 'dd of=output'",
    "xargs echo 'sh -c dd of=output'",
    "echo \"note; find . -exec dd of=output \\;\"",
    "command -v dd",
    "command -v dd if=input",
    "command -V dd if=input",
    "command -V dd",
    "command -pv dd",
    "command -pV dd if=input",
    "command echo dd if=input",
    "xargs echo dd if=input",
    "xargs -I dd echo if=input",
    "xargs -d dd echo if=input",
    "xargs --arg-file dd echo if=input",
    "xargs -edd echo if=input",
    "xargs --replace=dd echo if=input",
    "xargs --help dd if=input",
    "timeout 2 echo dd if=input",
    "timeout -s dd 2 echo if=input",
    "timeout --help dd if=input",
    "nice -n 2 echo dd if=input",
    "nice --version dd if=input",
    "nohup echo dd if=input",
    "nohup --help dd if=input",
    "xargs command dd if=input",
    "timeout 2 command dd if=input",
    "exec -a dd echo if=input",
    "exec -add echo if=input",
    "exec echo dd if=input",
    "command A=1 dd if=input",
    "echo 'command dd if=input'",
    "echo 'exec dd if=input'",
    "sudo command dd if=input",
    "env command dd if=input",
    "exec command dd if=input",
    "grep dd if=/dev/zero file",
    "doas -C /tmp/doas.conf dd if=input",
    "printf '%s' 'dd if=input'",
    "echo add if=1",
    "echo truncated",
    "sudo -u dd echo if=input",
    "sudo --user=dd echo if=input",
    "sudo -udd echo if=input",
    "sudo -nu dd echo if=input",
    "doas -nu dd echo if=input",
    "env -iu dd echo if=input",
    "doas -u dd echo if=input",
    "env -u dd echo if=input",
    "env -C dd echo if=input",
    "env --argv0 dd echo if=input",
    "env -a dd echo if=input",
    "env -- -u dd if=input",
    "A=dd echo if=input",
    "echo sudo -u root dd if=input",
    "env -S 'echo dd if=input'",
    "env -S 'echo \"dd if=input\\\"quote\"'",
    "env -S 'echo ok; dd if=input'",
    "env -S 'echo ok | dd if=input'",
    "env -S 'echo ok & dd if=input'",
    "env -S 'echo $(dd if=input)'",
    "env -S 'echo `dd if=input`'",
    "env -S 'echo # dd if=input'",
    "env -S 'echo\\c dd if=input'",
    "env -S 'echo \\$(dd if=input)'",
    "echo 'env -S dd if=input'",
    "env -S ''",
    "env -S",
    "env -S '\"dd if=input'",
    "env -S 'dd if=input\\q'",
    "env -S '${UNREAD_HOST_COMMAND} if=input'",
    "echo '$(dd if=input)'",
    "echo '`dd if=input`'",
    "echo '(dd if=input)'",
    "echo '{ dd if=input; }'",
    "sh -c 'echo \"dd if=input\"'",
    "sh -c 'cat <<EOF\ndd if=input\nEOF'",
    "cat <<'EOF'\ndd if=input; $(dd if=input)\nEOF",
    "cat <<EOF\ndd if=input\nEOF",
    "cat <<EOF\n\\$(dd if=input)\nEOF",
    "psql -c \"SELECT 'drop table' FROM audit_log\"",
    "echo \"drop table users\"",
    "git commit -m \"drop table users\"",
    "git push --force-with-lease origin feature-branch",
    "echo \"note; find . -exec dd if=input \\;\"",
    "printf '%s' 'note; find . -exec dd if=input \\;'",
    "echo \"note | find . -exec dd if=input \\;\"",
    "echo \"note & find . -exec dd if=input \\;\"",
    "find . -name 'x -exec dd if=input' -print",
    "find . -exec echo -exec dd if=input \\;",
    "find . -exec echo + -exec dd if=input \\;",
    "find . -exec echo '-exec dd if=input' \\;",
    "find . -execdir echo dd if=input \\;",
    "find . -ok echo -exec dd if=input \\;",
    "find . -okdir echo dd if=input \\;",
    "find . -exec command dd if=input \\;",
    "git status",
    "git diff --stat",
    "git restore --staged tracked.txt",
];

const DD_WRAPPED_SQL_DESTRUCTIVE: &[&str] = &[
    "timeout 5 psql -c \"drop table users\"",
    "time psql -c \"truncate audit_log\"",
    "/usr/bin/time -f \"%E\" psql -c \"drop table users\"",
    "/usr/bin/time -q --output-file timing.log mysql -e \"delete from sessions\"",
    "nice -n 5 mariadb -e \"delete from sessions\"",
    "nohup sqlite3 fixture.db \"drop table users\"",
    "stdbuf -oL psql -c \"truncate audit_log\"",
    "ionice -c 2 -n 4 psql -c \"drop table users\"",
    "setsid -w sqlcmd -Q \"drop table users\"",
    "xargs -r -n 1 psql -c \"drop table users\"",
    "env -S 'timeout 5 psql' -c 'drop table users'",
    "timeout 5 nice -n 1 nohup psql -c \"drop table users\"",
    "time -p command -- psql -c \"truncate audit_log\"",
    "timeout 5 sh -c 'psql -c \"drop table users\"'",
];

const DD_WRAPPED_SQL_PASSIVE: &[&str] = &[
    "timeout 5 echo \"psql -c drop table users\"",
    "time -p printf \"%s\" \"truncate audit_log\"",
    "/usr/bin/time -f \"psql drop table\" echo ok",
    "/usr/bin/time -o psql echo \"drop table users\"",
    "nice -n psql echo \"drop table users\"",
    "ionice -c psql echo \"drop table users\"",
    "stdbuf -o psql echo \"drop table users\"",
    "xargs -I psql echo \"drop table users\"",
    "xargs -E psql echo \"drop table users\"",
    "setsid --help psql -c \"drop table users\"",
    "ionice -p 123 psql -c \"drop table users\"",
    "/usr/bin/time --help psql -c \"drop table users\"",
    "/usr/bin/time --version psql -c \"drop table users\"",
    "command -v psql \"drop table users\"",
    "timeout 5 psql -c \"SELECT 'drop table' AS label\"",
    "time '-p' psql -c 'drop table users'",
    "env time command psql -c \"drop table users\"",
    "echo \"timeout 5 psql -c drop table users\"",
];

const DD_WRAPPED_RM_GIT_DESTRUCTIVE: &[&str] = &[
    "sudo rm -rf build",
    "sudo -u root rm -rf build",
    "doas rm -rf build",
    "command rm -rf build",
    "env git reset --hard",
    "env FOO=1 git reset --hard",
    "sudo git push --force origin main",
    "cd repo && sudo rm -rf build",
    "sudo 'rm' -rf build",
    "nohup rm -rf build",
    "exec git reset --hard",
    "sudo -ul rm -rf build",
    "sudo -k rm -rf build",
    "sudo -R/live rm -rf build",
    "sudo -R /live rm -rf build",
    "sudo --chroot=/live git reset --hard",
    "sudo -c login rm -rf build",
    "sudo FOO=1 -u root rm -rf build",
    "sudo -E FOO=1 BAR=2 -u root git reset --hard",
    "sudo -Rl rm -rf build",
    "sudo --use root rm -rf build",
    "sudo --chro /live rm -rf build",
    "sudo --chro=/live git reset --hard",
    "sudo --login-c staff rm -rf build",
];

const DD_WRAPPED_RM_GIT_PASSIVE: &[&str] = &[
    "sudo rm build",
    "env git status",
    "command -v rm",
    "echo sudo rm -rf build",
    "sudo -u rm echo -rf build",
    "printf '%s' 'env git reset --hard'",
    "sudo -l rm -rf build",
    "sudo --list rm -rf build",
    "sudo -u root -l git reset --hard",
    "sudo -lU root rm -rf build",
    "sudo -e rm -rf build",
    "doas -L rm -rf build",
    "doas -C /tmp/doas.conf rm -rf build",
    "sudo FOO=1 -l rm -rf build",
    "sudo --lis rm -rf build",
    "sudo --vali rm -rf build",
];

const DD_FIND_EXEC_WRAPPED_DESTRUCTIVE: &[&str] = &[
    "find . -exec sudo rm {} \\;",
    "find . -exec doas rm {} \\;",
    "find . -exec sudo -u root rm -rf {} \\;",
    "find . -exec sudo git reset --hard \\;",
    "find . -execdir sudo rm {} \\;",
    "find . -ok doas rm {} \\;",
    "find . -exec timeout 5m rm -rf {} \\;",
    "find . -exec setsid rm -rf {} +",
    "find . -exec env FOO=1 rm -rf {} +",
    "find . -exec nice -n 5 rm -rf {} +",
    "sudo find . -exec rm {} \\;",
    "timeout 5 find . -exec rm -rf {} +",
    "find . -exec sh -c 'rm -rf {}' \\;",
    "find . -exec bash -c \"rm -rf /important/data\" \\;",
    "find . -exec sh -ec \"rm -rf {}\" +",
    "find . -exec sh -o errexit -c \"rm -rf {}\" \\;",
    "find . -exec sh -c \"git reset --hard\" \\;",
    "find . -exec sudo sh -c 'rm -rf {}' \\;",
    "find . -exec timeout 5 sh -c 'rm -rf {}' \\;",
    "find . -exec su -c 'rm -rf /important/data' \\;",
];

const DD_FIND_EXEC_WRAPPED_PASSIVE: &[&str] = &[
    "find . -exec sudo chmod 644 {} \\;",
    "find . -exec sudo git status \\;",
    "find . -exec sudo -l rm -rf {} \\;",
    "find . -exec echo sudo rm -rf {} \\;",
    "find . -exec timeout 5 echo rm -rf {} \\;",
    "find . -exec sh -c 'echo rm -rf {}' \\;",
    "find . -exec sh -c \"npm test\" \\;",
    "find . -name 'sudo rm -rf' -print",
    "sudo find . -name \"*.log\" -exec ls {} \\;",
];

fn matrix_run(gate: &Gate, input: &Value, extra: &[(&str, &str)]) -> Run {
    let config = gate.state_dir().join("no-managed-config.json");
    let config = config.to_str().unwrap().to_string();
    let mut env: Vec<(&str, &str)> = vec![
        ("GATEGUARD_DISABLED", ""),
        ("ECC_GATEGUARD", "on"),
        ("GATEGUARD_BASH_EXTRA_DESTRUCTIVE", ""),
        ("GATEGUARD_BASH_ROUTINE_DISABLED", "1"),
        ("GATEGUARD_EXEMPT_GLOBS", ""),
        ("ECC_HOOKS_ENABLED", "true"),
        ("ECC_DISABLED_HOOKS", ""),
        ("ECC_DRY_RUN", "0"),
        ("ECC_HOOK_CONFIG", &config),
    ];
    env.extend_from_slice(extra);
    gate.run_raw(EDIT_HOOK, input.to_string().as_bytes(), &env)
}

fn matrix_denies(command: &str) -> Option<bool> {
    let gate = Gate::new();
    let input = bash_input(command);
    let run = matrix_run(&gate, &input, &[]);
    if run.status != 0 {
        return None;
    }
    if run.stdout.trim().is_empty() || parse_output(&run.stdout).as_ref() == Some(&input) {
        return Some(false);
    }
    let out = decision(&run)?;
    let destructive = out["permissionDecision"] == "deny"
        && out["permissionDecisionReason"]
            .as_str()
            .is_some_and(|r| r.contains("Destructive"));
    destructive.then_some(true)
}

fn assert_matrix(commands: &[&str], destructive: bool) {
    let failures: Vec<&str> = commands
        .iter()
        .copied()
        .filter(|command| matrix_denies(command) != Some(destructive))
        .collect();
    assert!(
        failures.is_empty(),
        "expected destructive={destructive} for: {failures:#?}"
    );
}

/// Launcher operands stay data; only the resolved SQL client consumes destructive SQL.
#[test]
fn sql_launcher_classification_destructive() {
    assert_matrix(DD_WRAPPED_SQL_DESTRUCTIVE, true);
}

/// SQL text consumed by a launcher operand or a non-SQL command stays passive.
#[test]
fn sql_launcher_classification_passive() {
    assert_matrix(DD_WRAPPED_SQL_PASSIVE, false);
}

/// dd and preservation launcher spellings resolve to the destructive class.
#[test]
fn dd_preservation_destructive() {
    assert_matrix(DD_DESTRUCTIVE, true);
}

/// dd mentions that run no dd stay passive.
#[test]
fn dd_preservation_passive() {
    assert_matrix(DD_PASSIVE, false);
}

/// rm and Git behind a command wrapper are classified as destructive (#2832).
#[test]
fn wrapped_rm_git_classification_destructive() {
    assert_matrix(DD_WRAPPED_RM_GIT_DESTRUCTIVE, true);
}

/// Wrapper forms that never run rm or Git destructively stay passive (#2832).
#[test]
fn wrapped_rm_git_classification_passive() {
    assert_matrix(DD_WRAPPED_RM_GIT_PASSIVE, false);
}

/// find -exec wrappers and nested shells running rm or Git are destructive (#2832).
#[test]
fn find_exec_wrapper_classification_destructive() {
    assert_matrix(DD_FIND_EXEC_WRAPPED_DESTRUCTIVE, true);
}

/// find -exec wrappers running harmless commands stay passive (#2832).
#[test]
fn find_exec_wrapper_classification_passive() {
    assert_matrix(DD_FIND_EXEC_WRAPPED_PASSIVE, false);
}

/// Destructive Bash is denied with a Destructive reason; allow is a JSON pass-through.
#[test]
fn dd_hook_input_contract() {
    for (command, denied) in [
        ("sudo -u root dd if=input", true),
        ("sh -c 'echo $(dd if=input)'", true),
        ("sudo -u dd echo if=input", false),
        ("env -S 'echo ok; dd if=input'", false),
        ("find . -exec echo {} \\; -exec dd if=input \\;", true),
        ("command -pv dd", false),
        ("timeout 2 sh -c 'dd if=input'", true),
        ("cat /dev/zero | dd of=/dev/sda", true),
        ("find . -exec sudo rm -rf {} \\;", true),
        ("find . -exec sh -c 'rm -rf {}' +", true),
        ("find . -exec sudo chmod 644 {} \\;", false),
    ] {
        let gate = Gate::new();
        let input = bash_input(command);
        let run = matrix_run(&gate, &input, &[]);
        assert_eq!(run.status, 0, "{command}: {}", run.stderr);
        if denied {
            assert_destructive(&run);
        } else {
            assert_passthrough(&run, &input);
        }
    }
}

/// A Write denial keeps the parallel batch warning and strips invisible path characters.
#[test]
fn main_batch_warning_and_invisible_path_sanitizer_stay_intact() {
    let gate = Gate::new();
    let input = json!({ "tool_name": "Write", "tool_input": { "file_path": "/src/a\u{0091}b\u{200b}c.js" } });
    let run = matrix_run(&gate, &input, &[]);
    let reason = assert_denied(&run);
    assert!(reason.contains("parallel batch"), "{reason}");
    assert!(!reason.contains('\u{0091}'));
    assert!(!reason.contains('\u{200b}'));
    assert!(reason.contains("c.js"), "{reason}");
}

/// A disabled Bash GateGuard emits nothing through the routing wrapper.
#[test]
fn disabled_hook_remains_silent_through_the_routing_wrapper() {
    let gate = Gate::new();
    let run = gate.bash(
        &bash_input("dd if=input"),
        &[("ECC_DISABLED_HOOKS", "pre:bash:gateguard-fact-force")],
    );
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "");
}

fn app_js_edit() -> Value {
    json!({
        "tool_name": "Edit",
        "tool_input": { "file_path": "/src/app.js", "old_string": "export function foo() {", "new_string": "export function bar() {" }
    })
}

/// The first Edit of a file is denied with the fact-forcing message.
#[test]
fn denies_first_edit_per_file_with_fact_forcing_message() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.edit(&app_js_edit(), &[]));
    assert!(reason.contains("Fact-Forcing Gate"));
    assert!(reason.contains("import/require"));
    assert!(reason.contains("/src/app.js"));
    assert!(
        reason.contains("GATEGUARD_EXEMPT_GLOBS"),
        "Edit denial should show the path-scoped exemption control"
    );
    assert!(
        !reason.contains("GATEGUARD_BASH_ROUTINE_DISABLED"),
        "Edit denial should not suggest the routine Bash control"
    );
}

/// A second Edit on the same file passes once the gate has fired.
#[test]
fn allows_second_edit_on_same_file() {
    let gate = Gate::new();
    assert_denied(&gate.edit(&app_js_edit(), &[]));
    let input = json!({
        "tool_name": "Edit",
        "tool_input": { "file_path": "/src/app.js", "old_string": "foo", "new_string": "bar" }
    });
    assert_allowed(&gate.edit(&input, &[]), "Edit");
}

/// The first Write of a new file is denied with the creation questions.
#[test]
fn denies_first_write_per_file_with_fact_forcing_message() {
    let gate = Gate::new();
    let input = json!({
        "tool_name": "Write",
        "tool_input": { "file_path": "/src/new-file.js", "content": "console.log(\"hello\")" }
    });
    let reason = assert_denied(&gate.edit(&input, &[]));
    assert!(reason.contains("creating"));
    assert!(reason.contains("call this new file"));
}

/// An unwritable state path fails open silently with a persistence warning on stderr.
#[test]
fn fails_open_with_warning_when_state_path_cannot_be_persisted() {
    let gate = Gate::new();
    let invalid = gate.state_dir().join("not-a-directory");
    std::fs::write(&invalid, "not a directory").unwrap();
    let input = json!({
        "tool_name": "Write",
        "tool_input": { "file_path": "/src/state-failure.js", "content": "module.exports = {};" }
    });
    let run = gate.edit(
        &input,
        &[("GATEGUARD_STATE_DIR", invalid.to_str().unwrap())],
    );
    assert_eq!(run.status, 0);
    assert_eq!(
        run.stdout, "",
        "fail-open result without an explicit decision must stay silent"
    );
    assert!(run
        .stderr
        .contains("GateGuard state could not be persisted"));
}

/// Destructive Bash is denied once with rollback facts, then the retry passes.
#[test]
fn denies_destructive_bash_commands_allows_retry_after_facts_presented() {
    let gate = Gate::new();
    let input = bash_input("rm -rf /important/data");
    let reason = assert_destructive(&gate.bash(&input, &[]));
    assert!(reason.contains("rollback"));
    assert_allowed(&gate.bash(&input, &[]), "Bash");
}

/// dd with slash-prefixed, quoted, wrapped or reordered operands is destructive (#2642).
#[test]
fn denies_dd_whose_input_path_is_not_word_initial() {
    for command in [
        "dd if=/dev/zero of=/dev/sda",
        "dd if=./disk.img of=/dev/sdb",
        "dd if=\"/dev/zero\" of=/dev/sda",
        "sudo dd if=/dev/zero of=/dev/sda",
        "dd of=/dev/sda if=/dev/zero",
        "dd bs=1M if=/dev/zero of=/dev/sda",
    ] {
        let gate = Gate::new();
        let run = gate.bash_cmd(command, &[]);
        assert_eq!(run.status, 0, "hook should exit successfully for {command}");
        assert!(is_denied(&run), "{command} must be gated as destructive");
        assert_destructive(&run);
    }
}

/// SQL keywords keep word boundaries and dd counts only at command position.
#[test]
fn does_not_gate_as_destructive() {
    for command in [
        "echo add if=1",
        "echo truncated output",
        "git status",
        "echo dd if=/dev/zero",
        "grep dd if=/dev/zero file",
        "echo dd if=x",
    ] {
        let gate = Gate::new();
        gate.bash_cmd("printf ready", &[]);
        let run = gate.bash_cmd(command, &[]);
        assert_not_destructive(&run, command);
    }
}

/// A lease-protected force push is not denied.
#[test]
fn allows_safe_git_push_force_with_lease_without_destructive_gate() {
    expect_allow("git push --force-with-lease origin feature-branch");
}

/// git commit --amend is gated as destructive with rollback facts.
#[test]
fn denies_git_commit_amend_as_destructive_bash() {
    let gate = Gate::new();
    let reason = assert_destructive(&gate.bash_cmd("git commit --amend --no-edit", &[]));
    assert!(reason.contains("rollback"));
}

/// A plain git push --force is gated as destructive with rollback facts.
#[test]
fn denies_plain_git_push_force_as_destructive_bash() {
    let gate = Gate::new();
    let reason = assert_destructive(&gate.bash_cmd("git push --force origin feature-branch", &[]));
    assert!(reason.contains("rollback"));
}

/// git checkout -f discards working-tree changes and is gated as destructive.
#[test]
fn denies_git_checkout_f_as_destructive_bash() {
    let gate = Gate::new();
    let reason = assert_destructive(&gate.bash_cmd("git checkout -f main", &[]));
    assert!(reason.contains("rollback"));
}

/// The first routine Bash command is denied and the second passes.
#[test]
fn denies_first_routine_bash_allows_second() {
    let gate = Gate::new();
    let input = bash_input("npm test");
    assert_denied(&gate.bash(&input, &[]));
    assert_allowed(&gate.bash(&input, &[]), "Bash");
}

/// Expired session state resets, so a checked file is denied again.
#[test]
fn session_state_resets_after_the_idle_window() {
    let gate = Gate::new();
    gate.write_expired_state();
    let run = gate.edit(&edit_input("some_file.js"), &[]);
    assert_denied(&run);
}

/// Tools outside the gated set pass through.
#[test]
fn allows_unknown_tool_names_through() {
    let gate = Gate::new();
    let input = json!({ "tool_name": "Read", "tool_input": { "file_path": "/src/app.js" } });
    assert_allowed(&gate.edit(&input, &[]), "Read");
}

/// Newlines in a gated file path are sanitized out of the denial reason.
#[test]
fn sanitizes_file_paths_containing_newlines() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.edit(&edit_input("/src/app.js\ninjected content"), &[]));
    assert!(
        reason.lines().any(|l| l.contains("/src/app.js")),
        "reason should mention the file path"
    );
    assert!(!reason.contains("/src/app.js\n"));
    assert!(!reason.contains("\ninjected"));
}

/// ECC_DISABLED_HOOKS naming the Edit/Write hook keeps the wrapper silent.
#[test]
fn respects_ecc_disabled_hooks() {
    let gate = Gate::new();
    let run = gate.edit(
        &edit_input("/src/disabled.js"),
        &[("ECC_DISABLED_HOOKS", "pre:edit-write:gateguard-fact-force")],
    );
    assert_eq!(run.status, 0);
    assert_eq!(run.stdout, "", "disabled wrapper hook must stay silent");
}

/// ECC_GATEGUARD=off passes Write through without writing gate state.
#[test]
fn respects_ecc_gateguard_off_without_writing_gate_state() {
    let gate = Gate::new();
    let input = json!({
        "tool_name": "Write",
        "tool_input": { "file_path": "/src/env-disabled.js", "content": "export const ok = true;" }
    });
    let run = gate.edit(&input, &[("ECC_GATEGUARD", "off")]);
    let output = parse_output(&run.stdout).expect("should produce valid JSON output");
    assert_eq!(output["tool_name"], "Write");
    assert!(output["hookSpecificOutput"].is_null());
    assert!(!gate.state_file().exists());
}

/// GATEGUARD_DISABLED=1 passes Bash through without writing gate state.
#[test]
fn respects_gateguard_disabled_1_for_bash_recovery() {
    let gate = Gate::new();
    let input = bash_input("npm test");
    let run = gate.bash(&input, &[("GATEGUARD_DISABLED", "1")]);
    assert_passthrough(&run, &input);
    assert!(!gate.state_file().exists());
}

/// Only GATEGUARD_DISABLED=1 disables the gate; "true" still denies.
#[test]
fn does_not_treat_gateguard_disabled_true_as_a_disable_flag() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.bash_cmd("npm test", &[("GATEGUARD_DISABLED", "true")]));
    assert!(reason.contains("current user request"));
}

/// Edit/Write denials show the recovery toggles and the path exemption control.
#[test]
fn denial_messages_include_direct_recovery_escape_hatch() {
    let gate = Gate::new();
    let input = json!({
        "tool_name": "Write",
        "tool_input": { "file_path": "/src/recovery-hint.js", "content": "export const ok = true;" }
    });
    let reason = assert_denied(&gate.edit(&input, &[]));
    assert!(reason.contains("ECC_GATEGUARD=off"));
    assert!(reason.contains("ECC_DISABLED_HOOKS"));
    assert!(reason.contains("GATEGUARD_EXEMPT_GLOBS"));
    assert!(!reason.contains("GATEGUARD_BASH_ROUTINE_DISABLED"));
}

/// Routine Bash denials name the Bash hook id and the routine-only control.
#[test]
fn routine_bash_denials_include_bash_hook_disable_id() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.bash_cmd("npm test", &[]));
    assert!(reason.contains("pre:bash:gateguard-fact-force"));
    assert!(!reason.contains("pre:edit-write:gateguard-fact-force"));
    assert!(reason.contains("GATEGUARD_BASH_ROUTINE_DISABLED=1"));
    assert!(reason.contains("destructive Bash checks remain active"));
    assert!(!reason.contains("GATEGUARD_EXEMPT_GLOBS"));
}

/// Destructive Bash denials never advertise a bypass.
#[test]
fn destructive_bash_denials_omit_recovery_escape_hatch() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.bash_cmd("rm -rf /tmp/demo", &[]));
    assert!(reason.contains("Destructive command detected"));
    assert!(!reason.contains("ECC_GATEGUARD=off"));
    assert!(!reason.contains("ECC_DISABLED_HOOKS"));
    assert!(!reason.contains("GATEGUARD_BASH_ROUTINE_DISABLED"));
    assert!(!reason.contains("GATEGUARD_EXEMPT_GLOBS"));
}

fn assert_not_denied_json(run: &Run) {
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("should produce valid JSON output: {:?}", run.stdout));
    if output["hookSpecificOutput"].is_object() {
        assert_ne!(
            output["hookSpecificOutput"]["permissionDecision"], "deny",
            "{}",
            run.stdout
        );
    }
}

fn set_mtime_ago(path: &std::path::Path, ago_ms: u64) {
    let time = SystemTime::now() - std::time::Duration::from_millis(ago_ms);
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn state_json_files(gate: &Gate) -> Vec<String> {
    gate.state_files()
        .into_iter()
        .filter(|n| n.starts_with("state-") && n.ends_with(".json"))
        .collect()
}

fn is_hashed_state_name(name: &str, prefix: &str) -> bool {
    name.strip_prefix(&format!("state-{prefix}-"))
        .and_then(|rest| rest.strip_suffix(".json"))
        .is_some_and(|hex| {
            hex.len() == 24 && hex.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
        })
}

const NO_SESSION_ENV: &[(&str, &str)] = &[("CLAUDE_SESSION_ID", ""), ("ECC_SESSION_ID", "")];

/// The first MultiEdit with an unchecked file is denied with the fact-forcing message.
#[test]
fn denies_first_multiedit_with_unchecked_file() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.edit(
        &multi_edit_input(&["/src/multi-a.js", "/src/multi-b.js"]),
        &[],
    ));
    assert!(reason.contains("Fact-Forcing Gate"));
    assert!(reason.contains("/src/multi-a.js"));
    assert!(reason.contains("GATEGUARD_EXEMPT_GLOBS"));
}

/// MultiEdit passes once every file in it has been gated.
#[test]
fn allows_multiedit_after_all_files_gated() {
    let gate = Gate::new();
    gate.edit(
        &multi_edit_input(&["/src/multi-a.js", "/src/multi-b.js"]),
        &[],
    );
    gate.edit(&multi_edit_input(&["/src/multi-b.js"]), &[]);
    let run = gate.edit(
        &multi_edit_input(&["/src/multi-a.js", "/src/multi-b.js"]),
        &[],
    );
    assert_not_denied_json(&run);
}

/// A checked-file read inside the heartbeat window does not rewrite state.
#[test]
fn does_not_rewrite_state_on_hot_path_reads_within_heartbeat_window() {
    let gate = Gate::new();
    let recently_active = now_ms() - (READ_HEARTBEAT_MS - 10 * 1000);
    gate.write_state(&json!({ "checked": ["/src/keep-alive.js"], "last_active": recently_active }));
    let before = std::fs::metadata(gate.state_file())
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(gate.read_state()["last_active"], recently_active);
    let run = gate.edit(&edit_input("/src/keep-alive.js"), &[]);
    assert_not_denied_json(&run);
    let after = std::fs::metadata(gate.state_file())
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(gate.read_state()["last_active"], recently_active);
    assert_eq!(
        after, before,
        "read should not rewrite the state file within heartbeat"
    );
}

/// A checked-file read after the heartbeat refreshes last_active.
#[test]
fn refreshes_last_active_after_heartbeat_elapses() {
    let gate = Gate::new();
    let stale = now_ms() - (READ_HEARTBEAT_MS + 5 * 1000);
    gate.write_state(&json!({ "checked": ["/src/keep-alive.js"], "last_active": stale }));
    let run = gate.edit(&edit_input("/src/keep-alive.js"), &[]);
    assert_not_denied_json(&run);
    assert!(gate.read_state()["last_active"].as_i64().unwrap() > stale);
}

/// Pruning oversized state keeps the routine Bash marker and the entry cap.
#[test]
fn preserves_bash_session_when_pruning_oversized_state() {
    let gate = Gate::new();
    let mut checked = vec!["__bash_session__".to_string()];
    checked.extend((0..80).map(|i| format!("__destructive__{i}")));
    checked.extend((0..700).map(|i| format!("/src/file-{i}.js")));
    gate.write_state(&json!({ "checked": checked, "last_active": now_ms() }));
    gate.edit(&edit_input("/src/newly-gated.js"), &[]);
    let run = gate.bash_cmd("npm test", &[]);
    assert_allowed(&run, "Bash");
    let persisted = gate.checked();
    assert!(persisted.iter().any(|k| k == "__bash_session__"));
    assert!(persisted.len() <= 500);
}

/// A raw input session_id keys retry state when session env vars are empty.
#[test]
fn uses_raw_input_session_id_when_hook_env_vars_are_missing() {
    let gate = Gate::new();
    let input = json!({ "session_id": "raw-session-1234", "tool_name": "Bash", "tool_input": { "command": "npm test" } });
    assert_denied(&gate.bash(&input, NO_SESSION_ENV));
    assert_allowed(&gate.bash(&input, NO_SESSION_ENV), "Bash");
}

/// .claude/settings.json is gated on first touch like any other file (#3845).
#[test]
fn gates_first_touch_edits_to_claude_settings_json() {
    let gate = Gate::new();
    let input = json!({
        "tool_name": "Edit",
        "tool_input": { "file_path": "/workspace/app/.claude/settings.json", "old_string": "{}", "new_string": "{\"hooks\":[]}" }
    });
    let reason = assert_denied(&gate.edit(&input, &[("GATEGUARD_EXEMPT_GLOBS", "")]));
    assert!(reason.contains("Fact-Forcing Gate"));
}

/// Read-only git status passes without the first-Bash gate.
#[test]
fn allows_read_only_git_status_without_first_bash_gating() {
    let gate = Gate::new();
    assert_allowed(&gate.bash_cmd("git status --short", &[]), "Bash");
}

/// A git read-only prefix chained to a mutating command is denied.
#[test]
fn does_not_treat_mutating_git_commands_as_read_only_introspection() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.bash_cmd("git status && rm -rf /tmp/demo", &[]));
    assert!(reason.contains("current instruction"));
}

/// A long raw session id hashes to a bounded sid-* state file and stays stable.
#[test]
fn uses_a_stable_hash_for_long_raw_session_ids() {
    let gate = Gate::new();
    let session = format!("session-{}", "x".repeat(120));
    let input = json!({ "session_id": session, "tool_name": "Bash", "tool_input": { "command": "npm test" } });
    assert_denied(&gate.bash(&input, NO_SESSION_ENV));
    let files = state_json_files(&gate);
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(is_hashed_state_name(&files[0], "sid"), "{files:?}");
    assert_allowed(&gate.bash(&input, NO_SESSION_ENV), "Bash");
}

/// Malformed JSON input passes through unchanged.
#[test]
fn passes_malformed_json_input_through_unchanged() {
    let gate = Gate::new();
    let raw = "{ not valid json";
    let run = gate.run_raw(EDIT_HOOK, raw.as_bytes(), &[]);
    assert_eq!(run.status, 0);
    assert_eq!(run.stdout, raw);
}

/// Supported read-only git subcommands pass without the first-Bash gate.
#[test]
fn allows_read_only_git_introspection_subcommands_without_first_bash_gating() {
    let gate = Gate::new();
    for command in [
        "git status --porcelain --branch",
        "git diff",
        "git diff --name-only",
        "git log --oneline --max-count=1",
        "git show HEAD:README.md",
        "git show HEAD:\"docs/install guide.md\"",
        "/usr/bin/git status --short",
        "git branch --show-current",
        "git rev-parse --abbrev-ref HEAD",
    ] {
        let run = gate.bash_cmd(command, &[]);
        assert!(!is_denied(&run), "{command} should not be denied");
        assert_allowed(&run, "Bash");
    }
}

/// Git commands outside the read-only allowlist hit the routine Bash gate.
#[test]
fn gates_non_allowlisted_git_commands_as_routine_bash() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.bash_cmd("git remote -v", &[]));
    assert!(reason.contains("current user request"));
}

/// A quoted separator in a git argument is one read-only command; a redirect is routine.
#[test]
fn checks_a_quoted_separator_in_a_git_argument_as_one_command_after_destructive_detection() {
    let gate = Gate::new();
    let run = gate.bash_cmd("git show HEAD:\"docs/a;b.md\"", &[]);
    assert_eq!(run.status, 0);
    assert!(decision(&run).is_none(), "read-only first command passes");
    let state = gate.read_state();
    assert_eq!(state["routine_readonly_passes"], 1);
    assert!(!gate.checked().iter().any(|k| k == "__bash_session__"));
    let reason = assert_denied(&gate.bash_cmd("git show HEAD:\"docs/a;b.md\" > out.txt", &[]));
    assert!(reason.contains("current user request"));
}

/// Module load prunes stale state files and keeps fresh ones.
#[test]
fn prunes_stale_state_files_while_keeping_fresh_state_files() {
    let gate = Gate::new();
    let stale = gate.state_dir().join("state-stale-session.json");
    let fresh = gate.state_dir().join("state-fresh-session.json");
    let body = json!({ "checked": [], "last_active": now_ms() }).to_string();
    std::fs::write(&stale, &body).unwrap();
    std::fs::write(&fresh, &body).unwrap();
    set_mtime_ago(&stale, 17 * 60 * 60 * 1000);
    let input = json!({ "tool_name": "Read", "tool_input": { "file_path": "/src/app.js" } });
    let run = gate.edit(&input, &[]);
    assert!(parse_output(&run.stdout).is_some());
    assert!(
        !stale.exists(),
        "stale state file should be pruned at module load"
    );
    assert!(fresh.exists(), "fresh state file should not be pruned");
}

/// transcript_path keys a tx-* state file when session ids are absent.
#[test]
fn uses_transcript_path_fallback_when_session_ids_are_absent() {
    let gate = Gate::new();
    let transcript = gate.state_dir().join("session.jsonl");
    let input = json!({
        "transcript_path": transcript.to_str().unwrap(),
        "tool_name": "Bash",
        "tool_input": { "command": "npm test" }
    });
    let env = [
        ("CLAUDE_SESSION_ID", ""),
        ("ECC_SESSION_ID", ""),
        ("CLAUDE_TRANSCRIPT_PATH", ""),
    ];
    assert_denied(&gate.bash(&input, &env));
    let files = state_json_files(&gate);
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(is_hashed_state_name(&files[0], "tx"), "{files:?}");
    assert_allowed(&gate.bash(&input, &env), "Bash");
}

/// The project directory keys a proj-* state file when no session or transcript exists.
#[test]
fn uses_project_directory_fallback_when_no_session_or_transcript_id_exists() {
    let gate = Gate::new();
    let project = gate.state_dir().join("project-root");
    let env = [
        ("CLAUDE_SESSION_ID", ""),
        ("ECC_SESSION_ID", ""),
        ("CLAUDE_TRANSCRIPT_PATH", ""),
        ("CLAUDE_PROJECT_DIR", project.to_str().unwrap()),
    ];
    let input = bash_input("npm test");
    assert_denied(&gate.bash(&input, &env));
    let files = state_json_files(&gate);
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(is_hashed_state_name(&files[0], "proj"), "{files:?}");
    assert_allowed(&gate.bash(&input, &env), "Bash");
}

/// Inputs with missing optional fields pass through, except Bash without a command.
#[test]
fn direct_run_handles_object_input_and_missing_optional_fields() {
    let gate = Gate::new();
    for input in [
        json!({ "tool_name": "Read", "tool_input": { "file_path": "/src/app.js" } }),
        json!({ "tool_name": "Edit" }),
        json!({ "tool_name": "MultiEdit", "tool_input": {} }),
    ] {
        assert_passthrough(&gate.edit(&input, &[]), &input);
    }
    let run = gate.bash(&json!({ "tool_name": "Bash", "tool_input": {} }), &[]);
    assert_denied(&run);
}

/// Bidi override characters are stripped from gated file paths.
#[test]
fn sanitizes_bidi_override_characters_in_gated_file_paths() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.edit(&edit_input("/src/\u{202e}evil.js"), &[]));
    assert!(!reason.contains('\u{202e}'));
    assert!(reason.contains("evil.js"));
}

/// Module load prunes stale temp state files and keeps fresh state.
#[test]
fn prunes_stale_state_temp_files_at_module_load() {
    let gate = Gate::new();
    let stale_tmp = gate
        .state_dir()
        .join(format!("state-{SESSION_ID}.json.tmp.1234.abcd"));
    let fresh = gate.state_dir().join("state-fresh-session.json");
    std::fs::write(&stale_tmp, "{}").unwrap();
    std::fs::write(&fresh, "{}").unwrap();
    set_mtime_ago(&stale_tmp, 61 * 60 * 1000);
    let input = json!({ "tool_name": "Read", "tool_input": { "file_path": "/src/app.js" } });
    gate.edit(&input, &[]);
    assert!(
        !stale_tmp.exists(),
        "stale temp state file should be pruned"
    );
    assert!(fresh.exists(), "fresh state file should remain");
}

fn fresh_session_edit(gate: &Gate, file_path: &str, extra: Value) -> Run {
    let mut input = json!({
        "tool_name": "Edit",
        "tool_input": { "file_path": file_path, "old_string": "a", "new_string": "b" },
        "session_id": "subagent-fresh-session"
    });
    merge(&mut input, extra);
    gate.edit(&input, NO_SESSION_ENV)
}

fn fresh_session_bash(gate: &Gate, command: &str, extra: Value) -> Run {
    let mut input = json!({
        "tool_name": "Bash",
        "tool_input": { "command": command },
        "session_id": "subagent-fresh-session"
    });
    merge(&mut input, extra);
    gate.bash(&input, NO_SESSION_ENV)
}

fn merge(target: &mut Value, extra: Value) {
    if let (Some(target), Value::Object(extra)) = (target.as_object_mut(), extra) {
        target.extend(extra);
    }
}

fn assert_json_not_denied(run: &Run) {
    let output = parse_output(&run.stdout)
        .unwrap_or_else(|| panic!("should produce JSON output: {:?}", run.stdout));
    assert!(
        !output["hookSpecificOutput"].is_object()
            || output["hookSpecificOutput"]["permissionDecision"] != "deny",
        "{}",
        run.stdout
    );
}

/// The same Edit is denied at top level and passes with agent_id.
#[test]
fn a_b_same_edit_denies_at_top_level_and_allows_with_agent_id() {
    let gate = Gate::new();
    assert_denied(&fresh_session_edit(
        &gate,
        "/src/subagent-edit.js",
        json!({}),
    ));
    let sub = fresh_session_edit(
        &gate,
        "/src/subagent-edit.js",
        json!({ "agent_id": "agent-abc-123" }),
    );
    assert_json_not_denied(&sub);
}

/// The same Write is denied at top level and passes with agent_id.
#[test]
fn a_b_same_write_denies_at_top_level_and_allows_with_agent_id() {
    let gate = Gate::new();
    let mut input = json!({
        "tool_name": "Write",
        "tool_input": { "file_path": "/src/subagent-write.js", "content": "module.exports = {};" },
        "session_id": "subagent-fresh-session"
    });
    assert_denied(&gate.edit(&input, NO_SESSION_ENV));
    merge(&mut input, json!({ "agent_id": "agent-abc-123" }));
    assert_json_not_denied(&gate.edit(&input, NO_SESSION_ENV));
}

/// The same MultiEdit is denied at top level and passes with agent_id.
#[test]
fn a_b_same_multiedit_denies_at_top_level_and_allows_with_agent_id() {
    let gate = Gate::new();
    let mut input = json!({
        "tool_name": "MultiEdit",
        "tool_input": { "edits": [
            { "file_path": "/src/subagent-multi-a.js", "old_string": "a", "new_string": "b" },
            { "file_path": "/src/subagent-multi-b.js", "old_string": "c", "new_string": "d" }
        ] },
        "session_id": "subagent-fresh-session"
    });
    assert_denied(&gate.edit(&input, NO_SESSION_ENV));
    merge(&mut input, json!({ "agent_id": "agent-abc-123" }));
    assert_json_not_denied(&gate.edit(&input, NO_SESSION_ENV));
}

/// Settings files stay gated for subagents on Edit, Write and MultiEdit (#3862).
#[test]
fn subagent_settings_edits_stay_gated_on_every_edit_tool() {
    let env = [
        ("CLAUDE_SESSION_ID", ""),
        ("ECC_SESSION_ID", ""),
        ("GATEGUARD_EXEMPT_GLOBS", ""),
    ];
    for file_path in [
        "/workspace/app/.claude/settings.json",
        "/workspace/app/.claude/settings.local.json",
    ] {
        let edit =
            json!({ "file_path": file_path, "old_string": "{}", "new_string": "{\"hooks\":[]}" });
        for mut input in [
            json!({ "tool_name": "MultiEdit", "tool_input": { "edits": [edit.clone()] } }),
            json!({ "tool_name": "Edit", "tool_input": edit.clone() }),
            json!({ "tool_name": "Write", "tool_input": { "file_path": file_path, "content": "{\"hooks\":[]}" } }),
        ] {
            merge(
                &mut input,
                json!({ "session_id": "subagent-fresh-session", "agent_id": "agent-abc-123" }),
            );
            let run = Gate::new().edit(&input, &env);
            assert!(
                is_denied(&run),
                "{} {file_path} must be denied",
                input["tool_name"]
            );
        }
    }
}

/// Routine Bash stays gated inside a subagent.
#[test]
fn routine_bash_remains_gated_in_subagent_context() {
    let gate = Gate::new();
    let run = fresh_session_bash(&gate, "npm test", json!({ "agent_id": "agent-abc-123" }));
    assert!(assert_denied(&run).contains("current user request"));
}

/// Destructive Bash stays gated inside a subagent.
#[test]
fn destructive_bash_remains_gated_in_subagent_context() {
    let gate = Gate::new();
    let run = fresh_session_bash(
        &gate,
        "rm -rf /tmp/demo-path",
        json!({ "agent_id": "agent-abc-123" }),
    );
    assert!(assert_denied(&run).contains("Destructive command detected"));
}

/// parent_tool_use_id and parentToolUseId both mark subagent file edits.
#[test]
fn parent_tool_use_id_and_parenttooluseid_mark_subagent_file_edits() {
    let gate = Gate::new();
    let snake = fresh_session_edit(
        &gate,
        "/src/subagent-parent-snake.js",
        json!({ "parent_tool_use_id": "toolu_parent_01" }),
    );
    assert_json_not_denied(&snake);
    let camel = fresh_session_edit(
        &gate,
        "/src/subagent-parent-camel.js",
        json!({ "parentToolUseId": "toolu_parent_02" }),
    );
    assert_json_not_denied(&camel);
}

/// Empty, whitespace, numeric and null agent markers do not bypass file gates.
#[test]
fn empty_and_non_string_subagent_markers_do_not_bypass_file_gates() {
    let gate = Gate::new();
    for (name, extra) in [
        ("empty", json!({ "agent_id": "" })),
        ("whitespace", json!({ "agent_id": "   " })),
        ("numeric", json!({ "agent_id": 12345 })),
        ("null", json!({ "agent_id": null })),
    ] {
        let run = fresh_session_edit(&gate, &format!("/src/subagent-marker-{name}.js"), extra);
        assert!(is_denied(&run), "{name} marker should not bypass the gate");
    }
}

/// Two subagent Edits on different files both pass.
#[test]
fn two_sequential_subagent_edits_on_different_files_both_pass() {
    let gate = Gate::new();
    for file in ["/src/subagent-seq-a.js", "/src/subagent-seq-b.js"] {
        let run = fresh_session_edit(&gate, file, json!({ "agent_id": "agent-seq" }));
        assert_json_not_denied(&run);
    }
}

/// Short-form git push -f is destructive.
#[test]
fn denies_short_form_git_push_f_as_destructive() {
    expect_destructive_deny("git push -f origin main");
}

/// git reset --hard is destructive even after a -c global option.
#[test]
fn denies_git_reset_hard_even_with_intervening_c_global_option() {
    expect_destructive_deny("git -c core.foo=bar reset --hard");
}

/// rm -fr is destructive.
#[test]
fn denies_rm_fr_reverse_flag_order() {
    expect_destructive_deny("rm -fr /tmp/junk");
}

/// rm -r -f is destructive.
#[test]
fn denies_rm_r_f_split_flag_form() {
    expect_destructive_deny("rm -r -f /tmp/junk");
}

/// rm --recursive --force is destructive.
#[test]
fn denies_rm_recursive_force_long_flag_form() {
    expect_destructive_deny("rm --recursive --force /tmp/junk");
}

/// git reset HEAD --hard is destructive.
#[test]
fn denies_git_reset_head_hard_with_intervening_ref() {
    expect_destructive_deny("git reset HEAD --hard");
}

/// git clean -fd is destructive.
#[test]
fn denies_git_clean_fd_combined_force_dirs_flag() {
    expect_destructive_deny("git clean -fd");
}

/// A destructive command in a later pipeline segment is denied.
#[test]
fn denies_destructive_command_in_second_chained_segment() {
    expect_destructive_deny("echo y | rm -rf /tmp/junk");
}

/// A destructive command inside $() is denied.
#[test]
fn denies_destructive_command_inside_command_substitution() {
    expect_destructive_deny("echo $(rm -rf /tmp/junk)");
}

/// A destructive command inside backticks is denied.
#[test]
fn denies_destructive_command_inside_backticks() {
    expect_destructive_deny("echo `git push -f origin main`");
}

/// A destructive phrase quoted in a commit message is allowed.
#[test]
fn allows_destructive_phrase_quoted_inside_a_commit_message() {
    expect_allow("git commit -m \"fix: rm -rf race in worker\"");
}

/// A SQL phrase quoted in a commit message is allowed.
#[test]
fn allows_sql_phrase_quoted_inside_a_commit_message() {
    expect_allow("git commit -m \"docs: explain when drop table is safe\"");
}

/// Quoted destructive SQL passed to SQL clients is denied (#3024).
#[test]
fn denies_quoted_destructive_sql_passed_to_sql_clients() {
    expect_destructive_deny("psql -c \"drop table users\"");
    expect_destructive_deny("psql -c 'truncate audit_log'");
    expect_destructive_deny("mysql -e \"delete from sessions\"");
    expect_destructive_deny("sqlite3 app.db \"DROP TABLE users\"");
}

/// DROP DATABASE, DROP SCHEMA and ALTER TABLE ... DROP COLUMN to SQL clients are denied.
#[test]
fn denies_drop_database_drop_schema_and_alter_table_drop_column_passed_to_sql_clients() {
    for command in [
        "psql -c \"DROP DATABASE prod\"",
        "psql -c \"drop database if exists app_dev\"",
        "mysql -e \"DROP DATABASE app\"",
        "psql -c \"DROP SCHEMA public CASCADE\"",
        "mysql -e \"DROP SCHEMA app\"",
        "psql -c \"ALTER TABLE users DROP COLUMN email\"",
        "psql -c \"ALTER TABLE IF EXISTS ONLY public.users DROP COLUMN IF EXISTS email CASCADE\"",
        "sqlite3 app.db \"ALTER TABLE users DROP COLUMN email\"",
        "sudo -u postgres psql -c \"drop database prod\"",
        "psql -c \"drop database prod\"; echo done",
    ] {
        expect_destructive_deny(command);
    }
}

/// Non-destructive ALTER TABLE forms and quoted DROP DATABASE mentions are allowed.
#[test]
fn allows_non_destructive_alter_table_forms_and_quoted_drop_database_mentions() {
    for command in [
        "psql -c \"ALTER TABLE users ALTER COLUMN email DROP DEFAULT\"",
        "psql -c \"ALTER TABLE users ALTER COLUMN email DROP NOT NULL\"",
        "psql -c \"ALTER TABLE users ADD COLUMN note text\"",
        "psql -c \"ALTER TABLE users ADD COLUMN note text; SELECT 'drop column'\"",
        "psql -c \"SELECT 'drop database' AS label\"",
        "git commit -m \"docs: explain drop database recovery\"",
        "echo \"drop schema public cascade\"",
    ] {
        expect_allow(command);
    }
}

/// Quoted destructive SQL through sudo and env wrappers is denied.
#[test]
fn denies_quoted_destructive_sql_through_sudo_env_wrappers() {
    for command in [
        "sudo -u postgres psql -c \"drop table users\"",
        "env PGUSER=postgres psql -c \"drop table users\"",
        "env PGPASSWORD=value psql -c \"drop table users\"",
        "env -C /tmp psql -c \"drop table users\"",
        "env --chdir /tmp psql -c \"drop table users\"",
    ] {
        expect_destructive_deny(command);
    }
}

/// Destructive SQL through wrapper sh -c chains is denied.
#[test]
fn denies_destructive_sql_through_wrapper_sh_c_chains() {
    expect_destructive_deny("sudo sh -c 'psql -c \"drop table users\"'");
    expect_destructive_deny("env sh -c 'psql -c \"drop table users\"'");
}

/// Destructive SQL through shell flag clusters, su and taskset is denied.
#[test]
fn denies_destructive_sql_through_shell_flag_clusters_su_and_taskset() {
    for command in [
        "bash -lc \"psql -c 'drop table users'\"",
        "sh -ec \"psql -c 'drop table users'\"",
        "sudo su postgres -c \"psql -c 'drop table users'\"",
        "su - postgres -c \"psql -c 'drop table users'\"",
        "su -lc \"psql -c 'drop table users'\" postgres",
        "su --command=\"psql -c 'drop table users'\" postgres",
        "su postgres -- -c \"psql -c 'drop table users'\"",
        "su postgres -c \"echo ok\" -c \"psql -c 'drop table users'\"",
        "su -c \"psql -c 'drop table users'\" -c \"echo ok\" postgres",
        "taskset -c 0 psql -c \"drop table users\"",
        "taskset 0x3 psql -c \"drop table users\"",
    ] {
        expect_destructive_deny(command);
    }
}

/// A command nested past the shell -c recursion limit fails closed.
#[test]
fn denies_a_command_nested_past_the_shell_c_recursion_limit() {
    let mut command = "psql -c \"drop table users\"".to_string();
    for _ in 0..6 {
        command = format!("sh -c {}", serde_json::to_string(&command).unwrap());
    }
    expect_destructive_deny(&command);
}

/// Harmless commands under shell flag clusters, su and taskset are allowed.
#[test]
fn allows_harmless_commands_under_shell_flag_clusters_su_and_taskset() {
    expect_allow("bash -lc \"psql -c 'select count(*) from users'\"");
    expect_allow("su postgres -c \"psql -c 'select 1'\"");
    expect_allow("taskset -c 0 git status");
}

/// SQL string literals and non-SQL clients mentioning SQL are allowed.
#[test]
fn allows_sql_string_literals_and_non_sql_clients_mentioning_sql() {
    expect_allow("psql -c \"SELECT 'drop table' FROM audit_log\"");
    expect_allow("psql -c \"SELECT $tag$drop table users$tag$ FROM t\"");
    expect_allow("echo \"drop table users\"");
}

/// Destructive SQL prose inside a quoted heredoc is allowed.
#[test]
fn allows_destructive_sql_prose_inside_a_quoted_heredoc() {
    expect_allow("cat > migration-notes.md <<'EOF'\nThis migration will DROP TABLE old_sessions after verification.\nEOF");
}

/// Destructive prose and separators inside an unquoted heredoc are allowed.
#[test]
fn allows_destructive_prose_and_separators_inside_an_unquoted_heredoc() {
    expect_allow("cat > migration-notes.md <<EOF\nDocument only: DELETE FROM sessions; rm -rf old-cache\nEOF");
}

/// Destructive prose inside a tab-stripping heredoc is allowed.
#[test]
fn allows_destructive_prose_inside_a_tab_stripping_heredoc() {
    expect_allow(
        "cat > migration-notes.md <<-EOF\n\tTRUNCATE old_sessions; rm -rf old-cache\n\tEOF",
    );
}

/// Multiple heredoc redirections are read in declaration order.
#[test]
fn handles_multiple_heredoc_redirections_in_declaration_order() {
    expect_allow("cat <<ONE <<'TWO'\nDELETE FROM sessions is documentation here.\nONE\n$(rm -rf /tmp/example-only)\nTWO");
}

/// A heredoc payload consumed by a shell fails closed.
#[test]
fn fails_closed_when_a_shell_consumes_the_heredoc_payload() {
    for command in [
        "bash <<EOF\nrm -rf /tmp/shell-input-target\nEOF",
        "sh <<'EOF'\ngit reset --hard\nEOF",
        "cat <<EOF | sh\nrm -rf /tmp/piped-shell-target\nEOF",
        "cat > /tmp/review-script <<'EOF'\nrm -rf /tmp/persisted-target\nEOF\nbash /tmp/review-script",
    ] {
        expect_destructive_deny(command);
    }
}

/// A here-string is not rescanned as a heredoc.
#[test]
fn does_not_rescan_a_here_string_as_a_heredoc() {
    expect_destructive_deny("cat <<<EOF\nrm -rf /tmp/here-string-followup");
}

/// Heredoc scanning uses shell-correct single-quote escaping.
#[test]
fn uses_shell_correct_single_quote_escaping_while_finding_heredocs() {
    expect_destructive_deny("echo 'a\\'X'<<EOF 'Y'b\\'\nrm -rf /tmp/quoted-followup");
}

/// An unclosed heredoc body fails closed.
#[test]
fn fails_closed_on_an_unclosed_heredoc_body() {
    expect_destructive_deny("cat <<EOF\nrm -rf /tmp/unclosed-heredoc");
}

/// Destructive commands after a heredoc terminator are denied.
#[test]
fn still_denies_destructive_commands_after_a_heredoc_terminator() {
    expect_destructive_deny("cat > migration-notes.md <<'EOF'\nDROP TABLE is documentation here.\nEOF\nrm -rf /tmp/real-target");
}

/// Command substitutions inside an unquoted heredoc are denied.
#[test]
fn still_denies_command_substitutions_inside_an_unquoted_heredoc() {
    expect_destructive_deny("cat > output.txt <<EOF\n$(rm -rf /tmp/expanded-target)\nEOF");
}

/// Literal command substitutions inside a quoted heredoc are allowed.
#[test]
fn allows_literal_command_substitutions_inside_a_quoted_heredoc() {
    expect_allow("cat > example.md <<'EOF'\n$(rm -rf /tmp/example-only)\nEOF");
}

/// An arithmetic shift is not a heredoc.
#[test]
fn does_not_mistake_an_arithmetic_shift_for_a_heredoc() {
    expect_destructive_deny("echo $((1 << 2))\nrm -rf /tmp/real-target");
}

/// A named arithmetic shift operand is not a heredoc.
#[test]
fn does_not_mistake_a_named_arithmetic_shift_operand_for_a_heredoc() {
    expect_destructive_deny("echo $((flags << WIDTH))\nrm -rf /tmp/real-target");
}

/// Multiline arithmetic shift contexts fail closed.
#[test]
fn fails_closed_on_multiline_arithmetic_shift_contexts() {
    for command in [
        "((\nflags << WIDTH\n))\nrm -rf /tmp/real-target",
        "$((\nflags << WIDTH\n))\nrm -rf /tmp/real-target",
        "$[\nflags << WIDTH\n]\nrm -rf /tmp/real-target",
    ] {
        expect_destructive_deny(command);
    }
}

/// A conditional string operator is not a heredoc.
#[test]
fn does_not_mistake_a_conditional_string_operator_for_a_heredoc() {
    expect_destructive_deny("[[ alpha << omega ]]\nrm -rf /tmp/real-target");
}

/// Heredoc markers inside operator-adjacent comments are ignored.
#[test]
fn does_not_parse_heredocs_inside_operator_adjacent_comments() {
    expect_destructive_deny("true;# <<EOF\nrm -rf /tmp/real-target");
}

/// Heredoc markers inside multiline quotes fail closed.
#[test]
fn fails_closed_on_heredoc_markers_inside_multiline_quotes() {
    expect_destructive_deny(
        "printf '%s' \"literal\n<<EOF\nstill literal\"\nrm -rf /tmp/real-target",
    );
}

/// ANSI-C quoted heredoc delimiters fail closed.
#[test]
fn fails_closed_on_ansi_c_quoted_heredoc_delimiters() {
    expect_destructive_deny("cat <<$'EOF'\ndocumentation\nEOF\nrm -rf /tmp/real-target");
}

/// Escaped heredoc delimiter words fail closed.
#[test]
fn fails_closed_on_escaped_heredoc_delimiter_words() {
    expect_destructive_deny("cat <<E\\\nOF\ndocumentation\nEOF\nrm -rf /tmp/real-target");
}

/// Multiline command substitutions inside an unquoted heredoc are denied.
#[test]
fn denies_multiline_command_substitutions_inside_an_unquoted_heredoc() {
    expect_destructive_deny("cat <<EOF\n$(\nrm -rf /tmp/expanded-target\n)\nEOF");
}

/// Multiline backtick substitutions inside an unquoted heredoc are denied.
#[test]
fn denies_multiline_backtick_substitutions_inside_an_unquoted_heredoc() {
    expect_destructive_deny("cat <<EOF\n`\nrm -rf /tmp/expanded-target\n`\nEOF");
}

/// Line-continued command substitutions inside an unquoted heredoc are denied.
#[test]
fn denies_line_continued_command_substitutions_inside_an_unquoted_heredoc() {
    expect_destructive_deny("cat <<EOF\n$\\\n(\nrm -rf /tmp/expanded-target\n)\nEOF");
}

/// Command names split by heredoc line continuation are denied.
#[test]
fn denies_split_command_names_after_heredoc_line_continuation() {
    expect_destructive_deny("cat <<EOF\n$(r\\\nm -rf /tmp/expanded-target\n)\nEOF");
}

/// Tab stripping that joins rm and -rf yields a harmless command name.
#[test]
fn allows_a_joined_command_when_tab_stripping_removes_the_option_separator() {
    expect_allow("cat <<-EOF\n\t$(rm\\\n\t-rf /tmp/expanded-target)\nEOF");
}

/// Command names split across tab-stripped heredoc continuations are denied.
#[test]
fn denies_split_command_names_after_tab_stripped_heredoc_continuations() {
    expect_destructive_deny("cat <<-EOF\n\t$(r\\\n\tm -rf /tmp/expanded-target)\nEOF");
}

/// Line-continued unquoted heredoc terminators fail closed.
#[test]
fn fails_closed_on_line_continued_unquoted_heredoc_terminators() {
    expect_destructive_deny("cat <<EOF\npayload\nEO\\\nF\nrm -rf /tmp/real-target");
}

/// Escaped command-substitution prose in an unquoted heredoc is allowed.
#[test]
fn allows_escaped_command_substitution_prose_in_an_unquoted_heredoc() {
    expect_allow("cat <<EOF\n\\$(echo example)\nDROP TABLE is documentation here.\nEOF");
}

/// The #2886 migration-doc heredoc with DROP TABLE prose is allowed.
#[test]
fn allows_2886_migration_doc_heredoc_repro_with_drop_table_prose() {
    expect_allow("cat > migration-notes.md <<'EOF'\nThis migration will DROP TABLE old_sessions once we've verified nothing reads from it anymore.\nEOF");
}

/// Destructive SQL prose inside a tee heredoc is allowed.
#[test]
fn allows_destructive_sql_prose_inside_a_tee_heredoc() {
    expect_allow("tee migration-notes.md <<'EOF'\nThis migration will DROP TABLE old_sessions after verification.\nEOF");
}

/// Destructive rm prose inside a path-qualified cat heredoc is allowed.
#[test]
fn allows_destructive_rm_prose_inside_a_path_qualified_cat_heredoc() {
    expect_allow(
        "/bin/cat > notes.md <<'EOF'\nCleanup steps mention rm -rf old-cache; do not run yet.\nEOF",
    );
}

/// Destructive prose inside a command-wrapped cat heredoc is allowed.
#[test]
fn allows_destructive_prose_inside_a_command_wrapped_cat_heredoc() {
    expect_allow(
        "command cat > notes.md <<'EOF'\nNotes: DELETE FROM sessions; truncate staging.\nEOF",
    );
}

/// Real destructive commands outside heredoc prose are denied.
#[test]
fn still_denies_real_destructive_commands_not_heredoc_prose() {
    expect_destructive_deny("rm -rf /tmp/real-destructive-target");
    expect_destructive_deny("git reset --hard");
    expect_destructive_deny("drop table old_sessions");
}

/// tee piping a heredoc payload into a shell fails closed.
#[test]
fn fails_closed_when_tee_pipes_heredoc_payload_into_a_shell() {
    expect_destructive_deny("tee notes.md <<EOF | bash\nrm -rf /tmp/tee-piped-shell-target\nEOF");
}

/// Substitutions inside literal quote characters in an unquoted heredoc are denied.
#[test]
fn denies_substitutions_inside_literal_quote_characters_in_an_unquoted_heredoc() {
    for payload in [
        "'$(rm -rf /tmp/expanded-target)'",
        "\"$(rm -rf /tmp/expanded-target)\"",
        "'`rm -rf /tmp/expanded-target`'",
    ] {
        expect_destructive_deny(&format!("cat <<EOF\n{payload}\nEOF"));
    }
}

/// Quoted destructive prose inside a harmless heredoc substitution is allowed.
#[test]
fn allows_quoted_destructive_prose_inside_a_harmless_heredoc_substitution() {
    expect_allow("cat <<EOF\n$(printf '%s' 'rm -rf /tmp/example-only')\nEOF");
}

/// Destructive commands after arithmetic shifts are denied.
#[test]
fn still_denies_destructive_commands_after_arithmetic_shifts() {
    for shift in [
        "echo $((1 << 2))",
        "echo $((x << 2))",
        "(( 1 << 2 ))",
        "echo $[x << 1]",
    ] {
        expect_destructive_deny(&format!("{shift}\nrm -rf /tmp/shift-target"));
    }
}

/// --force-if-includes with a lease on a non-shared branch is allowed.
#[test]
fn allows_git_push_force_if_includes_as_a_safety_checked_variant_on_a_non_shared_branch() {
    expect_allow("git push --force-with-lease --force-if-includes origin feature-branch");
}

/// Ref- and history-destroying git commands are destructive (#3154, #3151).
#[test]
fn denies_ref_and_history_destroying_git_commands_as_destructive() {
    for command in [
        "git branch -D feature",
        "git branch --delete --force feature",
        "git branch -d -f feature",
        "git stash drop",
        "git stash drop stash@{0}",
        "git stash clear",
        "git reflog expire --expire=now --all",
        "git reflog delete HEAD@{2}",
        "git update-ref -d refs/heads/x",
        "git update-ref --delete refs/heads/x",
        "git restore foo.ts",
        "git restore .",
        "git restore --worktree foo.ts",
        "git restore -W foo.ts",
        "git restore --staged --worktree foo.ts",
        "git restore -s HEAD foo.ts",
        "git push --force-with-lease origin main",
        "git push --force-with-lease origin HEAD:main",
        "git push --force-with-lease origin +refs/heads/master:refs/heads/master",
        "git push --force-with-lease --force-if-includes origin main",
        "git push --force-with-lease --repo origin main",
    ] {
        expect_destructive_deny(command);
    }
}

/// Non-destroying git ref and stash commands are allowed (#3154, #3151).
#[test]
fn allows_safe_git_ref_and_stash_commands() {
    for command in [
        "git branch -d feature",
        "git branch -f feature",
        "git stash list",
        "git stash show",
        "git reflog show",
        "git update-ref refs/heads/x abc1234",
        "git restore --staged foo.ts",
        "git restore -S foo.ts",
        "git restore --source=HEAD --staged foo.ts",
        "git push --force-with-lease origin feature-branch",
        "git push --force-with-lease",
        "git push --force-with-lease -o ci.skip origin feature-branch",
    ] {
        expect_allow(command);
    }
}

/// Bare --force with --force-if-includes is destructive.
#[test]
fn denies_git_push_force_even_with_force_if_includes_present() {
    expect_destructive_deny("git push --force --force-if-includes origin main");
}

/// Bare --force mixed with lease flags is destructive.
#[test]
fn denies_git_push_when_bare_force_is_mixed_with_lease_flags() {
    expect_destructive_deny("git push --force-with-lease --force origin main");
}

/// A +refspec bare branch push is destructive.
#[test]
fn denies_git_push_with_refspec_prefix_bare_branch() {
    expect_destructive_deny("git push origin +main");
}

/// A +refspec full ref push is destructive.
#[test]
fn denies_git_push_with_refspec_prefix_full_ref() {
    expect_destructive_deny("git push origin +refs/heads/main:refs/heads/main");
}

/// git switch --discard-changes is destructive.
#[test]
fn denies_git_switch_discard_changes() {
    expect_destructive_deny("git switch --discard-changes feature");
}

/// git switch --force is destructive.
#[test]
fn denies_git_switch_force() {
    expect_destructive_deny("git switch --force main");
}

/// git switch -f is destructive.
#[test]
fn denies_git_switch_f_short_form() {
    expect_destructive_deny("git switch -f main");
}

/// git switch -C is destructive.
#[test]
fn denies_git_switch_c_force_create() {
    expect_destructive_deny("git switch -C feature");
}

/// Plain git switch is allowed.
#[test]
fn still_allows_plain_git_switch() {
    expect_allow("git switch feature");
}

/// rm -rf in a backtick subshell is destructive.
#[test]
fn denies_rm_rf_nested_inside_a_backtick_subshell() {
    expect_destructive_deny("echo y | `rm -rf /tmp/junk`");
}

/// rm -rf in a $() subshell is destructive.
#[test]
fn denies_rm_rf_nested_inside_a_dollar_paren_subshell() {
    expect_destructive_deny("echo y | $(rm -rf /tmp/junk)");
}

/// rm -rf in a double-quoted command substitution is destructive.
#[test]
fn denies_rm_rf_inside_double_quoted_command_substitution() {
    expect_destructive_deny("echo \"$(rm -rf /tmp/junk)\"");
}

/// rm -rf in a (...) subshell group is destructive.
#[test]
fn denies_rm_rf_inside_plain_subshell_group() {
    expect_destructive_deny("(rm -rf /tmp/junk)");
}

/// rm -rf in ((...)) is treated conservatively as destructive.
#[test]
fn denies_rm_rf_inside_arithmetic_eval_treated_conservatively() {
    expect_destructive_deny("((rm -rf /tmp/junk))");
}

/// rm -rf in a { ...; } brace group is destructive.
#[test]
fn denies_rm_rf_inside_brace_group() {
    expect_destructive_deny("{ rm -rf /tmp/junk; }");
}

/// git push --force in a (...) subshell group is destructive.
#[test]
fn denies_git_push_force_inside_plain_subshell_group() {
    expect_destructive_deny("(git push --force origin main)");
}

/// git push --force in a { ...; } brace group is destructive.
#[test]
fn denies_git_push_force_inside_brace_group() {
    expect_destructive_deny("{ git push --force origin main; }");
}

/// rm -rf nested across () and {} is destructive.
#[test]
fn denies_rm_rf_nested_across_parens_and_braces() {
    expect_destructive_deny("(echo y; { rm -rf /tmp/junk; })");
}

/// rm -rf nested across $() and () is destructive.
#[test]
fn denies_rm_rf_nested_across_dollar_paren_and_parens() {
    expect_destructive_deny("$(echo y; (rm -rf /tmp/junk))");
}

/// rm -rf in a (...) group after an escaped apostrophe in $'...' is destructive.
#[test]
fn denies_rm_rf_in_a_group_after_an_escaped_apostrophe_in_ansi_c_string() {
    expect_destructive_deny("echo $'it\\'s'; (rm -rf /tmp/junk)");
}

/// A single-quoted (rm -rf ...) literal is allowed.
#[test]
fn allows_literal_rm_rf_subshell_inside_single_quotes() {
    expect_allow("git commit -m '(rm -rf /tmp/junk)'");
}

/// A double-quoted (rm -rf ...) literal is allowed.
#[test]
fn allows_literal_rm_rf_subshell_inside_double_quotes() {
    expect_allow("echo \"(rm -rf /tmp/junk)\"");
}

/// A double-quoted { rm -rf ...; } literal is allowed.
#[test]
fn allows_literal_rm_rf_brace_group_inside_double_quotes() {
    expect_allow("echo \"{ rm -rf /tmp/junk; }\"");
}

/// A non-destructive (echo hello) is allowed.
#[test]
fn allows_non_destructive_echo_subshell() {
    expect_allow("(echo hello)");
}

/// A non-destructive { echo hello; } is allowed.
#[test]
fn allows_non_destructive_echo_brace_group() {
    expect_allow("{ echo hello; }");
}

/// {rm without a following space is not a brace group.
#[test]
fn allows_rm_rf_brace_literal_without_space() {
    expect_allow("echo {rm -rf /tmp/junk}");
}

/// A } inside a backtick does not close the brace group early.
#[test]
fn denies_rm_rf_in_brace_group_with_backtick_containing_close_brace() {
    expect_destructive_deny("{ echo `echo }`; rm -rf /tmp/junk; }");
}

/// A } inside $() does not close the brace group early.
#[test]
fn denies_rm_rf_in_brace_group_with_dollar_paren_containing_close_brace() {
    expect_destructive_deny("{ echo $(echo \"}\"); rm -rf /tmp/junk; }");
}

/// A } inside nested () does not close the brace group early.
#[test]
fn denies_rm_rf_in_brace_group_with_nested_parens_containing_close_brace() {
    expect_destructive_deny("{ (echo \"}\"); rm -rf /tmp/junk; }");
}

/// A } inside a $() body does not close the brace group early.
#[test]
fn denies_rm_rf_in_brace_group_with_dollar_paren_body_containing_close_brace() {
    expect_destructive_deny("{ x=$(echo a}b); rm -rf /tmp/junk; }");
}

/// A foo{ token does not delay the brace group close.
#[test]
fn denies_rm_rf_when_token_like_foo_brace_appears_before_brace_group_close() {
    expect_destructive_deny("{ echo foo{bar; rm -rf /tmp/junk; }");
}

const EXTRA_SQL_RESETS: &str = "supabase\\s+db\\s+reset|prisma\\s+migrate\\s+reset";

/// GATEGUARD_BASH_ROUTINE_DISABLED=1 skips the routine Bash gate (#2078).
#[test]
fn gateguard_bash_routine_disabled_1_skips_routine_bash_gate() {
    let gate = Gate::new();
    let run = gate.bash_cmd("ls -la", &[("GATEGUARD_BASH_ROUTINE_DISABLED", "1")]);
    assert_allowed(&run, "Bash");
}

/// GATEGUARD_BASH_ROUTINE_DISABLED accepts truthy aliases.
#[test]
fn gateguard_bash_routine_disabled_accepts_truthy_aliases() {
    let gate = Gate::new();
    for value in ["true", "on", "yes", "enabled", "TRUE", "On"] {
        let run = gate.bash_cmd(
            "grep foo bar.txt",
            &[("GATEGUARD_BASH_ROUTINE_DISABLED", value)],
        );
        assert!(
            !is_denied(&run),
            "value={value}: should not deny routine bash"
        );
        assert_allowed(&run, "Bash");
    }
}

/// With GATEGUARD_BASH_ROUTINE_DISABLED unset the first routine Bash is denied.
#[test]
fn gateguard_bash_routine_disabled_unset_preserves_baseline() {
    let gate = Gate::new();
    assert_denied(&gate.bash_cmd("npm test", &[]));
}

/// Falsy or unknown GATEGUARD_BASH_ROUTINE_DISABLED values keep the routine gate.
#[test]
fn gateguard_bash_routine_disabled_falsy_values_keep_current_behavior() {
    for value in ["0", "false", "off", "", "random-value"] {
        let gate = Gate::new();
        let run = gate.bash_cmd("npm test", &[("GATEGUARD_BASH_ROUTINE_DISABLED", value)]);
        assert!(
            is_denied(&run),
            "value={value:?}: routine gate should still fire"
        );
    }
}

/// GATEGUARD_BASH_ROUTINE_DISABLED=1 leaves the destructive gate active.
#[test]
fn gateguard_bash_routine_disabled_1_does_not_disable_destructive_bash_gate() {
    let gate = Gate::new();
    let run = gate.bash_cmd(
        "rm -rf /important/data",
        &[("GATEGUARD_BASH_ROUTINE_DISABLED", "1")],
    );
    assert_destructive(&run);
}

/// A GATEGUARD_BASH_EXTRA_DESTRUCTIVE phrase fires the destructive gate.
#[test]
fn gateguard_bash_extra_destructive_custom_phrase_fires_destructive_gate() {
    let gate = Gate::new();
    let run = gate.bash_cmd(
        "supabase db reset --linked",
        &[("GATEGUARD_BASH_EXTRA_DESTRUCTIVE", EXTRA_SQL_RESETS)],
    );
    assert_destructive(&run);
}

/// The second alternation member of GATEGUARD_BASH_EXTRA_DESTRUCTIVE also fires.
#[test]
fn gateguard_bash_extra_destructive_second_member_of_alternation_also_fires() {
    let gate = Gate::new();
    let run = gate.bash_cmd(
        "prisma migrate reset --force",
        &[("GATEGUARD_BASH_EXTRA_DESTRUCTIVE", EXTRA_SQL_RESETS)],
    );
    assert_denied(&run);
}

/// An invalid GATEGUARD_BASH_EXTRA_DESTRUCTIVE regex degrades to the baseline gate.
#[test]
fn gateguard_bash_extra_destructive_invalid_regex_degrades_to_baseline() {
    let gate = Gate::new();
    let run = gate.bash_cmd(
        "npm test",
        &[("GATEGUARD_BASH_EXTRA_DESTRUCTIVE", "(unclosed")],
    );
    assert_eq!(run.status, 0, "malformed regex must not crash hook");
    assert_denied(&run);
}

/// Without GATEGUARD_BASH_EXTRA_DESTRUCTIVE a custom phrase gets the routine denial.
#[test]
fn gateguard_bash_extra_destructive_unset_does_not_affect_baseline() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.bash_cmd("supabase db reset --linked", &[]));
    assert!(!reason.contains("rollback"));
    assert!(!reason.contains("Destructive"));
}

/// A GATEGUARD_BASH_EXTRA_DESTRUCTIVE phrase inside $() is caught.
#[test]
fn gateguard_bash_extra_destructive_custom_phrase_inside_dollar_paren_also_caught() {
    let gate = Gate::new();
    let run = gate.bash_cmd(
        "echo \"running\" && $(supabase db reset)",
        &[(
            "GATEGUARD_BASH_EXTRA_DESTRUCTIVE",
            "supabase\\s+db\\s+reset",
        )],
    );
    assert_denied(&run);
}

/// find -exec rm is destructive.
#[test]
fn denies_find_exec_rm_as_destructive() {
    expect_destructive_deny("find . -name \"*.tmp\" -exec rm {} \\;");
}

/// find -exec rm -rf is destructive.
#[test]
fn denies_find_exec_rm_rf_as_destructive() {
    expect_destructive_deny("find . -name \"*.tmp\" -exec rm -rf {} \\;");
}

/// find -exec rmdir is destructive.
#[test]
fn denies_find_exec_rmdir_as_destructive() {
    expect_destructive_deny("find . -name \"*.tmp\" -exec rmdir {} \\;");
}

/// find -exec unlink is destructive.
#[test]
fn denies_find_exec_unlink_as_destructive() {
    expect_destructive_deny("find . -name \"*.tmp\" -exec unlink {} \\;");
}

/// find -exec git reset --hard is destructive.
#[test]
fn denies_find_exec_git_reset_hard_as_destructive() {
    expect_destructive_deny("find . -name \"*.tmp\" -exec git reset --hard {} \\;");
}

/// find -exec rm after && is destructive.
#[test]
fn denies_find_exec_rm_preceded_by_and() {
    expect_destructive_deny("echo x && find . -exec rm {} \\;");
}

/// find -exec rm -rf after ; is destructive.
#[test]
fn denies_find_exec_rm_rf_preceded_by_semicolon() {
    expect_destructive_deny("true; find . -name \"*.log\" -exec rm -rf {} \\;");
}

/// find -exec rm in a pipeline is destructive.
#[test]
fn denies_find_exec_rm_in_pipeline() {
    expect_destructive_deny("echo start | find . -exec rm {} \\;");
}

/// find -exec rm after || is destructive.
#[test]
fn denies_find_exec_rm_after_or_chain() {
    expect_destructive_deny("false || find . -exec rm {} \\;");
}

/// rm -rf after a newline separator is destructive (GHSA-4v57).
#[test]
fn denies_rm_rf_after_a_newline_separator() {
    expect_destructive_deny("echo safe\nrm -rf /tmp/victim");
}

/// A single-quoted rm command word is destructive (GHSA-4v57).
#[test]
fn denies_a_single_quoted_rm_command_word() {
    expect_destructive_deny("'rm' -rf /tmp/victim");
}

/// A double-quoted rm command word is destructive (GHSA-4v57).
#[test]
fn denies_a_double_quoted_rm_command_word() {
    expect_destructive_deny("\"rm\" -rf /tmp/victim");
}

/// rm -rf wrapped in sh -c is destructive (GHSA-4v57).
#[test]
fn denies_rm_rf_wrapped_in_sh_c() {
    expect_destructive_deny("sh -c 'rm -rf /tmp/victim'");
}

/// rm -rf wrapped in bash -c is destructive (GHSA-4v57).
#[test]
fn denies_rm_rf_wrapped_in_bash_c() {
    expect_destructive_deny("bash -c 'rm -rf /tmp/victim'");
}

/// find -exec with a quoted rm binary is destructive (GHSA-4v57).
#[test]
fn denies_find_exec_with_a_quoted_rm_binary() {
    expect_destructive_deny("find . -name '*.tmp' -exec 'rm' {} \\;");
}

/// rm -rf inside a quoted echo argument is not flagged destructive.
#[test]
fn still_allows_rm_rf_inside_a_quoted_echo_argument() {
    let gate = Gate::new();
    let run = gate.bash_cmd("echo \"to clean run: rm -rf build\"", &[]);
    assert_eq!(run.status, 0);
    let reason = decision(&run)
        .and_then(|d| d["permissionDecisionReason"].as_str().map(str::to_string))
        .unwrap_or_default();
    assert!(!reason.contains("Destructive") && !reason.contains("rollback"));
}

/// find -exec echo gets the routine denial, not the destructive one.
#[test]
fn allows_find_exec_echo_non_destructive_routine_gate() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.bash_cmd("find . -name \"*.tmp\" -exec echo {} \\;", &[]));
    assert!(!reason.contains("Destructive"));
    assert!(!reason.contains("rollback"));
}

fn bare_edit(file_path: &str) -> Value {
    json!({ "tool_name": "Edit", "tool_input": { "file_path": file_path } })
}

fn write_denials(gate: &Gate, denials: Value, checked: Value) {
    gate.write_state(&json!({
        "checked": checked,
        "last_active": now_ms(),
        "fact_force_denials": denials
    }));
}

fn assert_budget_passthrough(run: &Run, tool: &str) {
    assert_eq!(run.status, 0);
    let output = parse_output(&run.stdout).expect("should produce valid JSON output");
    assert!(
        output["hookSpecificOutput"].is_null(),
        "paths after the budget should pass through"
    );
    assert_eq!(
        output["tool_name"], tool,
        "pass-through should preserve input"
    );
}

/// First denials use the full four-fact block and persist the denial counter (#2142).
#[test]
fn first_denials_use_the_full_four_fact_block_and_count_toward_the_budget() {
    let gate = Gate::new();
    let reason = assert_denied(&gate.edit(&bare_edit("/src/damp-one.js"), &[]));
    assert!(
        reason.contains("present these facts"),
        "first denial should use the full block"
    );
    assert_eq!(gate.read_state()["fact_force_denials"], 1);
}

/// Past the full-block budget the denial is a condensed single line.
#[test]
fn emits_a_condensed_single_line_denial_once_the_full_block_budget_is_spent() {
    let gate = Gate::new();
    write_denials(&gate, json!(3), json!([]));
    let run = gate.edit(&bare_edit("/src/damp-two.js"), &[]);
    assert_eq!(run.status, 0);
    let reason = assert_denied(&run);
    assert!(reason.contains("[Fact-Forcing Gate]"));
    assert!(reason.contains("denial #4"));
    assert!(reason.contains("/src/damp-two.js"));
    assert!(!reason.contains("present these facts"));
    assert!(!reason.contains('\n'));
    assert!(reason.contains("ECC_GATEGUARD=off"));
    assert!(reason.contains("GATEGUARD_EXEMPT_GLOBS"));
}

/// Consecutive condensed denials carry advancing ordinals.
#[test]
fn consecutive_condensed_denials_are_textually_different() {
    let gate = Gate::new();
    write_denials(&gate, json!(5), json!([]));
    let first = assert_denied(&gate.edit(
        &json!({ "tool_name": "Write", "tool_input": { "file_path": "/src/damp-a.js", "content": "x" } }),
        &[],
    ));
    let second = assert_denied(&gate.edit(
        &json!({ "tool_name": "Write", "tool_input": { "file_path": "/lib/damp-b.js", "content": "x" } }),
        &[],
    ));
    assert!(
        first.contains("denial #6"),
        "expected ordinal 6, got: {first}"
    );
    assert!(
        second.contains("denial #7"),
        "expected ordinal 7, got: {second}"
    );
    assert!(first.contains("GATEGUARD_EXEMPT_GLOBS"));
    assert!(!first.contains("GATEGUARD_BASH_ROUTINE_DISABLED"));
    assert_ne!(first, second);
}

/// A retry of the same target passes after a condensed denial.
#[test]
fn retry_of_the_same_target_is_still_allowed_after_a_condensed_denial() {
    let gate = Gate::new();
    write_denials(&gate, json!(9), json!([]));
    let input = bare_edit("/src/damp-retry.js");
    assert_denied(&gate.edit(&input, &[]));
    let retry = gate.edit(&input, &[]);
    let output = parse_output(&retry.stdout);
    assert!(
        output.is_none_or(|o| o["hookSpecificOutput"].is_null()),
        "retry passes through"
    );
}

/// GATEGUARD_FACT_FORCE_FULL_DENIALS tunes the full-block budget.
#[test]
fn gateguard_fact_force_full_denials_tunes_the_full_block_budget() {
    let gate = Gate::new();
    let zero = assert_denied(&gate.edit(
        &bare_edit("/src/damp-zero.js"),
        &[("GATEGUARD_FACT_FORCE_FULL_DENIALS", "0")],
    ));
    assert!(zero.contains("denial #1"));
    assert!(!zero.contains("present these facts"));

    write_denials(&gate, json!(7), json!([]));
    let big = assert_denied(&gate.edit(
        &bare_edit("/src/damp-big.js"),
        &[("GATEGUARD_FACT_FORCE_FULL_DENIALS", "20")],
    ));
    assert!(
        big.contains("present these facts"),
        "budget of 20 keeps the full block at denial 8"
    );
}

/// Edit passes new paths through once GATEGUARD_FACT_FORCE_MAX_DENIALS is spent.
#[test]
fn allows_new_paths_after_the_session_wide_denial_budget() {
    let gate = Gate::new();
    write_denials(&gate, json!(3), json!([]));
    let run = gate.edit(
        &bare_edit("/src/after-budget.js"),
        &[("GATEGUARD_FACT_FORCE_MAX_DENIALS", "3")],
    );
    assert_budget_passthrough(&run, "Edit");
}

/// MultiEdit passes new paths through once GATEGUARD_FACT_FORCE_MAX_DENIALS is spent.
#[test]
fn multiedit_allows_new_paths_after_the_session_wide_denial_budget() {
    let gate = Gate::new();
    write_denials(&gate, json!(3), json!([]));
    let run = gate.edit(
        &multi_edit_input(&["/src/after-multi-budget.js"]),
        &[("GATEGUARD_FACT_FORCE_MAX_DENIALS", "3")],
    );
    assert_budget_passthrough(&run, "MultiEdit");
}

/// Write passes new paths through once GATEGUARD_FACT_FORCE_MAX_DENIALS is spent.
#[test]
fn write_allows_new_paths_after_the_session_wide_denial_budget() {
    let gate = Gate::new();
    write_denials(&gate, json!(3), json!([]));
    let run = gate.edit(
        &write_input("/src/after-write-budget.js"),
        &[("GATEGUARD_FACT_FORCE_MAX_DENIALS", "3")],
    );
    assert_budget_passthrough(&run, "Write");
}

/// The denial that reaches the budget still denies and the next path passes.
#[test]
fn denies_at_the_exact_budget_and_passes_through_on_the_next_path() {
    let gate = Gate::new();
    write_denials(&gate, json!(2), json!([]));
    let env = [("GATEGUARD_FACT_FORCE_MAX_DENIALS", "3")];
    let at_limit = gate.edit(&bare_edit("/src/at-budget.js"), &env);
    assert!(parse_output(&at_limit.stdout).is_some());
    assert_denied(&at_limit);
    let past_limit = gate.edit(&bare_edit("/src/past-budget.js"), &env);
    let output = parse_output(&past_limit.stdout).expect("valid JSON output past the limit");
    assert!(
        output["hookSpecificOutput"].is_null(),
        "the next path should pass through"
    );
}

/// A malformed GATEGUARD_FACT_FORCE_MAX_DENIALS leaves the gate uncapped.
#[test]
fn leaves_the_gate_uncapped_for_malformed_budgets() {
    for malformed in ["3.5", "3oops", "0x3", " 3 oops", "-1", ""] {
        let gate = Gate::new();
        write_denials(&gate, json!(9), json!([]));
        let run = gate.edit(
            &bare_edit("/src/malformed-budget.js"),
            &[("GATEGUARD_FACT_FORCE_MAX_DENIALS", malformed)],
        );
        assert!(
            parse_output(&run.stdout).is_some(),
            "budget {malformed:?}: valid JSON"
        );
        assert!(
            is_denied(&run),
            "budget {malformed:?} must not become a finite cap"
        );
    }
}

/// A condensed denial names GATEGUARD_FACT_FORCE_MAX_DENIALS.
#[test]
fn condensed_denial_names_the_session_wide_denial_cap() {
    let gate = Gate::new();
    write_denials(&gate, json!(5), json!([]));
    let reason = assert_denied(&gate.edit(
        &bare_edit("/src/condensed-budget.js"),
        &[("GATEGUARD_FACT_FORCE_MAX_DENIALS", "10")],
    ));
    assert!(reason.contains("GATEGUARD_FACT_FORCE_MAX_DENIALS"));
}

/// A malformed denial counter in state counts as zero.
#[test]
fn malformed_denial_counter_in_state_is_treated_as_zero() {
    let gate = Gate::new();
    write_denials(&gate, json!("garbage"), json!([]));
    let run = gate.edit(&bare_edit("/src/damp-malformed.js"), &[]);
    assert_eq!(run.status, 0);
    let reason = assert_denied(&run);
    assert!(
        reason.contains("present these facts"),
        "malformed counter resets to the full block"
    );
}

/// MultiEdit denials are condensed past the full-block budget.
#[test]
fn multiedit_denials_are_dampened_past_the_budget() {
    let gate = Gate::new();
    write_denials(&gate, json!(4), json!([]));
    let reason = assert_denied(&gate.edit(&multi_edit_input(&["/src/damp-multi.js"]), &[]));
    assert!(reason.contains("denial #5"));
    assert!(!reason.contains("present these facts"));
    assert!(reason.contains("GATEGUARD_EXEMPT_GLOBS"));
}

/// The destructive Bash gate is exempt from denial dampening.
#[test]
fn destructive_bash_gate_keeps_the_full_message_regardless_of_denial_count() {
    let gate = Gate::new();
    write_denials(&gate, json!(50), json!(["__bash_session__"]));
    let reason = assert_denied(&gate.bash_cmd("rm -rf /tmp/damp-target", &[]));
    assert!(
        reason.contains("rollback"),
        "destructive gate is exempt from dampening"
    );
}

/// git diff --cached is read-only and allowed.
#[test]
fn allows_git_diff_cached() {
    expect_allow("git diff --cached");
}

/// git diff --staged is read-only and allowed.
#[test]
fn allows_git_diff_staged() {
    expect_allow("git diff --staged");
}

/// git diff --stat is read-only and allowed.
#[test]
fn allows_git_diff_stat() {
    expect_allow("git diff --stat");
}

/// git diff --name-only --cached is read-only and allowed.
#[test]
fn allows_git_diff_name_only_cached() {
    expect_allow("git diff --name-only --cached");
}

/// git show --stat is read-only and allowed.
#[test]
fn allows_git_show_stat() {
    expect_allow("git show --stat");
}

/// git show --name-only is read-only and allowed.
#[test]
fn allows_git_show_name_only() {
    expect_allow("git show --name-only");
}

/// git show HEAD --stat is read-only and allowed.
#[test]
fn allows_git_show_head_stat() {
    expect_allow("git show HEAD --stat");
}

/// git show HEAD --name-only is read-only and allowed.
#[test]
fn allows_git_show_head_name_only() {
    expect_allow("git show HEAD --name-only");
}

/// git reset --hard stays destructive.
#[test]
fn still_denies_git_reset_hard() {
    expect_destructive_deny("git reset --hard");
}

/// git checkout -f stays destructive.
#[test]
fn still_denies_git_checkout_f() {
    expect_destructive_deny("git checkout -f main");
}

/// git clean -fd stays destructive.
#[test]
fn still_denies_git_clean_fd() {
    expect_destructive_deny("git clean -fd");
}

/// git push --force stays destructive.
#[test]
fn still_denies_git_push_force() {
    expect_destructive_deny("git push --force origin main");
}
