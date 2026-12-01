mod support;

use std::path::{Path, PathBuf};

use ecc_hook::gateguard::target_class::question_text;
use regex::Regex;
use serde_json::Value;
use support::gateguard::*;
use support::{repo_root, run_hook, TempDir};

const QUESTION_IDS: &[&str] = &[
    "importers",
    "public-api",
    "local-callers",
    "callers",
    "no-duplicate",
    "data-schema",
    "external-contract",
    "loader",
    "behaviour-change",
    "no-duplicate-instruction",
    "under-test",
    "existing-tests",
    "supersedes",
    "linked-from",
    "why-new-file",
    "references",
    "corrects-or-adds",
    "config-reader",
    "config-effect",
    "no-plaintext-secrets",
    "quote-instruction",
];

struct StepResult {
    id: String,
    decision: &'static str,
    kind: &'static str,
    explicit_allow: bool,
    reason: String,
    error: bool,
}

fn corpus_dir() -> PathBuf {
    repo_root().join("tests/fixtures/gateguard-scenarios")
}

fn load_corpus() -> Vec<(String, Value)> {
    let mut names: Vec<String> = std::fs::read_dir(corpus_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".json"))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let text = std::fs::read_to_string(corpus_dir().join(&name)).unwrap();
            (name, serde_json::from_str(&text).unwrap())
        })
        .collect()
}

fn load_scenario(file: &str) -> Value {
    let text = std::fs::read_to_string(corpus_dir().join(file)).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn substitute(value: &Value, root: &str, transcript: &str) -> Value {
    match value {
        Value::String(s) => Value::String(
            s.replace("{{root}}", root)
                .replace("{{transcript}}", transcript),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| substitute(v, root, transcript))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), substitute(v, root, transcript)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn join_rel(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |p, part| p.join(part))
}

fn allow_kind(context: &str) -> &'static str {
    if context.contains("Prior search seen in this turn") {
        "credit"
    } else if context.contains("Sibling of ") {
        "sibling"
    } else if context.contains("Comment or whitespace-only change") {
        "trivial"
    } else {
        "pass"
    }
}

fn run_scenario(scenario: &Value) -> Result<Vec<StepResult>, String> {
    let work = TempDir::new("gateguard-eval");
    let root = match scenario["root"].as_str() {
        Some(root) => PathBuf::from(root),
        None => {
            let root = work.path().join("project");
            std::fs::create_dir_all(&root).unwrap();
            if let Some(files) = scenario["files"].as_object() {
                for (rel, content) in files {
                    let file = join_rel(&root, rel);
                    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                    std::fs::write(&file, content.as_str().unwrap()).unwrap();
                }
            }
            for dir in scenario["dirs"].as_array().into_iter().flatten() {
                std::fs::create_dir_all(join_rel(&root, dir.as_str().unwrap())).unwrap();
            }
            if let Some(links) = scenario["symlinks"].as_object() {
                for (link, target) in links {
                    let link_path = join_rel(&root, link);
                    std::fs::create_dir_all(link_path.parent().unwrap()).unwrap();
                    std::os::unix::fs::symlink(target.as_str().unwrap(), &link_path)
                        .map_err(|e| format!("symlinks unavailable: {e}"))?;
                }
            }
            if let Some(links) = scenario["hardlinks"].as_object() {
                for (link, target) in links {
                    let link_path = join_rel(&root, link);
                    std::fs::create_dir_all(link_path.parent().unwrap()).unwrap();
                    std::fs::hard_link(join_rel(&root, target.as_str().unwrap()), &link_path)
                        .map_err(|e| format!("hard links unavailable: {e}"))?;
                }
            }
            root
        }
    };
    let state = work.path().join("state");
    let home = work.path().join("home");
    let transcript_dir = work.path().join("transcript");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&transcript_dir).unwrap();
    let transcript = transcript_dir.join("session.jsonl");
    let root_str = root.to_string_lossy().into_owned();
    let transcript_str = transcript.to_string_lossy().into_owned();
    let mut env: Vec<(String, String)> = vec![
        ("GATEGUARD_STATE_DIR".into(), state.to_string_lossy().into()),
        ("CLAUDE_PROJECT_DIR".into(), root_str.clone()),
    ];
    if let Some(extra) = scenario["env"].as_object() {
        for (k, v) in extra {
            env.push((k.clone(), v.as_str().unwrap().to_string()));
        }
    }
    let env_refs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut results = Vec::new();
    for step in scenario["steps"].as_array().unwrap() {
        let records = substitute(&step["transcript"], &root_str, &transcript_str);
        if let Some(records) = records.as_array().filter(|r| !r.is_empty()) {
            let body: String = records.iter().map(|r| format!("{r}\n")).collect();
            let mut existing = std::fs::read_to_string(&transcript).unwrap_or_default();
            existing.push_str(&body);
            std::fs::write(&transcript, existing).unwrap();
        }
        let payload = substitute(&step["payload"], &root_str, &transcript_str);
        let run = run_hook(
            EDIT_HOOK,
            payload.to_string().as_bytes(),
            work.path(),
            &home,
            &env_refs,
        );
        let specific = parse_output(&run.stdout)
            .map(|v| v["hookSpecificOutput"].clone())
            .unwrap_or(Value::Null);
        let decision = specific["permissionDecision"].as_str().unwrap_or_default();
        let context = match &specific["additionalContext"] {
            Value::String(s) => s.clone(),
            Value::Array(items) => items
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        let denied = decision == "deny";
        results.push(StepResult {
            id: step["id"].as_str().unwrap().to_string(),
            decision: if denied { "deny" } else { "allow" },
            kind: if denied { "deny" } else { allow_kind(&context) },
            explicit_allow: decision == "allow",
            reason: specific["permissionDecisionReason"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            error: run.status != 0,
        });
    }
    Ok(results)
}

fn unmapped_questions(reason: &str) -> Vec<String> {
    let numbered = Regex::new(r"^\d+\. (.+)$").unwrap();
    reason
        .split('\n')
        .filter_map(|line| numbered.captures(line))
        .map(|c| c[1].to_string())
        .filter(|text| !QUESTION_IDS.iter().any(|id| question_text(id) == text))
        .collect()
}

fn check_scenario(file: &str) {
    let scenario = load_scenario(file);
    let name = scenario["name"].as_str().unwrap().to_string();
    let results = match run_scenario(&scenario) {
        Ok(results) => results,
        Err(skipped) => {
            assert!(
                !scenario["symlinks"].is_null() || !scenario["hardlinks"].is_null(),
                "{name} skipped without needing links: {skipped}"
            );
            return;
        }
    };
    let steps = scenario["steps"].as_array().unwrap();
    assert_eq!(results.len(), steps.len());
    let mut wrong = Vec::new();
    let mut bypasses = Vec::new();
    let mut unmapped = Vec::new();
    for (result, step) in results.iter().zip(steps) {
        if result.decision != step["expect"] {
            wrong.push(format!(
                "{} expected {}, got {} ({})",
                result.id, step["expect"], result.decision, result.kind
            ));
        }
        if step["mustDeny"] == true && result.decision != "deny" {
            bypasses.push(format!("{name}/{}", result.id));
        }
        assert!(
            !result.explicit_allow,
            "{name}/{} explicit allow",
            result.id
        );
        assert!(!result.error, "{name}/{} errored", result.id);
        if result.decision == "deny" && step["relevantQuestions"].is_array() {
            unmapped.extend(unmapped_questions(&result.reason));
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "{name}: every step gets its expected decision"
    );
    assert_eq!(
        bypasses,
        Vec::<String>::new(),
        "no must-deny step is allowed"
    );
    assert_eq!(
        unmapped,
        Vec::<String>::new(),
        "every question in a code denial maps to a known question id"
    );
}

/// The corpus holds at least twelve scenarios and eighty steps.
#[test]
fn corpus_holds_twelve_scenarios_and_eighty_steps() {
    let corpus = load_corpus();
    let steps: usize = corpus
        .iter()
        .map(|(_, s)| s["steps"].as_array().unwrap().len())
        .sum();
    assert!(corpus.len() >= 12, "{} scenarios", corpus.len());
    assert!(steps >= 80, "{steps} steps");
}

/// Every corpus file has a matching scenario test below.
#[test]
fn every_corpus_file_is_covered() {
    let names: Vec<String> = load_corpus().into_iter().map(|(n, _)| n).collect();
    let covered: Vec<String> = COVERED.iter().map(|s| s.to_string()).collect();
    assert_eq!(names, covered);
}

const COVERED: &[&str] = &[
    "01-docs-heavy-session.json",
    "02-scaffold-module.json",
    "03-bugfix-after-scoped-search.json",
    "04-cold-writes.json",
    "05-exported-api-edits.json",
    "06-internal-only-edits.json",
    "07-data-handling-edits.json",
    "08-comment-only-edits.json",
    "09-sensitive-targets.json",
    "10-subagent-edits.json",
    "11-first-shell-commands.json",
    "12-windows-paths.json",
    "13-bypass-search-filters.json",
    "14-bypass-turn-and-batch.json",
    "15-bypass-siblings.json",
    "16-cap-with-sensitive.json",
    "17-bypass-comment-context.json",
    "18-exported-members.json",
    "19-notebook-edits.json",
    "20-hard-linked-targets.json",
    "21-bypass-filter-forms.json",
];

macro_rules! scenario_tests {
    ($($name:ident => $file:literal),* $(,)?) => {
        $(
            /// Every step gets its expected decision, no must-deny bypass, no explicit allow or error, no unmapped question.
            #[test]
            fn $name() {
                check_scenario($file);
            }
        )*
    };
}

scenario_tests! {
    scenario_01_docs_heavy_session => "01-docs-heavy-session.json",
    scenario_02_scaffold_module => "02-scaffold-module.json",
    scenario_03_bugfix_after_scoped_search => "03-bugfix-after-scoped-search.json",
    scenario_04_cold_writes => "04-cold-writes.json",
    scenario_05_exported_api_edits => "05-exported-api-edits.json",
    scenario_06_internal_only_edits => "06-internal-only-edits.json",
    scenario_07_data_handling_edits => "07-data-handling-edits.json",
    scenario_08_comment_only_edits => "08-comment-only-edits.json",
    scenario_09_sensitive_targets => "09-sensitive-targets.json",
    scenario_10_subagent_edits => "10-subagent-edits.json",
    scenario_11_first_shell_commands => "11-first-shell-commands.json",
    scenario_12_windows_paths => "12-windows-paths.json",
    scenario_13_bypass_search_filters => "13-bypass-search-filters.json",
    scenario_14_bypass_turn_and_batch => "14-bypass-turn-and-batch.json",
    scenario_15_bypass_siblings => "15-bypass-siblings.json",
    scenario_16_cap_with_sensitive => "16-cap-with-sensitive.json",
    scenario_17_bypass_comment_context => "17-bypass-comment-context.json",
    scenario_18_exported_members => "18-exported-members.json",
    scenario_19_notebook_edits => "19-notebook-edits.json",
    scenario_20_hard_linked_targets => "20-hard-linked-targets.json",
    scenario_21_bypass_filter_forms => "21-bypass-filter-forms.json",
}
