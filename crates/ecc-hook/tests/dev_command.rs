use ecc_hook::hooks::dev_command::{is_dev_server_command, is_dev_server_segment};

fn expect_all(cases: &[(&str, bool)]) {
    for (command, expected) in cases {
        assert_eq!(is_dev_server_command(command), *expected, "{command:?}");
    }
}

fn blocks(commands: &[&str]) {
    for command in commands {
        assert!(
            is_dev_server_command(command),
            "expected block: {command:?}"
        );
    }
}

fn allows(commands: &[&str]) {
    for command in commands {
        assert!(
            !is_dev_server_command(command),
            "expected allow: {command:?}"
        );
    }
}

#[test]
fn package_manager_runs_match_real_npm_and_yarn() {
    //! A command is a dev server exactly when npm or yarn would run the dev script.
    expect_all(&[
        ("npm run dev", true),
        ("npm run \"dev\"", true),
        ("npm run de\"v\"", true),
        ("npm -d run dev", true),
        ("npm -s run dev", true),
        ("npm --userconfig /dev/null run dev", true),
        ("npm --prefix app run dev", true),
        ("npm -w app run dev", true),
        ("npm run-script dev", true),
        ("npm run dev:ssr", true),
        ("npm run build dev", false),
        ("npm run run dev", false),
        ("npm run dev-setup", false),
        ("npm test -- --grep dev", false),
        ("npm run build -- dev", false),
        ("yarn dev", true),
        ("yarn \"dev\"", true),
        ("yarn --cwd app dev", true),
        ("yarn run build dev", false),
        ("yarn build dev", false),
        ("yarn test -- dev", false),
        ("yarn --cwd app run build", false),
    ]);
}

#[test]
fn package_manager_runs_by_documented_grammar() {
    //! pnpm and bun option arity follows each manager's documented grammar.
    expect_all(&[
        ("pnpm -d dev", true),
        ("pnpm -w dev", true),
        ("pnpm -C app dev", true),
        ("pnpm --filter dev run build", false),
        ("bun -d K:V dev", true),
        ("bun -c dev", true),
        ("bun -c bunfig.toml dev", true),
        ("bun -d dev:1 build", false),
    ]);
}

#[test]
fn tmux_pane_launches_are_exempt_run_shell_is_not() {
    //! tmux pane launches are exempt, run-shell is not.
    assert!(!is_dev_server_command(
        "tmux new-session -d -s dev \"npm run dev\""
    ));
    assert!(is_dev_server_command("tmux run-shell 'npm run \"dev\"'"));
}

#[test]
fn quoted_documentation_is_not_a_dev_server() {
    //! Quoted documentation of a dev command is not a dev server.
    assert!(!is_dev_server_command("echo \"npm run dev\""));
    assert!(!is_dev_server_command("npm run lint -- \"npm run dev\""));
}

#[test]
fn substitutions_and_subshells_are_scanned() {
    //! Substitutions and subshells are scanned.
    assert!(is_dev_server_command("echo $(npm run dev)"));
    assert!(is_dev_server_command("(pnpm dev)"));
}

#[test]
fn is_dev_server_segment_reads_one_segment() {
    //! is_dev_server_segment classifies one segment through wrappers.
    assert!(is_dev_server_segment("sudo -u me pnpm --dir app dev"));
    assert!(!is_dev_server_segment("npx eslint ."));
}

#[test]
fn hook_blocks_plain_and_quoted_launches() {
    //! pre-bash-dev-server-block blocks bare, quoted and ANSI-C separated dev launches.
    blocks(&[
        "npm run dev",
        "export x=$'it\\'s here'; npm run dev",
        "export x=$'it\\'s here'\nnpm run dev",
        "echo $$'\\'; npm run dev",
        "cat <<$$'EOF'\nbody\n$$EOF\nnpm run dev",
        "pnpm dev",
        "yarn dev",
        "bun run dev",
        "npm run dev:ssr",
    ]);
    allows(&["echo $$'; npm run dev'", "echo $'x\\' && npm run dev'"]);
}

#[test]
fn hook_blocks_tmux_without_a_pane() {
    //! tmux run-shell and tmux -c keep no pane, so they are blocked.
    blocks(&[
        "tmux run-shell \"npm run dev\"",
        "tmux -L work run-shell \"npm run dev\"",
        "tmux -c \"npm run dev\"",
        "tmux -c'npm run dev'",
        "tmux -vL new-session run-shell \"npm run dev\"",
        "tmux new-session -d \\; run-shell \"npm run dev\"",
        "tmux -L work new-session -d \\; run-shell \"npm run dev\"",
        "tmux -L work new-session -d 'npm run dev;' run-shell 'npm run dev'",
    ]);
}

#[test]
fn hook_allows_tmux_pane_launches() {
    //! tmux pane launches after options, paths, env prefixes, aliases or sequences are allowed.
    allows(&[
        "tmux new-session -d -s dev \"npm run dev\"",
        "tmux -L work new-session -d -s dev \"npm run dev\"",
        "tmux -f ~/.tmux.dev.conf new-session -d \"npm run dev\"",
        "/opt/homebrew/bin/tmux new-session -d -s dev \"npm run dev\"",
        "env TERM=xterm-256color tmux new-session -d \"npm run dev\"",
        "tmux neww \"npm run dev\"",
        "tmux splitw -h \"pnpm dev\"",
        "tmux send-keys -t dev \"npm run dev\" Enter",
        "tmux respawn-pane -k -t dev \"npm run dev\"",
        "tmux new-session -d -s dev \\; send-keys -t dev \"npm run dev\" Enter",
        "tmux new-session -d 'echo start;' send-keys -t dev 'npm run dev' Enter",
        "tmux send-keys -t dev \"echo ready\\;\" \"npm run dev\" Enter",
    ]);
}

#[test]
fn hook_allows_other_scripts() {
    //! Non-dev scripts and dev-<suffix> scripts are allowed.
    allows(&[
        "npm install",
        "npm test",
        "npm run build",
        "npm run dev-setup",
        "pnpm run dev-docs",
        "yarn dev-build",
    ]);
}

#[test]
fn hook_blocks_substitutions_subshells_and_brace_groups() {
    //! Dev launches inside substitutions, subshells and brace groups are blocked; quoted ones are not.
    blocks(&[
        "$(npm run dev)",
        "`npm run dev`",
        "echo $(npm run dev)",
        "(npm run dev)",
        "$(echo a; npm run dev)",
        "(pnpm dev)",
        "$(echo \")\"; (npm run dev))",
        "(echo \")\"; npm run dev)",
        "echo $'it\\'s'; (npm run dev)",
        "{ npm run dev; }",
        "echo hi && { npm run dev; }",
        "yarn run dev",
        "bun dev",
        "echo \"$(npm run dev)\"",
    ]);
    allows(&[
        "(tmux new-session -d -s dev \"npm run dev\")",
        "git commit -m '(npm run dev)'",
        "echo \"(npm run dev)\"",
        "git commit -m '$(npm run dev) fix'",
        "$(echo \"(npm run dev)\")",
        "{npm run dev}",
    ]);
}

#[test]
fn hook_blocks_across_newlines_and_heredocs() {
    //! Dev launches on later lines, after here-documents, or in expanded here-document substitutions are blocked.
    blocks(&[
        "echo 'x\\'; npm run dev",
        "echo 'x\\'\nnpm run dev",
        "cd app\nnpm run dev",
        "cat <<$'EOF'\ntext\nEOF\nnpm run dev",
        "cat <<E\"F\\\"O\"\nEF\"O\nnpm run dev",
        "npm --version <<EOF\n'$(npm run dev)'\nEOF",
        "cat <<EOF\n'$(npm run dev)'\nEOF",
        "cat <<EOF\n'$(echo \"$(npm run dev)\")'\nEOF",
        "cat <<EOF\n'$( (npm run dev) )'\nEOF",
    ]);
    blocks(&[&format!(
        "echo \"$(npm run dev; {})\"",
        "true; ".repeat(150_000)
    )]);
    allows(&[
        "cat <<'EOF'\n'$(echo \"$(npm run dev)\")'\nEOF",
        "cat <<EOF > README.md\nStart it with:\nnpm run dev\nEOF",
        "cat <<EOF &&\nnpm run dev\nEOF\necho done",
        "cat <<$'E\\x4fF'\nE\\x4fF\nnpm run dev\nEOF",
        "npm --version <<EOF && cat\nnpm run dev\nEOF",
    ]);
}

#[test]
fn hook_blocks_quoted_or_option_separated_scripts() {
    //! Quoted or option-separated dev scripts are blocked.
    blocks(&[
        "npm run \"dev\"",
        "npm run 'dev'",
        "npm run de\"v\"",
        "pnpm \"dev\"",
        "yarn run \"dev\"",
        "bun run \"dev\"",
        "npm --silent run dev",
        "yarn --cwd app dev",
        "npm --userconfig /tmp/npmrc run dev",
        "npm --registry https://registry.example run dev",
        "npm --loglevel silly run dev",
        "pnpm --loglevel debug dev",
        "yarn --network-timeout 60000 dev",
        "bun --env-file .env dev",
        "pnpm dev run build",
    ]);
    allows(&[
        "npm run dev-setup",
        "pnpm run dev-docs",
        "yarn dev-build",
        "npm run build",
        "npm test",
        "npm install",
        "npm test -- --grep dev",
        "npm run build --workspace dev",
        "pnpm --filter dev run build",
        "npm run run dev",
        "npm run build dev",
        "tmux new-session -d -s dev \"npm run dev\"",
    ]);
}

#[test]
fn hook_follows_manager_specific_option_arity() {
    //! The same short flag keeps each manager's own arity.
    blocks(&[
        "npm -d run dev",
        "npm -dd run dev",
        "npm -w app run dev",
        "pnpm -d dev",
        "pnpm -d run dev",
        "pnpm -w dev",
        "pnpm -C app dev",
        "pnpm --dir app run dev",
        "pnpm --filter web dev",
        "yarn -s dev",
        "yarn --cwd app run dev",
        "bun -d K:V dev",
        "bun --define K:V run dev",
        "bun --cwd app dev",
        "bun -c dev",
        "bun -c bunfig.toml dev",
        "npm run dev -- --port 3000",
        "tmux run-shell 'npm run \"dev\"'",
    ]);
    allows(&[
        "pnpm --filter dev run build",
        "pnpm -F dev build",
        "pnpm -C dev build",
        "bun -d dev:1 build",
        "yarn --cwd dev build",
        "pnpm run build -- dev",
        "npm run lint -- \"npm run dev\"",
        "tmux new-session -d -s dev 'npm run \"dev\"'",
        "pnpm --filter",
        "npm run",
    ]);
    blocks(&["pnpm dev", "yarn dev", "bun dev", "npm run dev:ssr"]);
}

#[test]
fn nested_substitutions_stay_bounded() {
    //! Deep or unclosed `$(` nesting finishes fast, and a dev server a few levels down still blocks.
    let started = std::time::Instant::now();
    assert!(!is_dev_server_command(&"$(".repeat(20_000)));
    assert!(!is_dev_server_command(&"$(echo ".repeat(5_000)));
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    blocks(&["echo $(echo $(echo `npm run dev`))"]);
}
