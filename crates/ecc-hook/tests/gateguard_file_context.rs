use ecc_hook::gateguard::code_lexer::{
    chars, normalize_shell_line, sh_code_lines, LexSpec, BLANK_SPEC,
};
use ecc_hook::gateguard::file_context::{
    c_family_starts_fresh, line_end_at, line_start_of, python_starts_fresh, sh_starts_fresh,
    trivial_in_file,
};

const JS: LexSpec = LexSpec {
    line_comment: "//",
    block_comment: true,
    quotes: "\"'",
    indent_sensitive: false,
    flavor: "js",
    forbidden_code: "`/",
    jsx: Some(true),
    starts_fresh: Some(c_family_starts_fresh),
    ..BLANK_SPEC
};
const PY: LexSpec = LexSpec {
    line_comment: "#",
    block_comment: false,
    quotes: "\"'",
    indent_sensitive: true,
    triple_quotes: true,
    f_strings: true,
    starts_fresh: Some(python_starts_fresh),
    ..BLANK_SPEC
};

fn backslash_normalize(line: &str) -> Option<String> {
    normalize_shell_line(line, '\\')
}

const SH: LexSpec = LexSpec {
    lexer: Some(sh_code_lines),
    normalize: Some(backslash_normalize),
    starts_fresh: Some(sh_starts_fresh),
    ..BLANK_SPEC
};

fn pair(old: &str, new: &str) -> Vec<(String, String, bool)> {
    vec![(old.to_string(), new.to_string(), false)]
}

/// A comment edit between statements is trivial in its file.
#[test]
fn comment_edit_between_statements_is_trivial() {
    assert!(trivial_in_file(
        &pair("// old", "// new"),
        Some("const a = 1;\n// old\nconst b = 2;\n"),
        &JS
    ));
}

/// Comment-looking text inside a template literal is code.
#[test]
fn template_literal_text_is_code() {
    assert!(!trivial_in_file(
        &pair("// old", "// new"),
        Some("const s = `\n// old\n`;\n"),
        &JS
    ));
}

/// Comment-looking text inside a Python triple-quoted string is code.
#[test]
fn python_triple_quoted_text_is_code() {
    assert!(!trivial_in_file(
        &pair("# old", "# new"),
        Some("x = \"\"\"\n# old\n\"\"\"\n"),
        &PY
    ));
}

/// Comment-looking text inside a shell heredoc is code.
#[test]
fn shell_heredoc_text_is_code() {
    assert!(!trivial_in_file(
        &pair("# a", "# b"),
        Some("cat <<EOF\n# a\nEOF\n"),
        &SH
    ));
}

/// A replacement with a $ pattern is never trivial.
#[test]
fn dollar_pattern_replacement_is_not_trivial() {
    assert!(!trivial_in_file(
        &pair("// a", "// $& b"),
        Some("// a\n"),
        &JS
    ));
}

/// A file prefix ends fresh only outside strings and comments.
#[test]
fn prefix_ends_fresh_only_outside_strings() {
    assert!(c_family_starts_fresh("const a = 1;\n", &JS));
    assert!(!c_family_starts_fresh("const s = \"abc", &JS));
    assert!(python_starts_fresh("x = 1\n", &PY));
    assert!(!python_starts_fresh("x = \"\"\"\n", &PY));
}

/// Line bounds are found around an offset.
#[test]
fn line_bounds_around_offset() {
    assert_eq!(line_start_of(&chars("ab\ncd"), 4), 3);
    assert_eq!(line_end_at(&chars("ab\ncd"), 0), 2);
}
