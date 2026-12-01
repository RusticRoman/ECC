use ecc_hook::gateguard::readonly_shell::is_read_only_shell_command;

fn expect_read_only(tool: &str, commands: &[&str]) {
    for command in commands {
        assert!(
            is_read_only_shell_command(tool, Some(command)),
            "{tool}: {command} should be read-only"
        );
    }
}

fn expect_not_read_only(tool: &str, commands: &[&str]) {
    for command in commands {
        assert!(
            !is_read_only_shell_command(tool, Some(command)),
            "{tool}: {command} should not be read-only"
        );
    }
}

/// Plain introspection commands are read-only.
#[test]
fn plain_introspection_is_read_only() {
    expect_read_only(
        "Bash",
        &[
            "ls",
            "ls -la src",
            "pwd",
            "cat README.md",
            "head -n 20 src/a.js",
            "tail -5 log.txt",
            "wc -l src/a.js src/b.js",
            "rg -n \"foo bar\" src",
            "grep -rn 'x|y' .",
            "find . -name \"*.js\" -type f",
            "fd -e js src",
            "tree -L 2 src",
        ],
    );
}

/// Read-only git subcommands are read-only.
#[test]
fn read_only_git_subcommands() {
    expect_read_only(
        "Bash",
        &[
            "git status",
            "git status --short --branch",
            "git log --oneline -n 5",
            "git log --oneline -20 -- src/a.js",
            "git diff",
            "git diff --cached --stat",
            "git diff HEAD~1 -- src",
            "git show HEAD --stat",
            "git branch --show-current",
            "git branch -a",
            "git rev-parse --show-toplevel",
            "git ls-files src",
        ],
    );
}

/// Pipes and lists of read-only commands are read-only.
#[test]
fn pipes_and_lists_of_read_only_commands() {
    expect_read_only(
        "Bash",
        &[
            "ls src | head",
            "git log --oneline | head -n 3",
            "pwd && ls",
            "cat a.txt; wc -l a.txt",
            "ls x || ls y",
        ],
    );
}

/// PowerShell introspection cmdlets are read-only.
#[test]
fn powershell_introspection_cmdlets() {
    expect_read_only(
        "PowerShell",
        &[
            "Get-ChildItem -Recurse -Filter *.js",
            "get-childitem src",
            "gci C:\\repo\\src",
            "Get-Content -Path .\\README.md -TotalCount 20",
            "Select-String -Path src\\*.js -Pattern foo",
            "Get-ChildItem src | Select-String foo",
            "Get-Location",
            "git status --short",
        ],
    );
}

/// Redirection to a file is not read-only.
#[test]
fn redirection_is_not_read_only() {
    expect_not_read_only(
        "Bash",
        &[
            "ls > out.txt",
            "cat a >> b",
            "git log 2>err.txt",
            "cat < a.txt",
            "cat <<EOF",
            "ls >| out",
        ],
    );
    expect_not_read_only(
        "PowerShell",
        &[
            "Get-ChildItem > out.txt",
            "Get-Content a 2>&1",
            "Get-Content a *> b",
        ],
    );
}

/// Tee and other writers in a pipe are not read-only.
#[test]
fn writers_in_a_pipe_are_not_read_only() {
    expect_not_read_only(
        "Bash",
        &[
            "ls | tee out.txt",
            "cat a | sort -o b",
            "git log | xargs rm",
            "ls | sh",
            "cat a.txt | node",
        ],
    );
    expect_not_read_only(
        "PowerShell",
        &[
            "Get-ChildItem | Out-File a.txt",
            "Get-Content a | Set-Content b",
            "Get-ChildItem | Remove-Item",
            "Get-Content a | Tee-Object b",
        ],
    );
}

/// Command substitution, backticks and process substitution are not read-only.
#[test]
fn substitutions_are_not_read_only() {
    expect_not_read_only(
        "Bash",
        &[
            "ls $(pwd)",
            "cat `which node`",
            "cat <(ls)",
            "ls \"$(rm -rf x)\"",
            "cat \"`id`\"",
            "ls $HOME",
            "ls \"${x:=y}\"",
            "diff <(ls a) <(ls b)",
        ],
    );
    expect_not_read_only(
        "PowerShell",
        &[
            "Get-Content $(Remove-Item a)",
            "Get-ChildItem $env:TEMP",
            "Get-Content \"$x\"",
            "Get-Content @args",
            "Get-Content (Get-Item a)",
        ],
    );
}

/// Find actions that execute, delete or write are not read-only.
#[test]
fn find_actions_are_not_read_only() {
    expect_not_read_only(
        "Bash",
        &[
            "find . -name \"*.tmp\" -exec echo {} +",
            "find . -execdir ls +",
            "find . -ok echo +",
            "find . -okdir echo +",
            "find . -name x -delete",
            "find . -fprint out.txt",
            "find . -fprintf out.txt %p",
            "find . -fls out.txt",
        ],
    );
}

/// Fd, rg and tree options that execute or write are not read-only.
#[test]
fn fd_rg_tree_writers_are_not_read_only() {
    expect_not_read_only(
        "Bash",
        &[
            "fd -x echo",
            "fd -HX echo",
            "fd --exec echo",
            "fd --exec-batch echo",
            "rg --pre ./script foo",
            "rg --pre=cat foo",
            "rg --hostname-bin=./x foo",
            "rg -z foo",
            "rg -iz foo",
            "rg --search-zip foo",
            "tree -o out.txt",
            "tree -ao out.txt",
            "tree -R",
        ],
    );
}

/// Xargs, sed, awk and other unknown commands are not read-only.
#[test]
fn unknown_commands_are_not_read_only() {
    expect_not_read_only(
        "Bash",
        &[
            "xargs ls",
            "sed -i s/a/b/ f",
            "sed -n 1p f",
            "awk 1 f",
            "echo hi",
            "npm test",
            "node -e 1",
            "sort f",
            "less f",
            "touch a",
        ],
    );
}

/// Environment assignments and wrappers are not read-only.
#[test]
fn assignments_and_wrappers_are_not_read_only() {
    expect_not_read_only(
        "Bash",
        &[
            "FOO=1 ls",
            "PAGER=sh git log",
            "env ls",
            "sudo ls",
            "command ls",
            "nice ls",
            "timeout 5 ls",
            "exec ls",
            "sh -c ls",
            "bash -c \"ls\"",
        ],
    );
}

/// Commands named by path or quoted into another name are not read-only.
#[test]
fn path_or_renamed_commands_are_not_read_only() {
    expect_not_read_only("Bash", &["./ls", "/bin/ls", "bin/cat a", "l? a", "LS"]);
    expect_not_read_only(
        "PowerShell",
        &[
            "Microsoft.PowerShell.Management\\Get-ChildItem",
            ".\\ls.ps1",
            "& Get-ChildItem",
            ". .\\x.ps1",
        ],
    );
}

/// Git subcommands outside the read-only set are not read-only.
#[test]
fn other_git_subcommands_are_not_read_only() {
    expect_not_read_only(
        "Bash",
        &[
            "git commit -m x",
            "git checkout main",
            "git stash",
            "git fetch",
            "git pull",
            "git branch new-feature",
            "git branch -d old",
            "git branch -D old",
            "git branch -m a b",
            "git config user.name x",
            "git grep foo",
            "git remote -v",
            "git tag v1",
            "git worktree list",
        ],
    );
}

/// Git options that write, execute or reconfigure are not read-only.
#[test]
fn git_writing_options_are_not_read_only() {
    expect_not_read_only(
        "Bash",
        &[
            "git -c core.pager=sh log",
            "git -C /elsewhere status",
            "git --git-dir=/x log",
            "git -p log",
            "git diff --output=patch.txt",
            "git diff --out=patch.txt",
            "git log --output=log.txt",
            "git diff --ext-diff",
            "git log --ext-diff -p",
            "git diff --textconv",
            "git show --output=x HEAD",
        ],
    );
}

/// PowerShell escapes, call operators and stop-parsing are not read-only.
#[test]
fn powershell_escapes_and_call_operators_are_not_read_only() {
    expect_not_read_only(
        "PowerShell",
        &[
            "Get-Content a`; Remove-Item b",
            "git log --% ; x",
            "Get-Content a & Remove-Item b",
            "Get-ChildItem {Remove-Item a}",
            "Get-Content [IO.File]::x",
            "pwsh -Command Get-ChildItem",
            "powershell -EncodedCommand AAAA",
            "Invoke-Expression \"ls\"",
            "Get-ChildItem | ForEach-Object { Remove-Item $_ }",
            "Get-Content 'a\u{2019}; Remove-Item b",
            "Set-Location src",
            "Remove-Item a",
        ],
    );
}

/// Backslashes, background jobs, newlines and odd characters are not read-only.
#[test]
fn odd_characters_are_not_read_only() {
    expect_not_read_only(
        "Bash",
        &[
            "ls a\\;rm b",
            "cat 'a\\'; rm b",
            "ls &",
            "ls & rm x",
            "ls\nrm x",
            "ls\rrm x",
            "ls \u{200b}",
            "ls caf\u{e9}",
            "ls \"unterminated",
            "cat 'unterminated",
        ],
    );
}

/// Empty, non-string and oversized commands are not read-only.
#[test]
fn empty_missing_and_oversized_commands_are_not_read_only() {
    assert!(!is_read_only_shell_command("Bash", Some("")));
    assert!(!is_read_only_shell_command("Bash", Some("   ")));
    assert!(!is_read_only_shell_command("Bash", Some(";")));
    assert!(!is_read_only_shell_command("Bash", None));
    assert!(!is_read_only_shell_command(
        "Bash",
        Some(&format!("ls {}", "a".repeat(5000)))
    ));
    assert!(!is_read_only_shell_command("Other", Some("ls")));
}

/// Bash-only commands are not read-only under PowerShell and vice versa.
#[test]
fn dialect_specific_commands_do_not_cross() {
    expect_not_read_only("PowerShell", &["find . -name x", "tree", "head a", "fd x"]);
    expect_not_read_only("Bash", &["Get-ChildItem", "gci", "Select-String foo"]);
}
