mod support;

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};

use ecc_hook::common::js::Json;
use ecc_hook::gateguard::target_class::{
    canonical_path_key, class_condensed_hint, class_questions, classify_target,
    classify_target_for, collapse_gate_dir, condensed_hint_for, condensed_question_phrase,
    is_collapsible_target, is_hard_linked_target_for, is_sensitive_target, is_sensitive_target_for,
    question_ids_for, question_text, questions_use_profile, COLLAPSIBLE_CLASSES, QUOTE_INSTRUCTION,
};
use ecc_hook::Env;
use serde_json::{json, Value};
use support::TempDir;

fn j(value: Value) -> Json {
    Json::parse(&value.to_string()).unwrap()
}

fn cwd(dir: &str) -> Json {
    j(json!({ "cwd": dir }))
}

fn project_env(dir: Option<&str>) -> Env {
    dir.map(|d| ("CLAUDE_PROJECT_DIR".to_string(), d.to_string()))
        .into_iter()
        .collect()
}

fn known(public: bool, data: bool) -> Json {
    j(
        json!({ "known": true, "language": "js", "touchesPublicSurface": public, "touchesData": data, "trivial": false }),
    )
}

struct Project {
    dir: TempDir,
    env: Env,
    data: Json,
}

impl Project {
    fn new() -> Project {
        let dir = TempDir::new("gateguard-collapse");
        fs::create_dir_all(dir.path().join("src/real")).unwrap();
        fs::create_dir_all(dir.path().join(".claude/hooks")).unwrap();
        let root = dir.path().display().to_string();
        Project {
            env: project_env(Some(&root)),
            data: cwd(&root),
            dir,
        }
    }

    fn at(&self, rel: &str) -> String {
        format!("{}/{rel}", self.dir.path().display())
    }

    fn mkdir(&self, rel: &str) {
        fs::create_dir_all(self.at(rel)).unwrap();
    }

    fn write(&self, rel: &str, body: &str) {
        fs::write(self.at(rel), body).unwrap();
    }

    fn link(&self, target: &str, rel: &str) {
        symlink(target, self.at(rel)).unwrap();
    }

    fn collapse(&self, rel: &str, cls: &str) -> Option<String> {
        collapse_gate_dir(&self.at(rel), &self.data, &self.env, cls)
    }

    fn sensitive(&self, path: &str) -> bool {
        is_sensitive_target_for(path, &self.data, &self.env)
    }

    fn hard_linked(&self, path: &str) -> bool {
        is_hard_linked_target_for(path, &self.data, &self.env)
    }
}

#[test]
fn classify_target_table_normalized_lowercased_first_match_wins() {
    let cases = [
        ("C:\\Repo\\Skills\\Foo\\Notes.MD", "instruction"),
        ("/repo/AGENTS.md", "instruction"),
        ("/repo/commands/plan.md", "instruction"),
        ("/repo/rules/common/x.txt", "instruction"),
        ("/repo/hooks/hooks.json", "config"),
        ("/repo/skills/x/helper.js", "code"),
        ("/repo/tests/fixtures/readme.md", "test"),
        ("/repo/pkg/foo_test.go", "test"),
        ("/repo/test_x.py", "test"),
        ("/repo/x_test.py", "test"),
        ("/repo/src/Button.spec.tsx", "test"),
        ("/repo/src/__tests__/a.js", "test"),
        ("/repo/README.md", "prose"),
        ("/repo/docs/a.rst", "prose"),
        ("/repo/.github/workflows/ci.yml", "config"),
        ("/repo/pyproject.toml", "config"),
        ("/repo/.env", "config"),
        ("/repo/src/main.go", "code"),
        ("", "code"),
    ];
    for (input, expected) in cases {
        assert_eq!(classify_target(input), expected, "{input}");
    }
}

#[test]
fn classify_target_covers_the_extended_instruction_and_config_rules() {
    let cases = [
        ("/repo/.cursor/rules/x.mdc", "instruction"),
        ("/repo/docs/x.mdc", "instruction"),
        ("/repo/.cursorrules", "instruction"),
        ("/repo/.windsurfrules", "instruction"),
        ("/repo/AGENT.md", "instruction"),
        ("/repo/.github/copilot-instructions.md", "instruction"),
        (
            "/repo/.github/instructions/py.instructions.md",
            "instruction",
        ),
        ("/repo/.github/notes.md", "prose"),
        ("/repo/docs/instructions.md", "prose"),
        ("/repo/.env", "config"),
        ("/repo/.env.local", "config"),
        ("/repo/.env.example.ts", "code"),
        ("/repo/.env.config.js", "code"),
        ("/repo/.envrc", "code"),
        ("/repo/.mcp.json", "config"),
    ];
    for (input, expected) in cases {
        assert_eq!(classify_target(input), expected, "{input}");
    }
}

#[test]
fn classify_target_for_classifies_project_relative_paths() {
    let env = project_env(Some("/work/tests/proj"));
    let data = cwd("/work/tests/proj");
    let class = |p: &str| classify_target_for(p, &data, &env);
    assert_eq!(class("/work/tests/proj/src/a.py"), "code");
    assert_eq!(class("src/a.py"), "code", "relative target");
    assert_eq!(class("/work/tests/proj/tests/a.py"), "test");
    assert_eq!(
        class("/work/tests/proj/.claude/worktrees/w1/docs/g.md"),
        "instruction",
        "unverified worktree"
    );
    assert_eq!(
        class("/work/tests/proj/.claude/worktrees/w1/skills/x/SKILL.md"),
        "instruction"
    );
    assert_eq!(
        class("/work/tests/proj/.claude/agents/a.md"),
        "instruction",
        "not a worktree"
    );
    assert_eq!(
        class("/elsewhere/tests/a.py"),
        "test",
        "outside the root: absolute path"
    );
    assert_eq!(
        class("/work/tests/project2/src/a.py"),
        "test",
        "sibling dir is outside the root"
    );
    let win_env = project_env(Some("C:\\Work\\Tests\\Proj"));
    let win_data = cwd("C:\\Work\\Tests\\Proj");
    assert_eq!(
        classify_target_for("src\\a.py", &win_data, &win_env),
        "code",
        "win32 relative"
    );
    assert_eq!(
        classify_target_for("c:/work/tests/proj/src/a.py", &win_data, &win_env),
        "code",
        "win32 case-folded"
    );
    assert_eq!(
        classify_target_for("src/a.py", &data, &Env::new()),
        "code",
        "cwd fallback root"
    );
}

#[test]
fn canonical_path_key_resolves_relative_targets_against_the_tool_cwd_and_folds_windows_keys() {
    let env = project_env(Some("/proj"));
    assert_eq!(
        canonical_path_key("src/a.py", &cwd("/proj/sub"), &env),
        "/proj/sub/src/a.py"
    );
    assert_eq!(
        canonical_path_key("./a.py", &cwd("/proj"), &env),
        "/proj/a.py"
    );
    assert_eq!(
        canonical_path_key("/abs/A.py", &cwd("/proj"), &env),
        "/abs/A.py",
        "posix keeps case"
    );
    let none = Env::new();
    assert_eq!(
        canonical_path_key("src\\A.py", &cwd("C:\\Proj"), &none),
        "c:/proj/src/a.py"
    );
    assert_eq!(
        canonical_path_key("a.py", &cwd("relative/base"), &none),
        "a.py",
        "non-absolute base: raw path"
    );
}

#[test]
fn only_code_test_prose_outside_dotfiles_and_harness_dirs_may_collapse() {
    let classes: BTreeSet<&str> = COLLAPSIBLE_CLASSES.into_iter().collect();
    assert_eq!(
        classes.into_iter().collect::<Vec<_>>(),
        vec!["code", "prose", "test"]
    );
    let env = project_env(Some("/proj"));
    let data = cwd("/proj");
    let collapsible = |p: &str, cls: &str| is_collapsible_target(p, &data, &env, cls);
    assert!(collapsible("/proj/src/a.js", "code"));
    assert!(collapsible("/proj/docs/a.md", "prose"));
    assert!(!collapsible("/proj/app.yaml", "config"), "config");
    assert!(
        !collapsible("/proj/skills/x/SKILL.md", "instruction"),
        "instruction"
    );
    assert!(!collapsible("/proj/src/.hidden.js", "code"), "dotfile");
    assert!(
        !collapsible("/proj/.github/scripts/a.js", "code"),
        "harness dir"
    );
    assert!(
        !collapsible("/proj/.husky/pre-commit.js", "code"),
        "hook dir"
    );
}

#[test]
fn a_new_file_under_any_dot_directory_never_collapses() {
    let env = project_env(Some("/proj"));
    let data = cwd("/proj");
    for rel in [
        ".devcontainer/post-create.sh",
        ".githooks/pre-commit",
        ".kiro/steering/b.md",
        ".clinerules/b.md",
        ".idea/run.xml",
        ".continue/prompts/b.prompt",
        "src/.generated/a.js",
        ".vscode/tasks.js",
    ] {
        let path = format!("/proj/{rel}");
        let cls = classify_target_for(&path, &data, &env);
        assert!(!is_collapsible_target(&path, &data, &env, cls), "{rel}");
        assert!(
            !is_collapsible_target(&path, &data, &env, "code"),
            "{rel} (as code)"
        );
    }
    assert!(
        is_collapsible_target("/proj/src/gen/a.js", &data, &env, "code"),
        "control"
    );
}

#[test]
fn windows_name_tricks_trailing_dots_spaces_streams_and_short_names() {
    let none = Env::new();
    let data = cwd("C:\\proj");
    for p in [
        "C:\\proj\\CLAUDE.md.",
        "C:\\proj\\CLAUDE.md ",
        "C:\\proj\\CLAUDE.md::$DATA",
        "C:\\proj\\CLAUDE.md:x",
        "C:\\proj\\CLAUDE.md. .::$DATA",
    ] {
        assert_eq!(classify_target_for(p, &data, &none), "instruction", "{p:?}");
    }
    assert_eq!(
        classify_target_for("C:\\proj\\.claude.\\hooks\\x.md", &data, &none),
        "instruction",
        "trailing dot on a directory"
    );
    assert_eq!(
        classify_target_for("C:\\proj\\src\\a.js", &data, &none),
        "code",
        "control"
    );
    let short_name = "C:\\proj\\CLAUDE~1\\hooks\\x.ps1";
    let cls = classify_target_for(short_name, &data, &none);
    assert!(
        !is_collapsible_target(short_name, &data, &none, cls),
        "8.3 short name"
    );
    assert!(
        is_collapsible_target("C:\\proj\\src\\x.ps1", &data, &none, "code"),
        "control"
    );
    let env = project_env(Some("/proj"));
    let posix = cwd("/proj");
    assert_eq!(
        classify_target_for("/proj/CLAUDE.md::$DATA", &posix, &env),
        "instruction",
        "posix segment with ::$"
    );
    assert_eq!(
        classify_target_for("/proj/notes.md.", &posix, &env),
        "code",
        "posix trailing dot is a real name"
    );
}

#[test]
fn the_worktree_prefix_is_stripped_only_for_a_real_worktree() {
    let p = Project::new();
    let wt = |rel: &str| p.at(&format!(".claude/worktrees/w1/{rel}"));
    p.mkdir(".claude/worktrees/w1/docs");
    assert_eq!(
        classify_target_for(&wt("docs/g.md"), &p.data, &p.env),
        "instruction",
        "no .git: stays under .claude"
    );
    assert_eq!(
        classify_target_for(&wt("src/a.py"), &p.data, &p.env),
        "code"
    );
    assert!(
        !is_collapsible_target(&wt("src/a.py"), &p.data, &p.env, "code"),
        "no .git: never collapses"
    );
    p.write(
        ".claude/worktrees/w1/.git",
        "gitdir: ../../../.git/worktrees/w1\n",
    );
    assert_eq!(
        classify_target_for(&wt("docs/g.md"), &p.data, &p.env),
        "prose",
        ".git file: worktree"
    );
    assert!(
        is_collapsible_target(&wt("src/a.py"), &p.data, &p.env, "code"),
        ".git file: collapses like the project"
    );
    assert!(
        !is_collapsible_target(&wt(".claude/hooks/x.sh"), &p.data, &p.env, "code"),
        "harness dir inside a worktree"
    );
}

#[test]
fn native_canonical_directory_keys_match_raw_aliases_and_missing_descendants() {
    let tmp = TempDir::new("gateguard-native-key");
    let native_root = tmp.path().display().to_string();
    fs::create_dir_all(tmp.path().join("src/real")).unwrap();
    fs::create_dir_all(tmp.path().join(".claude/hooks")).unwrap();
    let alias_dir = TempDir::new("gateguard-native-alias");
    let raw_root = format!("{}/root", alias_dir.path().display());
    symlink(&native_root, &raw_root).unwrap();
    let env = project_env(Some(&raw_root));
    let data = cwd(&raw_root);
    for root in [&raw_root, &native_root] {
        assert_eq!(
            collapse_gate_dir(&format!("{root}/src/real/a.js"), &data, &env, "code"),
            Some(format!("{native_root}/src/real"))
        );
        assert_eq!(
            collapse_gate_dir(
                &format!("{root}/src/missing/deeper/a.js"),
                &data,
                &env,
                "code"
            ),
            Some(format!("{native_root}/src/missing/deeper"))
        );
        assert_eq!(
            collapse_gate_dir(&format!("{root}/.claude/hooks/a.js"), &data, &env, "code"),
            None,
            "native alias cannot collapse an instruction directory"
        );
    }
}

#[test]
fn collapse_is_screened_on_the_real_directory() {
    let p = Project::new();
    assert_eq!(
        p.collapse("src/real/a.js", "code"),
        Some(p.at("src/real")),
        "plain directory"
    );
    assert_eq!(
        p.collapse("src/new/deeper/a.js", "code"),
        Some(p.at("src/new/deeper")),
        "missing parents"
    );
    assert_eq!(
        p.collapse(".claude/hooks/a.sh", "code"),
        None,
        "dot-directory"
    );
    assert_eq!(
        p.collapse("src/real/a.js", "config"),
        None,
        "non-collapsible class"
    );
    p.write("src/file", "x");
    assert_eq!(
        p.collapse("src/file/a.js", "code"),
        None,
        "parent is a file (ENOTDIR)"
    );
    p.link(&p.at(".claude/hooks"), "src/tools");
    assert_eq!(
        p.collapse("src/tools/evil.sh", "code"),
        None,
        "symlink into .claude/hooks"
    );
    assert_eq!(
        p.collapse("src/tools/sub/evil.sh", "code"),
        None,
        "missing dir under that symlink"
    );
    p.link(&p.at("src/real"), "src/alias");
    assert_eq!(
        p.collapse("src/alias/b.js", "code"),
        Some(p.at("src/real")),
        "in-project symlink keys by the real dir"
    );
    p.link(&p.at("tests"), "src/t-alias");
    p.mkdir("tests");
    assert_eq!(
        p.collapse("src/t-alias/b.js", "code"),
        None,
        "real location has another class"
    );
    let outside = TempDir::new("gateguard-outside");
    p.link(&outside.path().display().to_string(), "src/out");
    assert_eq!(
        p.collapse("src/out/b.js", "code"),
        None,
        "symlink out of the project"
    );
    p.link(&p.at("nowhere"), "src/dangling");
    assert_eq!(
        p.collapse("src/dangling/b.js", "code"),
        None,
        "dangling symlink"
    );
}

#[test]
fn a_path_of_the_other_platform_style_is_never_collapsed() {
    let env = project_env(Some("C:\\proj"));
    assert_eq!(
        collapse_gate_dir("C:\\proj\\src\\a.js", &cwd("C:\\proj"), &env, "code"),
        None
    );
}

#[test]
fn every_non_code_class_has_questions_and_a_condensed_hint_and_code_has_neither() {
    for cls in ["instruction", "test", "prose", "config"] {
        for is_write in [true, false] {
            assert!(
                class_questions(cls, is_write).is_some_and(|q| q.len() >= 2),
                "{cls} questions"
            );
            assert!(
                class_condensed_hint(cls, is_write).is_some_and(|h| h.ends_with("then retry.")),
                "{cls} hint"
            );
        }
    }
    assert!(class_questions("code", false).is_none());
    assert!(class_condensed_hint("code", false).is_none());
    assert_ne!(
        class_questions("prose", true),
        class_questions("prose", false),
        "prose Write and Edit differ"
    );
}

#[test]
fn question_ids_for_gives_stable_ids_per_class_action_and_change_profile() {
    let unknown = j(json!({ "known": false, "touchesPublicSurface": false, "touchesData": false }));
    let table: Vec<(&str, bool, Option<Json>, Vec<&str>)> = vec![
        (
            "code",
            false,
            None,
            vec![
                "importers",
                "public-api",
                "data-schema",
                "quote-instruction",
            ],
        ),
        (
            "code",
            true,
            None,
            vec![
                "callers",
                "no-duplicate",
                "data-schema",
                "quote-instruction",
            ],
        ),
        (
            "code",
            false,
            Some(unknown),
            vec![
                "importers",
                "public-api",
                "data-schema",
                "quote-instruction",
            ],
        ),
        (
            "code",
            false,
            Some(known(true, true)),
            vec![
                "importers",
                "public-api",
                "data-schema",
                "quote-instruction",
            ],
        ),
        (
            "code",
            false,
            Some(known(true, false)),
            vec!["importers", "public-api", "quote-instruction"],
        ),
        (
            "code",
            false,
            Some(known(false, true)),
            vec!["local-callers", "data-schema", "quote-instruction"],
        ),
        (
            "code",
            false,
            Some(known(false, false)),
            vec!["local-callers", "quote-instruction"],
        ),
        (
            "code",
            true,
            Some(known(false, false)),
            vec!["callers", "no-duplicate", "quote-instruction"],
        ),
        (
            "code",
            true,
            Some(known(true, true)),
            vec![
                "callers",
                "no-duplicate",
                "data-schema",
                "quote-instruction",
            ],
        ),
        (
            "instruction",
            false,
            Some(known(false, false)),
            vec![
                "loader",
                "behaviour-change",
                "no-duplicate-instruction",
                "quote-instruction",
            ],
        ),
        (
            "test",
            true,
            Some(known(false, false)),
            vec!["under-test", "existing-tests", "quote-instruction"],
        ),
        (
            "prose",
            true,
            None,
            vec![
                "supersedes",
                "linked-from",
                "why-new-file",
                "quote-instruction",
            ],
        ),
        (
            "prose",
            false,
            None,
            vec!["references", "corrects-or-adds", "quote-instruction"],
        ),
        (
            "config",
            false,
            Some(known(false, false)),
            vec![
                "config-reader",
                "config-effect",
                "no-plaintext-secrets",
                "quote-instruction",
            ],
        ),
        (
            "__proto__",
            false,
            None,
            vec![
                "importers",
                "public-api",
                "data-schema",
                "quote-instruction",
            ],
        ),
    ];
    for (cls, is_write, profile, expected) in table {
        let ids = question_ids_for(cls, is_write, profile.as_ref(), None);
        assert_eq!(ids, expected, "{cls} {is_write} {profile:?}");
        for id in ids {
            assert!(!question_text(id).is_empty(), "{id} has text");
        }
    }
    assert_eq!(question_text("constructor"), "");
    assert_eq!(question_text("missing"), "");
}

#[test]
fn class_question_texts_are_unchanged_by_the_ids() {
    let texts = |cls: &str, is_write: bool| -> Vec<&str> {
        let ids = question_ids_for(cls, is_write, None, None);
        ids[..ids.len() - 1]
            .iter()
            .map(|id| question_text(id))
            .collect()
    };
    assert_eq!(Some(texts("prose", true)), class_questions("prose", true));
    assert_eq!(
        Some(texts("config", false)),
        class_questions("config", false)
    );
    assert_eq!(question_text("quote-instruction"), QUOTE_INSTRUCTION);
}

#[test]
fn condensed_hint_for_matches_the_question_set() {
    let local = j(json!({ "known": true, "touchesPublicSurface": false, "touchesData": false }));
    assert!(condensed_hint_for("code", false, Some(&local), None)
        .contains("call sites in this file or its module"));
    assert_eq!(
        condensed_hint_for("test", false, Some(&local), None),
        class_condensed_hint("test", false).unwrap()
    );
}

#[test]
fn code_condensed_hints_name_exactly_the_questions_of_the_change_profile() {
    let ids = [
        "importers",
        "public-api",
        "local-callers",
        "callers",
        "no-duplicate",
        "data-schema",
        "quote-instruction",
    ];
    for id in ids {
        assert!(
            !condensed_question_phrase(id).is_empty(),
            "{id} has a phrase"
        );
    }
    for is_write in [false, true] {
        for (s, d) in [(true, true), (true, false), (false, true), (false, false)] {
            let profile = known(s, d);
            let hint = condensed_hint_for("code", is_write, Some(&profile), None);
            let asked = question_ids_for("code", is_write, Some(&profile), None);
            for id in ids {
                assert_eq!(
                    hint.contains(condensed_question_phrase(id)),
                    asked.contains(&id),
                    "{is_write} {s}/{d} {id}"
                );
            }
            assert!(
                hint.starts_with("briefly state ") && hint.ends_with(", then retry."),
                "{hint}"
            );
        }
    }
}

#[test]
fn a_class_that_skips_profiling_asks_the_same_questions_under_every_profile() {
    let mut profiles: Vec<Option<Json>> = vec![None, Some(j(json!({ "known": false })))];
    for s in [true, false] {
        for d in [true, false] {
            profiles.push(Some(known(s, d)));
        }
    }
    for cls in [
        "code",
        "test",
        "prose",
        "instruction",
        "config",
        "unknown-class",
    ] {
        for is_write in [false, true] {
            if questions_use_profile(cls) {
                continue;
            }
            let asked: BTreeSet<Vec<&str>> = profiles
                .iter()
                .map(|p| question_ids_for(cls, is_write, p.as_ref(), None))
                .collect();
            let hints: BTreeSet<String> = profiles
                .iter()
                .map(|p| condensed_hint_for(cls, is_write, p.as_ref(), None))
                .collect();
            assert_eq!(
                asked.len(),
                1,
                "{cls} {is_write} questions vary with the profile"
            );
            assert_eq!(
                hints.len(),
                1,
                "{cls} {is_write} hints vary with the profile"
            );
        }
    }
    assert!(questions_use_profile("code"));
    for cls in ["test", "prose", "instruction", "config"] {
        assert!(!questions_use_profile(cls), "{cls}");
    }
}

#[test]
fn code_condensed_hints_read_as_one_sentence() {
    assert_eq!(
        condensed_hint_for("code", false, Some(&known(false, false)), None),
        "briefly state the call sites in this file or its module that rely on the change and the user's verbatim instruction, then retry."
    );
    assert_eq!(
        condensed_hint_for("code", false, Some(&known(true, true)), None),
        "briefly state the files that import this file, the public functions/classes affected, the data schemas it reads or writes, and the user's verbatim instruction, then retry."
    );
    assert_eq!(
        condensed_hint_for("code", true, Some(&known(true, false)), None),
        "briefly state the file(s) and line(s) that will call it, that no existing file serves the same purpose, and the user's verbatim instruction, then retry."
    );
}

#[test]
fn code_condensed_hints_keep_the_data_and_duplicate_checks_when_the_profile_asks_for_them() {
    let py = |public: bool, data: bool| {
        j(
            json!({ "known": true, "language": "py", "touchesPublicSurface": public, "touchesData": data, "trivial": false }),
        )
    };
    assert!(
        condensed_hint_for("code", false, Some(&py(false, true)), None)
            .contains(condensed_question_phrase("data-schema"))
    );
    assert!(
        condensed_hint_for("code", false, Some(&py(true, false)), None)
            .contains(condensed_question_phrase("importers"))
    );
    for profile in [py(false, false), py(true, true)] {
        let hint = condensed_hint_for("code", true, Some(&profile), None);
        assert!(
            hint.contains(condensed_question_phrase("no-duplicate")),
            "Write asks for duplicates"
        );
        assert!(
            hint.contains(condensed_question_phrase("callers")),
            "Write asks for callers"
        );
    }
}

fn unknown_profiles() -> Vec<Option<Json>> {
    vec![
        None,
        Some(j(
            json!({ "known": false, "touchesPublicSurface": false, "touchesData": false }),
        )),
        Some(j(json!("x"))),
    ]
}

#[test]
fn code_condensed_edit_hint_for_an_unknown_profile_is_unchanged() {
    let legacy = "briefly state importers/callers, affected API, data schemas if any, and the user's verbatim instruction, then retry.";
    for profile in unknown_profiles() {
        assert_eq!(
            condensed_hint_for("code", false, profile.as_ref(), None),
            legacy
        );
        assert_eq!(
            condensed_hint_for("__proto__", false, profile.as_ref(), None),
            legacy
        );
    }
}

#[test]
fn code_condensed_write_hint_for_an_unknown_profile_asks_every_creation_question() {
    for profile in unknown_profiles() {
        assert_eq!(
            condensed_hint_for("code", true, profile.as_ref(), None),
            "briefly state the file(s) and line(s) that will call it, that no existing file serves the same purpose, the data schemas it reads or writes, and the user's verbatim instruction, then retry."
        );
    }
    assert_eq!(condensed_question_phrase("constructor"), "");
    assert_eq!(condensed_question_phrase("loader"), "");
}

#[test]
fn external_contract_joins_data_schema_only_when_opted_in() {
    let on = j(json!({ "externalContract": true }));
    let table: Vec<(&str, bool, Option<Json>, Vec<&str>)> = vec![
        (
            "code",
            false,
            None,
            vec![
                "importers",
                "public-api",
                "data-schema",
                "external-contract",
                "quote-instruction",
            ],
        ),
        (
            "code",
            true,
            None,
            vec![
                "callers",
                "no-duplicate",
                "data-schema",
                "external-contract",
                "quote-instruction",
            ],
        ),
        (
            "code",
            false,
            Some(known(false, true)),
            vec![
                "local-callers",
                "data-schema",
                "external-contract",
                "quote-instruction",
            ],
        ),
        (
            "code",
            false,
            Some(known(true, false)),
            vec!["importers", "public-api", "quote-instruction"],
        ),
        (
            "config",
            false,
            Some(known(false, true)),
            vec![
                "config-reader",
                "config-effect",
                "no-plaintext-secrets",
                "quote-instruction",
            ],
        ),
    ];
    for (cls, is_write, profile, expected) in table {
        assert_eq!(
            question_ids_for(cls, is_write, profile.as_ref(), Some(&on)),
            expected,
            "{cls} {is_write} {profile:?}"
        );
    }
    let offs = [
        None,
        Some(j(json!({}))),
        Some(j(json!({ "externalContract": false }))),
        Some(j(json!({ "externalContract": "yes" }))),
    ];
    for off in offs {
        assert!(
            !question_ids_for("code", false, None, off.as_ref()).contains(&"external-contract"),
            "{off:?}"
        );
    }
    assert_eq!(
        condensed_hint_for("code", false, None, Some(&on)),
        "briefly state importers/callers, affected API, data schemas if any, what outside the repository fixes the format or semantics, and the user's verbatim instruction, then retry."
    );
    let phrase = condensed_question_phrase("external-contract");
    assert!(condensed_hint_for("code", true, Some(&known(true, true)), Some(&on)).contains(phrase));
    assert!(!condensed_hint_for("code", true, Some(&known(true, true)), None).contains(phrase));
}

#[test]
fn is_sensitive_target_matches_every_listed_basename_segment_and_prefix_rule() {
    let sensitive = [
        ".env",
        ".env.local",
        ".env.production.local",
        "config/.env",
        "config/.env.test",
        "certs/server.pem",
        "certs/server.key",
        "certs/client.p12",
        "certs/client.pfx",
        "home/id_rsa",
        "home/id_rsa.pub",
        "id_ed25519",
        "home/id_ed25519.pub",
        "keys/id_ecdsa",
        "keys/id_ecdsa.pub",
        "keys/id_dsa",
        ".netrc",
        "home/.pgpass",
        "credentials",
        "config/credentials.json",
        "aws/credentials",
        "config/secrets.yaml",
        "secrets.json",
        "src/auth/login.py",
        "src/authn/x.ts",
        "src/authz/policy.go",
        "lib/security/x.js",
        "src/secrets/vault.py",
        "src/payment/charge.py",
        "src/payments/x.py",
        "app/billing/invoice.rb",
        "db/migrations/0001_init.sql",
        "auth/readme.md",
        "src/auth",
        ".github/workflows/ci.yml",
        ".github/workflows/sub/x.yaml",
        "./.github/workflows/ci.yml",
        ".claude/worktrees/fake/.github/workflows/ci.yml",
        "/elsewhere/repo/.github/workflows/ci.yml",
        "SRC/Auth/Login.py",
        ".ENV",
        "Certs/Server.PEM",
        "src\\billing\\x.py",
    ];
    for p in sensitive {
        assert!(is_sensitive_target(p), "{p}");
    }
}

#[test]
fn is_sensitive_target_is_segment_exact_and_basename_exact() {
    let ordinary = [
        "src/author.py",
        "docs/authoring.md",
        "lib/paymentutils.py",
        "src/authentication/x.py",
        "src/securityutils/x.py",
        "src/billingreport.py",
        "src/migration.py",
        "src/environment.py",
        "envoy.yaml",
        "src/keyboard.py",
        "src/key.py",
        "src/secretsmanager.py",
        "src/my_credentials.py",
        "docs/workflows/ci.md",
        "github/workflows/ci.yml",
        ".github/ci.yml",
        "src/app.js",
        "README.md",
        "src/.envrc",
        "src/netrc.py",
        ".netrc.bak",
        "src/pgpass_reader.py",
    ];
    for p in ordinary {
        assert!(!is_sensitive_target(p), "{p}");
    }
}

#[test]
fn is_sensitive_target_fails_safe_on_an_empty_path() {
    assert!(is_sensitive_target(""));
}

#[test]
fn is_sensitive_target_for_uses_the_project_relative_class_path() {
    let tmp = TempDir::new("gateguard-sensitive");
    let proj = format!("{}/security/proj", tmp.path().display());
    fs::create_dir_all(&proj).unwrap();
    let env = project_env(Some(&proj));
    let data = cwd(&proj);
    let sensitive = |p: &str| is_sensitive_target_for(p, &data, &env);
    assert!(
        !sensitive(&format!("{proj}/src/app.py")),
        "ancestor segment ignored"
    );
    assert!(sensitive(&format!("{proj}/src/auth/app.py")));
    assert!(sensitive("src/billing/x.py"), "relative to cwd");
    assert!(sensitive(&format!("{proj}/.github/workflows/ci.yml")));
    fs::create_dir_all(format!("{proj}/.claude/worktrees/w1")).unwrap();
    fs::write(format!("{proj}/.claude/worktrees/w1/.git"), "gitdir: x\n").unwrap();
    assert!(sensitive(&format!(
        "{proj}/.claude/worktrees/w1/.github/workflows/ci.yml"
    )));
    assert!(!sensitive(&format!(
        "{proj}/.claude/worktrees/w1/src/app.py"
    )));
    assert!(sensitive(&format!("{proj}/.env.")));
}

#[test]
fn is_sensitive_target_for_also_judges_the_real_symlink_resolved_path() {
    let p = Project::new();
    let outside = TempDir::new("gateguard-outside");
    let outside_root = outside.path().display().to_string();
    p.mkdir("src/auth");
    p.write("src/auth/login.py", "x");
    p.link(&p.at("src/auth"), "src/tools");
    assert!(
        p.sensitive(&p.at("src/tools/login.py")),
        "existing file through a dir symlink"
    );
    assert!(
        p.sensitive(&p.at("src/tools/new_handler.py")),
        "new file through a dir symlink"
    );
    assert!(
        p.sensitive(&p.at("src/tools/deeper/x.py")),
        "missing dir under the symlink"
    );
    assert!(p.sensitive("src/tools/login.py"), "relative spelling");
    p.link(&p.at("src/real"), "src/alias");
    assert!(
        !p.sensitive(&p.at("src/alias/a.py")),
        "alias of an ordinary dir"
    );
    assert!(!p.sensitive(&p.at("src/real/a.py")), "direct ordinary path");
    fs::create_dir_all(format!("{outside_root}/secrets")).unwrap();
    p.link(&format!("{outside_root}/secrets"), "src/ext");
    assert!(
        p.sensitive(&p.at("src/ext/a.py")),
        "real location outside the project is judged too"
    );
    p.link(&outside_root, "src/ext-plain");
    assert!(
        !p.sensitive(&p.at("src/ext-plain/a.py")),
        "ordinary location outside the project"
    );
    p.link(&p.at("nowhere"), "src/dangling");
    assert!(
        p.sensitive(&p.at("src/dangling/a.py")),
        "dangling symlink fails closed"
    );
    p.write("src/plainfile", "x");
    assert!(
        p.sensitive(&p.at("src/plainfile/a.py")),
        "ENOTDIR fails closed"
    );
    p.link(&p.at("src/auth/login.py"), "src/real/login_link.py");
    assert!(
        p.sensitive(&p.at("src/real/login_link.py")),
        "file symlink into auth/"
    );
}

#[test]
fn collapse_gate_dir_never_keys_a_gate_for_a_sensitive_real_location() {
    let p = Project::new();
    p.mkdir("src/payments");
    p.link(&p.at("src/payments"), "src/tools");
    assert_eq!(p.collapse("src/tools/a.py", "code"), None);
}

#[test]
fn settings_files_stay_sensitive_when_dot_claude_is_the_project_root() {
    let tmp = TempDir::new("gateguard-settings-root");
    let dot_claude = format!("{}/.claude", tmp.path().display());
    fs::create_dir_all(&dot_claude).unwrap();
    fs::write(format!("{dot_claude}/settings.json"), "{}").unwrap();
    let env = project_env(Some(&dot_claude));
    let data = cwd(&dot_claude);
    assert!(is_sensitive_target_for(
        &format!("{dot_claude}/settings.json"),
        &data,
        &env
    ));
    assert!(is_sensitive_target_for("settings.local.json", &data, &env));
}

#[test]
fn every_dot_claude_settings_json_variant_counts_as_restricted() {
    let p = Project::new();
    for name in [
        "settings.json",
        "settings.local.json",
        "settings-dev.json",
        "settings.ci.json",
    ] {
        assert!(p.sensitive(&p.at(&format!(".claude/{name}"))), "{name}");
    }
    assert!(!p.sensitive(&p.at(".claude/notes.json")));
}

#[test]
fn a_symlink_alias_to_dot_claude_settings_json_is_sensitive_through_the_real_path() {
    let p = Project::new();
    p.write(".claude/settings.json", "{}");
    p.mkdir("src");
    p.link(&p.at(".claude/settings.json"), "src/settings-alias.json");
    assert!(p.sensitive(&p.at("src/settings-alias.json")));
}

#[test]
fn is_sensitive_target_for_fails_safe_on_bad_input() {
    assert!(is_sensitive_target_for("", &Json::Null, &Env::new()));
}

#[test]
fn is_hard_linked_target_for_is_true_for_a_file_with_more_than_one_link() {
    let p = Project::new();
    p.mkdir("src/lib");
    p.write("src/lib/report.py", "x");
    p.write("src/lib/single.py", "x");
    fs::hard_link(p.at("src/lib/report.py"), p.at("src/report_alias.py")).unwrap();
    assert!(p.hard_linked(&p.at("src/lib/report.py")), "original name");
    assert!(
        p.hard_linked("src/report_alias.py"),
        "second name, relative spelling"
    );
    assert!(!p.hard_linked(&p.at("src/lib/single.py")), "single link");
    assert!(
        !p.hard_linked(&p.at("src/lib/new_file.py")),
        "a missing new file"
    );
    assert!(!p.hard_linked(&p.at("src/lib")), "a directory");
    p.write("src/plainfile", "x");
    assert!(
        !p.hard_linked(&p.at("src/plainfile/a.py")),
        "ENOTDIR is a missing file"
    );
    p.link(&p.at("src/lib/report.py"), "src/report_symlink.py");
    assert!(
        p.hard_linked(&p.at("src/report_symlink.py")),
        "symlink to a hard-linked file"
    );
    p.link(&p.at("src/lib/single.py"), "src/single_symlink.py");
    assert!(
        !p.hard_linked(&p.at("src/single_symlink.py")),
        "symlink to a single-link file"
    );
}

#[test]
fn is_hard_linked_target_for_fails_closed_on_stat_errors_other_than_a_missing_file() {
    let p = Project::new();
    p.mkdir("locked");
    p.write("locked/a.py", "x");
    fs::set_permissions(p.at("locked"), fs::Permissions::from_mode(0o000)).unwrap();
    let denied = fs::symlink_metadata(p.at("locked/a.py")).is_err();
    let verdict = p.hard_linked(&p.at("locked/a.py"));
    fs::set_permissions(p.at("locked"), fs::Permissions::from_mode(0o755)).unwrap();
    if denied {
        assert!(verdict, "EACCES");
    }
    assert!(
        is_hard_linked_target_for(&p.at("src/a.py"), &cwd("relative/dir"), &p.env),
        "unresolvable target"
    );
}
