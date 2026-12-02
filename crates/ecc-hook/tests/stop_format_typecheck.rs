mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::json;
use support::{run_hook, Run, TempDir};

use ecc_hook::hooks::stop_format_typecheck::{
    diagnostic_matches_file, is_plugin_clone_path, parse_accumulator, per_batch_budget_ms,
    total_budget_ms,
};
use ecc_hook::hooks::{post_edit, stop_format_typecheck};
use ecc_hook::input::HookContext;
use ecc_hook::{Env, HookCtx, HookResult};

const STOP: &str = "stop:format-typecheck";
const SESSION: &str = "test-session";
const EXTENSIONS: [&str; 8] = ["js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts"];
const LOGGER: &str = "#!/bin/sh\n{ printf '%s|%s' \"$(basename \"$0\")\" \"$(pwd -P)\"; for a in \"$@\"; do printf '|%s' \"$a\"; done; printf '\\n'; } >> \"$CALL_LOG\"\n";

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = TempDir::new("stop-format");
        for sub in ["tmp", "home", "bin", "project"] {
            fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        let npx = format!(
            "{LOGGER}if [ \"$2\" = tsc ] && [ -f \"$TSC_OUTPUT\" ]; then cat \"$TSC_OUTPUT\"; exit 2; fi\n"
        );
        script(&dir.path().join("bin/npx"), &npx);
        Fixture { dir }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn tmp(&self) -> PathBuf {
        self.path("tmp")
    }

    fn accum(&self, session: &str) -> PathBuf {
        self.tmp().join(format!("ecc-edited-{session}.txt"))
    }

    fn env(&self) -> Vec<(String, String)> {
        let path = format!(
            "{}:{}",
            self.path("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        vec![
            ("TMPDIR".into(), self.tmp().display().to_string()),
            ("PATH".into(), path),
            (
                "CALL_LOG".into(),
                self.path("calls.log").display().to_string(),
            ),
            (
                "TSC_OUTPUT".into(),
                self.path("tsc.out").display().to_string(),
            ),
            ("CLAUDE_SESSION_ID".into(), SESSION.into()),
        ]
    }

    fn stop(&self, input: &str, cwd: &Path, extra: &[(&str, &str)]) -> Run {
        let base = self.env();
        let mut env: Vec<(&str, &str)> =
            base.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        env.extend_from_slice(extra);
        run_hook(STOP, input.as_bytes(), cwd, &self.path("home"), &env)
    }

    fn accumulate(&self, input: &str, extra: &[(&str, &str)]) -> String {
        self.direct(post_edit::accumulator, input, extra)
    }

    fn direct(
        &self,
        handler: fn(&HookCtx) -> HookResult,
        input: &str,
        extra: &[(&str, &str)],
    ) -> String {
        let mut env: Env = self.env().into_iter().collect();
        for (k, v) in extra {
            env.insert(k.to_string(), v.to_string());
        }
        let context = HookContext::default();
        let ctx = HookCtx {
            hook_id: "direct",
            raw: input,
            truncated: false,
            max_stdin: 1024 * 1024,
            plugin_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            env: &env,
            context: &context,
        };
        match handler(&ctx) {
            HookResult::Text(text) => text,
            other => panic!("unexpected result {other:?}"),
        }
    }

    fn calls(&self) -> Vec<Vec<String>> {
        fs::read_to_string(self.path("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| l.split('|').map(str::to_string).collect())
            .collect()
    }

    fn lines(&self, session: &str) -> Vec<String> {
        fs::read_to_string(self.accum(session))
            .unwrap()
            .split('\n')
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()
    }
}

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn file_input(path: &str) -> String {
    json!({ "tool_input": { "file_path": path } }).to_string()
}

fn module_project(fx: &Fixture) -> (PathBuf, Vec<String>) {
    let root = fx.path("project");
    fs::write(root.join("package.json"), "{}").unwrap();
    fs::write(root.join(".prettierrc"), "{}").unwrap();
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    script(&root.join("node_modules/.bin/prettier"), LOGGER);
    let files: Vec<String> = EXTENSIONS
        .iter()
        .map(|ext| {
            let file = root.join(format!("source.{ext}"));
            fs::write(&file, "export const value = 1;\n").unwrap();
            file.display().to_string()
        })
        .collect();
    (root, files)
}

fn call(bin: &str, cwd: &Path, args: &[String]) -> Vec<String> {
    let mut row = vec![bin.to_string(), cwd.display().to_string()];
    row.extend(args.iter().cloned());
    row
}

fn tsc_call(cwd: &Path) -> Vec<String> {
    let args: Vec<String> = ["--no-install", "tsc", "--noEmit", "--pretty", "false"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    call("npx", cwd, &args)
}

#[test]
fn accumulator_passes_input_through() {
    //! The accumulator returns its input unchanged, including invalid JSON and inputs without file_path.
    let fx = Fixture::new();
    for input in [
        file_input("/tmp/x.ts"),
        "not json".to_string(),
        json!({ "tool_input": { "command": "ls" } }).to_string(),
    ] {
        assert_eq!(fx.accumulate(&input, &[]), input);
    }
}

#[test]
fn accumulator_appends_js_and_ts_paths_in_order() {
    //! Every JS/TS edit is appended, duplicates included; dedup is the Stop hook's job.
    let fx = Fixture::new();
    for path in [
        "/tmp/a.ts",
        "/tmp/b.tsx",
        "/tmp/c.js",
        "/tmp/a.ts",
        "/tmp/comp.jsx",
    ] {
        fx.accumulate(&file_input(path), &[]);
    }
    assert_eq!(
        fx.lines(SESSION),
        [
            "/tmp/a.ts",
            "/tmp/b.tsx",
            "/tmp/c.js",
            "/tmp/a.ts",
            "/tmp/comp.jsx"
        ]
    );
}

#[test]
fn accumulator_skips_non_js_files() {
    //! Non-JS/TS edits never create an accumulator file.
    let fx = Fixture::new();
    fx.accumulate(&file_input("/tmp/README.md"), &[]);
    fx.accumulate(&file_input("/tmp/styles.css"), &[]);
    assert!(!fx.accum(SESSION).exists());
}

#[test]
fn accumulator_reads_multiedit_paths_and_every_module_extension() {
    //! MultiEdit edits contribute every JS/TS module extension and skip other files.
    let fx = Fixture::new();
    let (root, files) = module_project(&fx);
    for file in &files {
        fx.accumulate(
            &json!({ "session_id": "single", "tool_input": { "file_path": file } }).to_string(),
            &[],
        );
    }
    assert_eq!(fx.lines("single"), files);
    let mut edits: Vec<String> = files.clone();
    for name in ["readme.md", "source.mjs.map", "source.mtsx"] {
        edits.push(root.join(name).display().to_string());
    }
    let edits: Vec<_> = edits.iter().map(|f| json!({ "file_path": f })).collect();
    fx.accumulate(
        &json!({ "session_id": "multi", "tool_input": { "edits": edits } }).to_string(),
        &[],
    );
    assert_eq!(fx.lines("multi"), files);
}

#[test]
fn stdin_session_ids_isolate_sibling_sessions() {
    //! The stdin session id overrides the environment and keeps sessions in the same cwd apart.
    let fx = Fixture::new();
    fx.accumulate(
        &json!({ "session_id": "payload-a", "tool_input": { "file_path": "/nonexistent/a.ts" } })
            .to_string(),
        &[],
    );
    fx.accumulate(
        &json!({ "session_id": "payload-b", "tool_input": { "edits": [{ "file_path": "/nonexistent/b.ts" }, { "file_path": "/nonexistent/c.js" }] } })
            .to_string(),
        &[],
    );
    assert_eq!(
        fs::read_to_string(fx.accum("payload-a")).unwrap(),
        "/nonexistent/a.ts\n"
    );
    assert_eq!(
        fs::read_to_string(fx.accum("payload-b")).unwrap(),
        "/nonexistent/b.ts\n/nonexistent/c.js\n"
    );
    assert!(!fx.accum(SESSION).exists());

    let input = json!({ "session_id": "payload-a", "stop_reason": "end_turn" }).to_string();
    let run = fx.stop(&input, &fx.path("project"), &[]);
    assert_eq!(run.stdout, "");
    assert!(!fx.accum("payload-a").exists());
    assert!(fx.accum("payload-b").exists());
    fx.stop(
        &json!({ "session_id": "payload-b" }).to_string(),
        &fx.path("project"),
        &[],
    );
    assert!(!fx.accum("payload-b").exists());
}

#[test]
fn ecc_session_id_precedes_claude_session_id_and_survives_malformed_input() {
    //! ECC_SESSION_ID wins over CLAUDE_SESSION_ID and Stop falls back to it for malformed stdin.
    let fx = Fixture::new();
    let raw = format!("{SESSION}/ecc.with spaces");
    let safe = format!("{SESSION}_ecc_with_spaces");
    fx.accumulate(
        &file_input("/nonexistent/ecc.ts"),
        &[("ECC_SESSION_ID", &raw)],
    );
    assert_eq!(
        fs::read_to_string(fx.accum(&safe)).unwrap(),
        "/nonexistent/ecc.ts\n"
    );
    assert!(!fx.accum(SESSION).exists());
    let out = fx.direct(
        stop_format_typecheck::run,
        "malformed JSON",
        &[("ECC_SESSION_ID", &raw)],
    );
    assert_eq!(out, "malformed JSON");
    assert!(!fx.accum(&safe).exists());
}

#[test]
fn stdin_ids_keep_the_filename_sanitizer_and_length_limit() {
    //! Session ids map non [A-Za-z0-9_-] characters to '_' and are cut to 64 characters.
    let fx = Fixture::new();
    let raw = format!("{SESSION}/../nested\\session {}", "x".repeat(100));
    let safe: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    fx.accumulate(
        &json!({ "session_id": raw, "tool_input": { "file_path": "/nonexistent/safe.ts" } })
            .to_string(),
        &[],
    );
    assert_eq!(
        fs::read_to_string(fx.accum(&safe)).unwrap(),
        "/nonexistent/safe.ts\n"
    );
    fx.stop(
        &json!({ "session_id": raw }).to_string(),
        &fx.path("project"),
        &[],
    );
    assert!(!fx.accum(&safe).exists());
}

#[test]
fn stop_removes_the_accumulator_and_passes_stdin_through() {
    //! Stop deletes the accumulator after reading it, also with duplicates, and its handler echoes stdin.
    let fx = Fixture::new();
    for content in [
        "/nonexistent/file.ts\n",
        "/nonexistent/x.ts\n/nonexistent/x.ts\n/nonexistent/y.ts\n",
    ] {
        fs::write(fx.accum(SESSION), content).unwrap();
        let run = fx.stop("{}", &fx.path("project"), &[]);
        assert_eq!(run.status, 0);
        assert!(!fx.accum(SESSION).exists());
    }
    let input = r#"{"stop_reason":"end_turn"}"#;
    assert_eq!(fx.direct(stop_format_typecheck::run, input, &[]), input);
    let run = fx.stop(input, &fx.path("project"), &[]);
    assert_eq!(run.status, 0);
    assert_eq!(
        run.stdout, "",
        "the lifecycle launcher suppresses raw passthrough"
    );
    assert!(fx.calls().is_empty());
}

#[test]
fn parse_accumulator_dedupes_trims_and_skips_blank_lines() {
    //! parseAccumulator keeps first-seen order, trims each line and drops blanks.
    assert_eq!(
        parse_accumulator("/tmp/a.ts\n/tmp/b.ts\n/tmp/a.ts\n/tmp/a.ts\n/tmp/c.js\n"),
        ["/tmp/a.ts", "/tmp/b.ts", "/tmp/c.js"]
    );
    assert_eq!(
        parse_accumulator("  /tmp/a.ts  \n\n/tmp/b.ts\n\n"),
        ["/tmp/a.ts", "/tmp/b.ts"]
    );
}

#[test]
fn budgets_are_bounded_and_positive() {
    //! The total budget honors ECC_STOP_FORMAT_TYPECHECK_BUDGET_MS up to 270000 and each batch gets at least 1 ms.
    let budget = |v: &str| {
        let env: Env = [(
            "ECC_STOP_FORMAT_TYPECHECK_BUDGET_MS".to_string(),
            v.to_string(),
        )]
        .into();
        total_budget_ms(&env)
    };
    assert_eq!(budget("210000"), 210_000);
    assert_eq!(budget("999999"), 270_000);
    assert_eq!(budget("invalid"), 270_000);
    assert_eq!(per_batch_budget_ms(210_000, 2), 105_000);
    assert_eq!(per_batch_budget_ms(210_000, 210_001), 1);
    assert_eq!(per_batch_budget_ms(210_000, 0), 60_000);
}

#[test]
fn diagnostics_match_the_file_they_name() {
    //! A tsc line matches an edited file by its leading path, never by a substring.
    let set = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };
    let win = set(&["C:\\project\\src\\broken.ts", "src\\broken.ts"]);
    assert!(diagnostic_matches_file(
        "src/broken.ts(1,14): error TS2322",
        &win
    ));
    assert!(!diagnostic_matches_file(
        "src/other.ts(1,14): error TS2322",
        &win
    ));
    let root_index = set(&["/project/index.ts", "index.ts"]);
    assert!(diagnostic_matches_file(
        "index.ts(1,14): error TS2322: Type",
        &root_index
    ));
    assert!(!diagnostic_matches_file(
        "src/index.ts(1,14): error TS2322: Type",
        &root_index
    ));
    let utils = set(&["/project/src/utils.ts", "src/utils.ts"]);
    assert!(!diagnostic_matches_file(
        "web/src/utils.ts(2,1): error TS2304: Cannot find name",
        &utils
    ));
    assert!(!diagnostic_matches_file(
        "app.ts(3,1): error TS2307: Cannot find module './src/utils.ts'",
        &utils
    ));
    assert!(diagnostic_matches_file(
        "src/(group)/page.tsx(3,5): error TS2322",
        &set(&["src/(group)/page.tsx"])
    ));
    assert!(!diagnostic_matches_file(
        "  Type 'string' is not assignable to type 'number'.",
        &utils
    ));
}

#[test]
fn tsc_diagnostic_is_reported_only_under_the_file_it_names() {
    //! A root index.ts never receives the diagnostics tsc reports for src/index.ts.
    let fx = Fixture::new();
    let project = fx.path("project");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(project.join("tsconfig.json"), "{}").unwrap();
    fs::write(project.join("index.ts"), "export const ok = 1;\n").unwrap();
    fs::write(
        project.join("src/index.ts"),
        "export const bad: number = \"x\";\n",
    )
    .unwrap();
    let diagnostic =
        "src/index.ts(1,14): error TS2322: Type 'string' is not assignable to type 'number'.";
    fs::write(fx.path("tsc.out"), format!("{diagnostic}\n")).unwrap();
    let stop_stderr = |file: PathBuf| {
        fs::write(fx.accum(SESSION), format!("{}\n", file.display())).unwrap();
        fx.stop("{}", &project, &[]).stderr
    };
    let root_stderr = stop_stderr(project.join("index.ts"));
    assert!(!root_stderr.contains("TypeScript errors"), "{root_stderr}");
    let nested_stderr = stop_stderr(project.join("src/index.ts"));
    assert!(
        nested_stderr.contains(&format!("TypeScript errors in index.ts:\n{diagnostic}")),
        "{nested_stderr}"
    );
}

#[test]
fn accumulator_to_stop_formats_one_batch_and_typechecks_once() {
    //! One formatter call gets every module file, tsc runs once, plugin clones are skipped and diagnostics name TS files only.
    let fx = Fixture::new();
    let (root, files) = module_project(&fx);
    let plugin = root.join(".claude/plugins/installed/source.mts");
    fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    fs::write(&plugin, "export const value = 1;\n").unwrap();
    let diagnostics: Vec<String> = EXTENSIONS
        .iter()
        .map(|ext| format!("source.{ext}(1,1): error TS2322: Module diagnostic"))
        .collect();
    fs::write(fx.path("tsc.out"), diagnostics.join("\n")).unwrap();
    let mut edited = files.clone();
    edited.push(files[0].clone());
    edited.push(plugin.display().to_string());
    let edits: Vec<_> = edited.iter().map(|f| json!({ "file_path": f })).collect();
    fx.accumulate(
        &json!({ "session_id": "batch", "tool_input": { "edits": edits } }).to_string(),
        &[],
    );
    let input = json!({ "session_id": "batch" }).to_string();
    let run = fx.stop(&input, &root, &[]);
    assert_eq!(run.stdout, "");
    let mut write = vec!["--write".to_string()];
    write.extend(files.iter().cloned());
    assert_eq!(
        fx.calls(),
        [call("prettier", &root, &write), tsc_call(&root)]
    );
    for ext in ["ts", "tsx", "mts", "cts"] {
        assert!(run
            .stderr
            .contains(&format!("TypeScript errors in source.{ext}:")));
    }
    for ext in ["js", "jsx", "mjs", "cjs"] {
        assert!(!run
            .stderr
            .contains(&format!("TypeScript errors in source.{ext}:")));
    }
    assert!(!fx.accum("batch").exists());
}

#[test]
fn plugin_clone_edits_never_reach_formatters_or_typecheck() {
    //! Files under <cwd>/.claude/plugins or ~/.claude/plugins are never formatted or typechecked.
    let fx = Fixture::new();
    let (root, _) = module_project(&fx);
    for base in [root.clone(), fx.path("home")] {
        for ext in ["mjs", "cjs", "mts", "cts"] {
            let file = base.join(format!(".claude/plugins/installed/source.{ext}"));
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, "export const value = 1;\n").unwrap();
            fs::write(fx.accum(SESSION), format!("{}\n", file.display())).unwrap();
            fx.stop("{}", &root, &[]);
        }
    }
    assert!(fx.calls().is_empty(), "{:?}", fx.calls());
}

#[test]
fn plugin_clone_path_rules() {
    //! isPluginClonePath matches only inside the project or user plugin roots, after resolving traversal.
    let home = Path::new("/home/someone");
    let cwd = Path::new("/work/project");
    let clone = |p: &str| is_plugin_clone_path(p, cwd, home);
    assert!(clone(
        "/home/someone/.claude/plugins/cache/some-plugin/scripts/tool.js"
    ));
    assert!(clone(
        "/home/someone/.claude/plugins/marketplaces/some-market/tests/a.test.js"
    ));
    assert!(clone("/work/project/.claude/plugins/local-plugin/index.js"));
    assert!(!clone("/work/project/src/app.ts"));
    assert!(!clone("/home/someone/.claude/scripts/hooks/mine.js"));
    assert!(!clone("/home/someone/.claude/plugins-backup/thing.js"));
    assert!(clone("/work/project/src/../.claude/plugins/p/x.js"));
}

#[test]
fn sibling_workspace_packages_share_one_formatter_batch() {
    //! Files from sibling packages batch under the workspace root config with its local binary.
    let fx = Fixture::new();
    let root = fx.path("project");
    fs::write(
        root.join("package.json"),
        json!({ "workspaces": ["packages/*"] }).to_string(),
    )
    .unwrap();
    fs::write(root.join(".prettierrc"), "{}").unwrap();
    script(&root.join("node_modules/.bin/prettier"), LOGGER);
    let files: Vec<String> = ["first", "second"]
        .iter()
        .map(|name| {
            let pkg = root.join("packages").join(name);
            fs::create_dir_all(pkg.join("src")).unwrap();
            fs::write(
                pkg.join("package.json"),
                json!({ "name": name }).to_string(),
            )
            .unwrap();
            let file = pkg.join("src/index.js");
            fs::write(&file, "const value=1;").unwrap();
            file.display().to_string()
        })
        .collect();
    fs::write(fx.accum("workspace"), format!("{}\n", files.join("\n"))).unwrap();
    let input = json!({ "session_id": "workspace" }).to_string();
    let run = fx.stop(&input, &root, &[]);
    assert_eq!(run.stdout, "");
    let mut write = vec!["--write".to_string()];
    write.extend(files.iter().cloned());
    assert_eq!(fx.calls(), [call("prettier", &root, &write)]);
    assert!(!fx.accum("workspace").exists());
}
