use ecc_hook::gateguard::code_lexer::{
    batch_code_lines, is_trivial_edit, normalize_shell_line, ps_code_lines, sh_code_lines, LexSpec,
    BLANK_SPEC,
};

const JS: LexSpec = LexSpec {
    line_comment: "//",
    block_comment: true,
    quotes: "\"'",
    indent_sensitive: false,
    flavor: "js",
    forbidden_code: "`/",
    jsx: Some(true),
    ..BLANK_SPEC
};
const PY: LexSpec = LexSpec {
    line_comment: "#",
    block_comment: false,
    quotes: "\"'",
    indent_sensitive: true,
    triple_quotes: true,
    f_strings: true,
    ..BLANK_SPEC
};

fn lines(items: &[&str]) -> Option<Vec<String>> {
    Some(items.iter().map(|s| s.to_string()).collect())
}

/// A comment-only change to C-family code is trivial.
#[test]
fn comment_only_change_is_trivial() {
    assert!(is_trivial_edit("a(); // x", "a(); // y", &JS));
}

/// A Unicode line terminator makes an edit non-trivial.
#[test]
fn unicode_line_terminator_is_not_trivial() {
    for sep in ['\u{2028}', '\u{2029}', '\u{0085}'] {
        let code = format!("U+{:x}", sep as u32);
        assert!(
            !is_trivial_edit(
                &format!("// note{sep}foo(1);"),
                &format!("// note{sep}foo(2);"),
                &JS
            ),
            "{code} ends the comment"
        );
        assert!(
            !is_trivial_edit(
                &format!("a(); // x{sep}y"),
                &format!("a(); // z{sep}y"),
                &JS
            ),
            "{code} anywhere"
        );
        assert!(
            !is_trivial_edit(
                &format!("x = 1  # a{sep}b"),
                &format!("x = 1  # c{sep}b"),
                &PY
            ),
            "{code} in any language"
        );
    }
}

/// Comment markers inside a string are code.
#[test]
fn comment_markers_in_strings_are_code() {
    assert!(!is_trivial_edit(
        "const s = \"a // b\";",
        "const s = \"a // c\";",
        &JS
    ));
    assert!(!is_trivial_edit(
        "const s = 'x /* y */ z';",
        "const s = 'x /* q */ z';",
        &JS
    ));
}

/// An escaped quote does not end a string.
#[test]
fn escaped_quote_does_not_end_string() {
    assert!(!is_trivial_edit(
        "const s = \"a\\\" // b\";",
        "const s = \"a\\\" // c\";",
        &JS
    ));
}

/// A long block comment with stars and slashes stays a comment.
#[test]
fn long_block_comment_stays_comment() {
    let before = "a();\n/* one * two / three\n * four ** five\n */\nb();";
    let after = "a();\n/* one * two / 3\n * 4 ** five\n */\nb();";
    assert!(is_trivial_edit(before, after, &JS));
}

/// A line comment ending in CRLF keeps the next line as code.
#[test]
fn crlf_line_comment_keeps_next_line_code() {
    assert!(!is_trivial_edit(
        "a(); // x\r\nb();",
        "a(); // y\r\nc();",
        &JS
    ));
    assert!(is_trivial_edit(
        "a(); // x\r\nb();",
        "a(); // y\r\nb();",
        &JS
    ));
}

/// A code change is not trivial.
#[test]
fn code_change_is_not_trivial() {
    assert!(!is_trivial_edit("a();", "b();", &JS));
}

/// A directive comment counts as code.
#[test]
fn directive_comment_is_code() {
    assert!(!is_trivial_edit(
        "// eslint-disable-next-line",
        "// note",
        &JS
    ));
}

/// An indentation change is not trivial in an indentation-sensitive language.
#[test]
fn indentation_change_in_python_is_not_trivial() {
    assert!(!is_trivial_edit("  x = 1", "x = 1", &PY));
}

/// A trailing comment change in Python is trivial.
#[test]
fn python_trailing_comment_change_is_trivial() {
    assert!(is_trivial_edit("x = 1  # a", "x = 1  # b", &PY));
}

/// Shell code lines drop comments.
#[test]
fn shell_code_lines_drop_comments() {
    assert_eq!(sh_code_lines("echo hi # c\nls"), lines(&["echo hi ", "ls"]));
}

/// Shell heredocs are not lexed.
#[test]
fn shell_heredocs_are_not_lexed() {
    assert_eq!(sh_code_lines("cat <<EOF\nx\nEOF"), None);
}

/// PowerShell code lines drop line and block comments.
#[test]
fn powershell_code_lines_drop_comments() {
    assert_eq!(
        ps_code_lines("Get-X # c\n<# b #>\nY"),
        lines(&["Get-X ", " ", "Y"])
    );
}

/// Batch code lines drop REM lines.
#[test]
fn batch_code_lines_drop_rem() {
    assert_eq!(
        batch_code_lines("@echo off\nREM x\nset a=1"),
        lines(&["@echo off", "", "set a=1"])
    );
}

/// A batch line continuation is not lexed.
#[test]
fn batch_line_continuation_is_not_lexed() {
    assert_eq!(batch_code_lines("echo ^"), None);
}

/// Shell line normalization collapses blanks but keeps escaped ones.
#[test]
fn shell_normalization_keeps_escaped_blanks() {
    assert_eq!(
        normalize_shell_line("a   b\\ c", '\\').as_deref(),
        Some("a b\\ c")
    );
}
