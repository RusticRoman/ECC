mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use ecc_hook::common::context_gate::{resolve_pct, DEFAULT_EMERGENCY_PCT, DEFAULT_GATE_PCT};
use ecc_hook::Env;
use serde_json::{json, Value};
use support::{run_hook, temp_dir};

const HOOK: &str = "user-prompt:context-gate";

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Sandbox {
        let root = temp_dir("context-gate");
        std::fs::create_dir_all(root.join("data/session-data/resume")).unwrap();
        Sandbox { root }
    }

    fn resume_dir(&self) -> PathBuf {
        self.root.join("data/session-data/resume")
    }

    fn transcript(&self, tokens: u64, model: &str) -> String {
        let file = self.root.join(format!("transcript-{tokens}-{model}.jsonl"));
        let records = [
            json!({"type": "user", "message": {"role": "user", "content": "hello"}}),
            json!({"type": "assistant", "message": {"role": "assistant", "model": model, "usage": {
                "input_tokens": 100,
                "cache_read_input_tokens": tokens - 100,
                "cache_creation_input_tokens": 0,
                "output_tokens": 50,
            }}}),
        ];
        let text: String = records.iter().map(|r| format!("{r}\n")).collect();
        std::fs::write(&file, text).unwrap();
        file.display().to_string()
    }

    fn raw(&self, input: &str, env: &[(&str, &str)]) -> String {
        let mut all = vec![("ECC_CONTEXT_GATE_MODE", "enforce")];
        all.extend_from_slice(env);
        let out = run_hook(
            HOOK,
            input.as_bytes(),
            &self.root,
            &self.root.join("home"),
            &all,
        );
        assert_eq!(out.status, 0, "{}", out.stderr);
        out.stdout
    }

    fn fire(&self, input: Value, env: &[(&str, &str)]) -> Value {
        let text = self.raw(&input.to_string(), env);
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("expected JSON, got {text:?}"))
    }

    fn input(&self, transcript: &str) -> Value {
        json!({"session_id": "test", "transcript_path": transcript, "prompt": "continue", "cwd": self.root.join("ecc-demo-proj")})
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn context(out: &Value) -> String {
    out["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .to_string()
}

fn system(out: &Value) -> String {
    out["systemMessage"].as_str().unwrap().to_string()
}

fn proposed(text: &str) -> Option<String> {
    text.lines()
        .find(|line| {
            line.starts_with(char::is_whitespace)
                && line.ends_with(".md")
                && Path::new(line.trim()).is_absolute()
        })
        .map(|line| line.trim().to_string())
}

fn marker(text: &str) -> String {
    text.lines()
        .find(|line| line.contains("<!-- ecc-handoff"))
        .unwrap()
        .trim()
        .replace("<GIT_HEAD>", &"a".repeat(40))
}

fn has_resume_path(text: &str, suffix: &str) -> bool {
    text.split_whitespace()
        .any(|word| word.contains("/resume/") && word.ends_with(suffix))
}

#[test]
fn default_and_off_modes_stay_silent_deep_in_the_band() {
    //! Without enforce mode the gate is inert even at 97% occupancy.
    let sb = Sandbox::new();
    let input = sb
        .input(&sb.transcript(970_000, "claude-fable-5"))
        .to_string();
    for mode in [None, Some("off")] {
        let mut env: Vec<(&str, &str)> = Vec::new();
        if let Some(mode) = mode {
            env.push(("ECC_CONTEXT_GATE_MODE", mode));
        }
        let out = run_hook(
            HOOK,
            input.as_bytes(),
            &sb.root,
            &sb.root.join("home"),
            &env,
        );
        assert_eq!(out.status, 0);
        assert_eq!(out.stdout, "");
    }
}

#[test]
fn below_threshold_stays_silent() {
    //! 50% of a 1M window produces no output.
    let sb = Sandbox::new();
    let input = sb.input(&sb.transcript(500_000, "claude-fable-5"));
    assert_eq!(sb.raw(&input.to_string(), &[]), "");
}

#[test]
fn ninety_percent_fires_a_session_scoped_order() {
    //! At 90% the order targets a session-scoped resume path, never RESUME.md, without EMERGENCY.
    let sb = Sandbox::new();
    let out = sb.fire(sb.input(&sb.transcript(905_000, "claude-fable-5")), &[]);
    let ctx = context(&out);
    assert_eq!(
        out["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );
    assert!(ctx.contains("CONTEXT GATE TRIPPED"));
    assert!(has_resume_path(&ctx, "-test.md"), "{ctx}");
    assert!(ctx.contains("Do NOT overwrite or modify an existing RESUME.md"));
    assert!(system(&out).contains("90%"));
    assert!(!ctx.contains("EMERGENCY"));
}

#[test]
fn ninety_seven_percent_escalates_to_emergency() {
    //! At 97% both the order and the system message say EMERGENCY.
    let sb = Sandbox::new();
    let out = sb.fire(sb.input(&sb.transcript(970_000, "claude-fable-5")), &[]);
    assert!(context(&out).contains("EMERGENCY"));
    assert!(system(&out).contains("EMERGENCY"));
}

#[test]
fn order_text_demands_a_verified_proposal_and_a_quoted_resume_command() {
    //! The order forbids asking to stop, frames the path as a proposal, and binds an owner marker.
    let sb = Sandbox::new();
    let out = sb.fire(sb.input(&sb.transcript(910_000, "claude-fable-5")), &[]);
    let text = context(&out);
    let cp = proposed(&text).unwrap();
    assert!(text.contains("Do NOT ask whether to stop"));
    assert!(text.contains(&format!("claude 'Read {cp} and continue")));
    assert!(text.contains("VERIFIED facts strictly separated from hypotheses"));
    assert!(text.contains("not by itself permission to abandon the task"));
    assert!(text.contains("does not verify content or create a durable receipt"));
    assert!(text.contains("not an atomic reservation"));
    assert!(text.contains("PROPOSED"));
    assert!(text.contains("VERIFY the checkpoint file exists and is non-empty"));
    assert!(text.contains(" session=test project=ecc-demo-proj"));
    assert!(text.contains("<!-- ecc-handoff owner="));
    assert!(text.contains("source-rev="));
}

#[test]
fn inferred_window_softens_the_order() {
    //! An unknown model at 185k infers a 200k window and downgrades the order to a strong recommendation.
    let sb = Sandbox::new();
    let out = sb.fire(
        sb.input(&sb.transcript(185_000, "claude-unknown-experimental")),
        &[],
    );
    let text = context(&out);
    assert!(text.contains("CONTEXT GATE TRIPPED"));
    assert!(!text.contains("an order, not a suggestion"));
    assert!(text.contains("INFERRED"));
    assert!(text.contains("strong recommendation"));
    assert!(has_resume_path(&text, "-test.md"));
    assert!(system(&out).contains("strongly advised"));
    assert!(!system(&out).contains("ordered"));
}

#[test]
fn malformed_or_missing_input_fails_open() {
    //! Non-JSON stdin, a missing transcript, an empty object and empty stdin all produce no output.
    let sb = Sandbox::new();
    let missing = json!({"transcript_path": sb.root.join("missing.jsonl")}).to_string();
    for raw in ["not json", missing.as_str(), "{}", ""] {
        assert_eq!(sb.raw(raw, &[]), "");
    }
}

#[test]
fn gate_pct_controls_the_trigger() {
    //! PCT=0 disables the gate and PCT=70 lowers the trigger.
    let sb = Sandbox::new();
    let at99 = sb.input(&sb.transcript(990_000, "claude-fable-5"));
    assert_eq!(
        sb.raw(&at99.to_string(), &[("ECC_CONTEXT_GATE_PCT", "0")]),
        ""
    );
    let at75 = sb.input(&sb.transcript(750_000, "claude-fable-5"));
    let out = sb.fire(at75, &[("ECC_CONTEXT_GATE_PCT", "70")]);
    assert!(context(&out).contains("CONTEXT GATE TRIPPED"));
}

#[test]
fn emergency_is_clamped_above_the_gate() {
    //! With PCT=98 the emergency tier moves to 99, so 98% keeps step 1 and only 99% escalates.
    let sb = Sandbox::new();
    let env = [("ECC_CONTEXT_GATE_PCT", "98")];
    let out98 = sb.fire(sb.input(&sb.transcript(980_000, "claude-fable-5")), &env);
    assert!(context(&out98).contains("CONTEXT GATE TRIPPED"));
    assert!(!context(&out98).contains("EMERGENCY"));
    assert!(context(&out98).contains("Do NOT start any new work stream"));
    assert!(!system(&out98).contains("EMERGENCY"));
    let out99 = sb.fire(sb.input(&sb.transcript(990_000, "claude-fable-5")), &env);
    assert!(context(&out99).contains("EMERGENCY"));
    assert!(system(&out99).contains("EMERGENCY"));
}

#[test]
fn window_override_is_honored() {
    //! ECC_CONTEXT_WINDOW_TOKENS=1000000 silences an inferred 92%, and 200000 forces 92% on a 1M model.
    let sb = Sandbox::new();
    let unknown = sb.input(&sb.transcript(185_000, "claude-unknown-experimental"));
    assert_eq!(
        sb.raw(
            &unknown.to_string(),
            &[("ECC_CONTEXT_WINDOW_TOKENS", "1000000")]
        ),
        ""
    );
    let fable = sb.input(&sb.transcript(185_000, "claude-fable-5"));
    let out = sb.fire(fable, &[("ECC_CONTEXT_WINDOW_TOKENS", "200000")]);
    assert!(system(&out).contains("92%"));
}

#[test]
fn resolve_pct_requires_a_whole_decimal_percentage() {
    //! Invalid, out-of-range and partially numeric values fall back; 0 and 85 are honored.
    let with = |value: &str| -> Env { Env::from([("X".to_string(), value.to_string())]) };
    for bad in ["abc", "150", "90abc", "0x1", "9.5", "-1"] {
        assert_eq!(
            resolve_pct(&with(bad), "X", DEFAULT_GATE_PCT),
            DEFAULT_GATE_PCT
        );
    }
    assert_eq!(
        resolve_pct(&Env::new(), "X", DEFAULT_EMERGENCY_PCT),
        DEFAULT_EMERGENCY_PCT
    );
    assert_eq!(resolve_pct(&with("85"), "X", DEFAULT_GATE_PCT), 85);
    assert_eq!(resolve_pct(&with("0"), "X", DEFAULT_GATE_PCT), 0);
}

#[test]
fn an_existing_project_resume_md_is_never_targeted() {
    //! The checkpoint lives under the handoff resume dir and the operator RESUME.md is left untouched.
    let sb = Sandbox::new();
    let project = sb.root.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let existing = project.join("RESUME.md");
    let content = "OPERATOR CONTENT \u{2014} must survive\n";
    std::fs::write(&existing, content).unwrap();
    let mut input = sb.input(&sb.transcript(950_000, "claude-fable-5"));
    input["cwd"] = json!(project);
    let ctx = context(&sb.fire(input, &[]));
    assert!(ctx.contains("/resume/"));
    assert!(!ctx.contains(&existing.display().to_string()));
    assert!(ctx.contains("preserves whatever the operator already has"));
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), content);
}

#[test]
fn repeated_fires_reuse_one_checkpoint_path() {
    //! Two fires in one session propose the same path.
    let sb = Sandbox::new();
    let input = sb.input(&sb.transcript(950_000, "claude-fable-5"));
    let first = proposed(&context(&sb.fire(input.clone(), &[]))).unwrap();
    let second = proposed(&context(&sb.fire(input, &[]))).unwrap();
    assert_eq!(first, second);
}

#[test]
fn missing_identity_declines_without_naming_a_destination() {
    //! Without any session id the gate names no checkpoint, forbids auto-writing and leaves existing handoffs intact.
    let sb = Sandbox::new();
    let seeded = sb.resume_dir().join("project-session.md");
    let original = "OWNER-A HANDOFF \u{2014} must survive\n";
    std::fs::write(&seeded, original).unwrap();
    let transcript = sb.transcript(950_000, "claude-fable-5");
    for owner in ["owner-a", "owner-b"] {
        let input = json!({"transcript_path": transcript, "cwd": sb.root.join(owner).join("project"), "prompt": "go"});
        let ctx = context(&sb.fire(input, &[]));
        assert!(!has_resume_path(&ctx, ".md"), "{ctx}");
        assert!(ctx.contains("ECC_SESSION_ID"));
        assert!(ctx.contains("Do NOT auto-write"));
    }
    assert_eq!(std::fs::read_to_string(&seeded).unwrap(), original);
}

fn owner_fire(sb: &Sandbox, extra: Value, env: &[(&str, &str)]) -> (String, Option<String>) {
    let mut input = json!({
        "cwd": sb.root.join("owner-a/project"),
        "session_id": "mysess",
        "transcript_path": sb.transcript(185_000, "claude-test"),
    });
    for (key, value) in extra.as_object().unwrap() {
        input[key] = value.clone();
    }
    let mut all = vec![("ECC_CONTEXT_WINDOW_TOKENS", "200000")];
    all.extend_from_slice(env);
    let text = context(&sb.fire(input, &all));
    let target = proposed(&text);
    (text, target)
}

fn clear_resume_dir(sb: &Sandbox) {
    for entry in std::fs::read_dir(sb.resume_dir()).unwrap() {
        let path = entry.unwrap().path();
        if std::fs::symlink_metadata(&path).unwrap().is_dir() {
            std::fs::remove_dir_all(&path).unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
        }
    }
}

#[test]
fn distinct_owners_get_distinct_proposals() {
    //! Same-named project roots and session ids that sanitize alike never share a destination.
    let sb = Sandbox::new();
    let (_, a) = owner_fire(&sb, json!({}), &[]);
    let (_, b) = owner_fire(&sb, json!({"cwd": sb.root.join("owner-b/project")}), &[]);
    assert!(a.is_some() && b.is_some());
    assert_ne!(a, b);
    clear_resume_dir(&sb);
    let (_, a) = owner_fire(&sb, json!({"session_id": "owner/a"}), &[]);
    let (_, b) = owner_fire(&sb, json!({"session_id": "owner?a"}), &[]);
    assert!(a.is_some() && b.is_some());
    assert_ne!(a, b);
}

#[test]
fn foreign_markers_are_preserved_and_disambiguated() {
    //! A file owned by another session or project is never reused; the next fire proposes the -2 sibling.
    let sb = Sandbox::new();
    let (_, taken) = owner_fire(&sb, json!({}), &[]);
    let taken = taken.unwrap();
    let foreign =
        "<!-- ecc-handoff session=othersess project=demoproj source-rev=deadbeef -->\nFOREIGN\n";
    std::fs::write(&taken, foreign).unwrap();
    let (_, again) = owner_fire(&sb, json!({}), &[]);
    assert_eq!(again.unwrap(), taken.replace(".md", "-2.md"));
    assert_eq!(std::fs::read_to_string(&taken).unwrap(), foreign);

    clear_resume_dir(&sb);
    let (text, first) = owner_fire(&sb, json!({}), &[]);
    let first = first.unwrap();
    std::fs::write(
        &first,
        format!(
            "{}\nOTHER\n",
            marker(&text).replace("project=project", "project=OTHER")
        ),
    )
    .unwrap();
    assert_ne!(owner_fire(&sb, json!({}), &[]).1.unwrap(), first);
}

#[test]
fn the_exact_owner_marker_is_reused_only_on_the_first_line() {
    //! The complete own marker as the first line is reused; the same marker later in the file is not ownership.
    let sb = Sandbox::new();
    let (text, first) = owner_fire(&sb, json!({}), &[]);
    let first = first.unwrap();
    std::fs::write(&first, format!("{}\nOWN\n", marker(&text))).unwrap();
    let (_, again) = owner_fire(&sb, json!({}), &[]);
    assert_eq!(again.as_deref(), Some(first.as_str()));
    assert_ne!(again.unwrap(), first.replace(".md", "-2.md"));

    std::fs::write(
        &first,
        format!("ordinary text {}\nUNMARKED\n", marker(&text)),
    )
    .unwrap();
    assert_ne!(owner_fire(&sb, json!({}), &[]).1.unwrap(), first);
}

#[test]
fn links_and_special_files_are_never_targeted() {
    //! Live and dangling symlinks, hard-linked owner files and FIFOs at the destination are skipped.
    let sb = Sandbox::new();
    let (text, first) = owner_fire(&sb, json!({}), &[]);
    let first = first.unwrap();
    let outside = sb.root.join("outside.md");
    let outside_bytes = format!("{}\nOUTSIDE\n", marker(&text));
    std::fs::write(&outside, &outside_bytes).unwrap();
    std::os::unix::fs::symlink(&outside, &first).unwrap();
    assert_ne!(owner_fire(&sb, json!({}), &[]).1.unwrap(), first);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), outside_bytes);

    clear_resume_dir(&sb);
    std::os::unix::fs::symlink(sb.root.join("absent.md"), &first).unwrap();
    assert_ne!(owner_fire(&sb, json!({}), &[]).1.unwrap(), first);

    clear_resume_dir(&sb);
    let owned = sb.root.join("outside-owned.md");
    std::fs::write(&owned, format!("{}\nOUTSIDE OWNER\n", marker(&text))).unwrap();
    std::fs::hard_link(&owned, &first).unwrap();
    assert_ne!(owner_fire(&sb, json!({}), &[]).1.unwrap(), first);

    clear_resume_dir(&sb);
    let status = Command::new("mkfifo").arg(&first).status().unwrap();
    assert!(status.success());
    let again = owner_fire(&sb, json!({}), &[]).1.unwrap();
    assert_ne!(again, first);
}

#[test]
fn a_linked_handoff_directory_declines_the_checkpoint() {
    //! A symlinked resume directory yields no proposal and the decline guidance.
    let sb = Sandbox::new();
    let outside = sb.root.join("outside-dir");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::remove_dir(sb.resume_dir()).unwrap();
    std::os::unix::fs::symlink(&outside, sb.resume_dir()).unwrap();
    let (text, target) = owner_fire(&sb, json!({}), &[]);
    assert_eq!(target, None);
    assert!(text.contains("Do NOT auto-write"));
}

#[test]
fn the_resume_prompt_reaches_the_shell_as_one_literal_argument() {
    //! A data home with quotes, $() and backticks survives /bin/sh as a single literal argument.
    let sb = Sandbox::new();
    let quoted = sb
        .root
        .join("data '$(__ecc_quote_probe__) `literal`")
        .display()
        .to_string();
    let (text, target) = owner_fire(&sb, json!({}), &[("ECC_AGENT_DATA_HOME", &quoted)]);
    let command = text
        .lines()
        .find(|line| line.trim().starts_with("claude "))
        .unwrap()
        .trim()
        .to_string();
    let shell = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("claude(){{ printf \"%s\" \"$1\"; }}; {command}"))
        .current_dir(&sb.root)
        .output()
        .unwrap();
    assert!(shell.status.success());
    assert_eq!(
        String::from_utf8_lossy(&shell.stdout),
        format!(
            "Read {} and continue the work described there.",
            target.unwrap()
        )
    );
}
