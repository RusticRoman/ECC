use clap::{Parser, Subcommand};
use ecc_graph::{
    callees, callers, check, def_hit, deps, discover, ensure_rebuild, git_root, impact, index,
    index_dir, refs, render, render_deps, render_unused, resolve, status_lines, unused, Graph,
    GraphError, Manifest, Rebuild, Resolved, RootIndex,
};

#[derive(Parser)]
#[command(
    name = "ecc-graph",
    about = "Call graph over rust-analyzer SCIP indexes"
)]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Index {
        #[arg(long)]
        all: bool,
        #[arg(long, hide = true)]
        background: bool,
    },
    Defs {
        name: String,
    },
    Refs {
        symbol: String,
    },
    Callers {
        symbol: String,
        #[arg(long, default_value_t = 1)]
        depth: u32,
    },
    Callees {
        symbol: String,
    },
    Impact {
        symbol: String,
        #[arg(long, default_value_t = 3)]
        depth: u32,
    },
    Unused {
        #[arg(long = "crate")]
        crate_name: Option<String>,
    },
    Deps {
        module: String,
    },
}

const UNUSED_BLIND: &str = "[ecc-graph] unused cannot see: main/bin entry points, macro- or attribute-registered handlers, dyn and generic trait dispatch, serde/derive use, extern/FFI, config/shell/other repos";

const DEPS_BLIND: &str = "[ecc-graph] deps cannot see: macro- or attribute-registered handlers, dyn and generic trait dispatch, serde/derive use, extern/FFI, config/shell/other repos; cycles are crate-level only";

fn main() {
    let cli = Cli::parse();
    let code = match cli.command {
        Command::Index { all, .. } => run_index(all),
        query => run_query(&query, cli.json),
    };
    std::process::exit(code);
}

fn run_query(cmd: &Command, json: bool) -> i32 {
    let git_root = match std::env::current_dir()
        .map_err(GraphError::from)
        .and_then(|cwd| git_root(&cwd))
    {
        Ok(root) => root,
        Err(e) => return fail(&e),
    };
    let roots = match discover(&git_root) {
        Ok(roots) => roots,
        Err(e) => return fail(&e),
    };
    let manifest = match Manifest::read(&index_dir(&git_root)) {
        Ok(m) => m,
        Err(e) => return fail(&e),
    };
    let fresh = check(&git_root, &roots, manifest.as_ref());
    let rebuild = if fresh.is_fresh() {
        Rebuild::None
    } else {
        ensure_rebuild(&git_root, &fresh, manifest.as_ref())
    };
    let mut status = status_lines(&fresh, &rebuild, manifest.as_ref());
    match cmd {
        Command::Unused { .. } => status.insert(0, UNUSED_BLIND.to_string()),
        Command::Deps { .. } => status.insert(0, DEPS_BLIND.to_string()),
        _ => {}
    }
    let built: Vec<RootIndex> = roots
        .into_iter()
        .filter(|r| git_root.join(&r.scip).is_file())
        .collect();
    if built.is_empty() {
        let status: Vec<String> = status
            .into_iter()
            .filter(|l| !l.starts_with("[ecc-graph] stale:"))
            .collect();
        print!("{}", render(&[], &status, false));
        match rebuild {
            Rebuild::Started | Rebuild::Running { .. } => {
                println!("[ecc-graph] no index yet; rebuild started, rerun when it finishes")
            }
            _ => println!("[ecc-graph] no index yet (run: ecc-graph index)"),
        }
        return 2;
    }
    let g = match Graph::load(&git_root, &built) {
        Ok(g) => g,
        Err(e) => return fail(&e),
    };
    if let Command::Unused { crate_name } = cmd {
        let (hits, unreadable) = unused(&g, crate_name.as_deref(), &git_root);
        status.extend(unreadable);
        print!("{}", render_unused(&hits, &status, json));
        return 0;
    }
    if let Command::Deps { module } = cmd {
        let Some(d) = deps(&g, module) else {
            print!("{}", render(&[], &status, false));
            println!("[ecc-graph] no module matches {module}");
            return 2;
        };
        print!("{}", render_deps(&d, &status, json));
        return 0;
    }
    let input = match cmd {
        Command::Defs { name } => name,
        Command::Refs { symbol }
        | Command::Callers { symbol, .. }
        | Command::Callees { symbol }
        | Command::Impact { symbol, .. } => symbol,
        Command::Index { .. } | Command::Unused { .. } | Command::Deps { .. } => unreachable!(),
    };
    let hits = match (resolve(&g, input), cmd) {
        (Resolved::None, _) => {
            print!("{}", render(&[], &status, false));
            println!("[ecc-graph] no symbol matches {input}");
            return 2;
        }
        (Resolved::Many(defs), Command::Defs { .. }) => defs.into_iter().map(def_hit).collect(),
        (Resolved::Many(defs), _) => {
            print!("{}", render(&[], &status, false));
            println!("ambiguous: {} matches", defs.len());
            for d in defs {
                println!("{}:{}  {}", d.loc.path, d.loc.line, d.display);
            }
            return 2;
        }
        (Resolved::One(d), Command::Defs { .. }) => vec![def_hit(d)],
        (Resolved::One(d), Command::Refs { .. }) => refs(&g, d),
        (Resolved::One(d), Command::Callers { depth, .. }) => callers(&g, d, *depth),
        (Resolved::One(d), Command::Callees { .. }) => callees(&g, d),
        (Resolved::One(d), Command::Impact { depth, .. }) => impact(&g, d, *depth),
        (
            Resolved::One(_),
            Command::Index { .. } | Command::Unused { .. } | Command::Deps { .. },
        ) => {
            unreachable!()
        }
    };
    print!("{}", render(&hits, &status, json));
    0
}

fn fail(e: &GraphError) -> i32 {
    eprintln!("[ecc-graph] {e}");
    match e {
        GraphError::NotGitRepo | GraphError::NoRoots { .. } => 2,
        _ => 1,
    }
}

fn run_index(all: bool) -> i32 {
    let result = std::env::current_dir()
        .map_err(GraphError::from)
        .and_then(|cwd| git_root(&cwd))
        .and_then(|root| index(&root, !all));
    match result {
        Ok(report) => {
            for b in &report.built {
                println!(
                    "[ecc-graph] indexed {} in {:.1} s",
                    b.name,
                    b.duration_ms as f64 / 1000.0
                );
            }
            if report.built.is_empty() && report.failed.is_empty() {
                println!("[ecc-graph] index is fresh");
            }
            for name in &report.failed {
                eprintln!("[ecc-graph] {name} failed to index; old index kept");
            }
            i32::from(!report.failed.is_empty())
        }
        Err(e) => fail(&e),
    }
}
