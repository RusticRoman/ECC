use ecc_hook::common::node_path::posix;
use ecc_hook::gateguard::search_filters::{
    filters_admit_target, grep_tool_filters, includes_admit_target, powershell_filter_arg,
    rg_type_globs, shell_search_filters, SearchCtx, SearchItem,
};

const ROOT: &str = "/proj";

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn ctx_for(rel: &str) -> SearchCtx {
    SearchCtx {
        target_key: format!("{ROOT}/{rel}"),
        resolve_dir: Box::new(|parts: &[String]| {
            let mut all = vec![ROOT];
            all.extend(parts.iter().map(String::as_str));
            posix::resolve(&all)
        }),
    }
}

fn win_ctx(file: &str) -> SearchCtx {
    SearchCtx {
        target_key: format!("c:/proj/{file}"),
        resolve_dir: Box::new(|_: &[String]| "c:/proj".to_string()),
    }
}

fn item_of(kind: &str, args: &[&str], scope: &str, path_includes: bool) -> SearchItem {
    SearchItem {
        filters: shell_search_filters(kind, &strings(args)),
        scopes: Some(vec![vec![scope.to_string()]]),
        path_includes,
        ..SearchItem::default()
    }
}

fn rg_item(args: &[&str]) -> SearchItem {
    item_of("rg", args, ".", true)
}

fn rg_item_in(args: &[&str], scope: &str) -> SearchItem {
    item_of("rg", args, scope, true)
}

fn grep_item(glob: Option<&str>, type_name: Option<&str>) -> SearchItem {
    SearchItem {
        filters: grep_tool_filters(glob, type_name),
        scopes: Some(vec![vec![".".to_string()]]),
        path_includes: true,
        ..SearchItem::default()
    }
}

fn admits(item: &SearchItem, rel: &str) -> bool {
    includes_admit_target(item, &ctx_for(rel))
}

fn admitted(item: &SearchItem, rel: &str) -> bool {
    filters_admit_target(item, &ctx_for(rel), None) && admits(item, rel)
}

fn with(prefix: &[&str], suffix: &[&str]) -> Vec<String> {
    prefix.iter().chain(suffix).map(|a| a.to_string()).collect()
}

fn rg_owned(args: &[String]) -> SearchItem {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    rg_item_in(&refs, ".")
}

#[test]
fn grep_tool_globs_split_into_includes_and_exclusions() {
    let filters = grep_tool_filters(Some("*.py,!tests/**,src/*.js"), None);
    assert_eq!(filters.includes, strings(&["*.py", "src/*.js"]));
    assert_eq!(filters.exclusions, strings(&["tests/**"]));
}

#[test]
fn rg_g_keeps_directory_qualified_includes() {
    assert_eq!(
        shell_search_filters("rg", &strings(&["-g", "src/*.js", "foo", "."])).includes,
        strings(&["src/*.js"])
    );
}

#[test]
fn a_basename_include_matches_the_file_name_anywhere() {
    assert!(admits(&rg_item(&["-g", "*.py"]), "a/b/widget.py"));
    assert!(!admits(&rg_item(&["-g", "*.md"]), "a/b/widget.py"));
}

#[test]
fn a_directory_qualified_include_is_anchored_at_the_search_root() {
    let item = rg_item(&["-g", "src/*.js"]);
    assert!(admits(&item, "src/foo.js"));
    assert!(!admits(&item, "lib/foo.js"));
    assert!(!admits(&item, "vendor/src/foo.js"));
    assert!(!admits(&item, "src/deep/foo.js"));
}

#[test]
fn a_leading_double_star_lets_a_directory_qualified_include_start_anywhere() {
    assert!(admits(
        &rg_item(&["-g", "**/src/*.js"]),
        "vendor/src/foo.js"
    ));
}

#[test]
fn a_directory_qualified_include_is_relative_to_a_narrower_search_path() {
    assert!(admits(
        &rg_item_in(&["-g", "deep/*.js"], "src"),
        "src/deep/foo.js"
    ));
    assert!(!admits(
        &rg_item_in(&["-g", "src/*.js"], "src"),
        "src/foo.js"
    ));
}

#[test]
fn tools_that_match_names_only_never_admit_a_directory_qualified_include() {
    let item = item_of(
        "grep",
        &["-r", "--include=src/*.py", "widget", "."],
        ".",
        false,
    );
    assert!(!admits(&item, "src/widget.py"));
}

#[test]
fn an_include_past_the_length_bound_admits_nothing() {
    let glob = format!("{}*.py", "a".repeat(300));
    assert!(!admits(&rg_item(&["-g", &glob]), "src/widget.py"));
}

#[test]
fn an_exclusion_that_covers_the_target_blocks_it() {
    let item = rg_item(&["-g", "!src/**"]);
    assert!(!filters_admit_target(
        &item,
        &ctx_for("src/widget.py"),
        None
    ));
    assert!(filters_admit_target(&item, &ctx_for("lib/widget.py"), None));
}

#[test]
fn powershell_exclude_binds_from_an_unambiguous_prefix() {
    let filter = powershell_filter_arg(
        "get-childitem",
        &strings(&["-Recurse", "-excl", "a.py,", "widget.py"]),
        1,
    )
    .unwrap();
    assert_eq!(filter.name, "exclude");
    assert_eq!(filter.globs, strings(&["a.py", "widget.py"]));
}

#[test]
fn rg_type_selects_ripgrep_type_globs_instead_of_being_skipped() {
    for args in [
        &["-t", "py"][..],
        &["-tpy"],
        &["--type", "py"],
        &["--type=py"],
        &["-it", "py"],
    ] {
        let item = rg_owned(&with(args, &["tokenizer", "src"]));
        assert!(!admitted(&item, "src/tokenizer.js"), "{args:?}");
        assert!(admitted(&item, "src/tokenizer.pyi"), "{args:?}");
    }
    assert!(admitted(&rg_item(&["-t", "js", "x"]), "src/tokenizer.mjs"));
    assert!(
        admitted(&rg_item(&["-t", "py", "-t", "js", "x"]), "src/tokenizer.js"),
        "types are alternatives"
    );
}

#[test]
fn rg_type_not_excludes_the_type_globs() {
    for args in [
        &["-T", "js"][..],
        &["-Tjs"],
        &["--type-not", "js"],
        &["--type-not=js"],
    ] {
        let item = rg_owned(&with(args, &["x"]));
        assert!(!admitted(&item, "src/tokenizer.js"), "{args:?}");
        assert!(admitted(&item, "src/tokenizer.py"), "{args:?}");
    }
}

#[test]
fn rg_type_selection_preserves_case_in_literals_and_bracket_classes() {
    let cpp = rg_item(&["-t", "cpp", "tokenizer", "src"]);
    assert!(!admitted(&cpp, "src/tokenizer.c"));
    assert!(admitted(&cpp, "src/cpp.C"));
    assert!(admitted(&cpp, "src/tokenizer.h"));
    assert!(admitted(&cpp, "src/tokenizer.H"));
    assert!(!admitted(&cpp, "src/tokenizer.CC"));
    assert!(!admitted(&rg_item(&["-t", "js"]), "src/tokenizer.JS"));
    assert!(admitted(&rg_item(&["-T", "cpp"]), "src/tokenizer.c"));
    assert!(!admitted(&rg_item(&["-T", "cpp"]), "src/tokenizer.C"));
    let grep_cpp = grep_item(None, Some("cpp"));
    assert!(!admitted(&grep_cpp, "src/tokenizer.c"));
    assert!(admitted(&grep_cpp, "src/cpp.C"));
}

#[test]
fn rg_negative_types_match_only_the_file_basename_while_path_globs_still_exclude_ancestors() {
    assert!(admitted(&rg_item(&["-T", "js"]), "src.js/tokenizer.py"));
    assert!(admitted(
        &rg_item(&["--type-not=cpp"]),
        "vendor.C/tokenizer.py"
    ));
    assert!(!admitted(&rg_item(&["-T", "js"]), "src.py/tokenizer.js"));
    assert!(!admitted(
        &rg_item(&["-T", "js", "-g", "!vendor/**"]),
        "vendor/src.js/tokenizer.py"
    ));
    assert!(!admitted(&rg_item(&["-g", "!*.js"]), "src.js/tokenizer.py"));
    assert!(admitted(
        &rg_item(&["-T", "js", "-g", "*.js"]),
        "src.js/tokenizer.js"
    ));
}

#[test]
fn case_folded_windows_contexts_cannot_prove_type_coverage_or_bypass_a_possible_exclusion() {
    assert!(!includes_admit_target(
        &rg_item(&["-t", "js"]),
        &win_ctx("src/tokenizer.js")
    ));
    assert!(!filters_admit_target(
        &rg_item(&["-T", "cpp"]),
        &win_ctx("src/tokenizer.c"),
        None
    ));
    assert!(filters_admit_target(
        &rg_item(&["-T", "js"]),
        &win_ctx("src.js/tokenizer.py"),
        None
    ));
}

#[test]
fn type_filters_keep_plain_string_include_and_exclusion_lists() {
    let cpp: Vec<String> = strings(rg_type_globs("cpp").unwrap());
    let included = shell_search_filters("rg", &strings(&["-t", "cpp"]));
    assert_eq!(included.includes, cpp);
    assert_eq!(included.include_type_count, cpp.len());
    assert!(included.exclusions.is_empty() && included.positives.is_empty());
    let excluded = shell_search_filters("rg", &strings(&["-T", "cpp", "-g", "!vendor/**"]));
    assert!(excluded.includes.is_empty());
    assert_eq!(
        excluded.exclusions,
        with(&["vendor/**"], rg_type_globs("cpp").unwrap())
    );
    assert_eq!(excluded.exclusion_type_count, cpp.len());
}

#[test]
fn explicit_rg_globs_take_precedence_over_type_alternatives_in_either_flag_order() {
    for args in [
        &["-t", "js", "-g", "*.py"][..],
        &["-g", "*.py", "--type=js"],
    ] {
        let item = rg_owned(&with(args, &["tokenizer", "src"]));
        assert!(!admitted(&item, "src/tokenizer.js"), "{args:?}");
        assert!(admitted(&item, "src/tokenizer.py"), "{args:?}");
    }
    assert!(admitted(
        &rg_item(&["-t", "py", "-g", "*.js"]),
        "src/tokenizer.js"
    ));
    assert!(admitted(
        &rg_item(&["-T", "js", "-g", "*.js"]),
        "src/tokenizer.js"
    ));
    assert!(!admitted(
        &rg_item(&["-t", "js", "-g", "!*.js"]),
        "src/tokenizer.js"
    ));
}

#[test]
fn grep_tool_explicit_globs_do_not_gain_an_alternative_from_its_type() {
    let item = grep_item(Some("*.py"), Some("js"));
    assert!(!admitted(&item, "src/tokenizer.js"));
    assert!(admitted(&item, "src/tokenizer.py"));
}

#[test]
fn unknown_or_redefined_rg_types_are_unreadable_filters() {
    for args in [
        &["-t", "nosuchtype"][..],
        &["-T", "nosuchtype"],
        &["--type-add", "web:*.js", "-t", "web"],
        &["--type-clear", "js"],
    ] {
        assert!(
            !admitted(&rg_owned(&with(args, &["x"])), "src/tokenizer.js"),
            "{args:?}"
        );
    }
}

#[test]
fn fd_extension_is_an_include() {
    for args in [
        &["-e", "py"][..],
        &["-epy"],
        &["--extension", "py"],
        &["--extension=.py"],
    ] {
        let all = with(args, &["tokenizer", "src"]);
        let refs: Vec<&str> = all.iter().map(String::as_str).collect();
        let item = item_of("fd", &refs, ".", false);
        assert!(!admitted(&item, "src/tokenizer.js"), "{args:?}");
        assert!(admitted(&item, "src/tokenizer.py"), "{args:?}");
    }
}

#[test]
fn the_grep_tool_type_parameter_is_an_include_and_an_unknown_type_is_unreadable() {
    assert!(!admitted(&grep_item(None, Some("py")), "src/tokenizer.js"));
    assert!(admitted(&grep_item(None, Some("py")), "src/tokenizer.py"));
    assert!(!admitted(
        &grep_item(None, Some("nosuchtype")),
        "src/tokenizer.js"
    ));
}
