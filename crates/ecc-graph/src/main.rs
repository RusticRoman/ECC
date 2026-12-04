use clap::{Parser, Subcommand};
use ecc_graph::{
    callees, callers, check, def_hit, deps, discover, ensure_rebuild, git_root, impact, index,
    index_dir, is_path_module, locate, note_lines, refs, render, render_deps, render_error,
    render_unused, repo_path, resolve, status_lines, unused, Graph, GraphError, Hit, Manifest,
    Rebuild, Resolved, RootIndex, Runner,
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
    },
    Defs {
        name: String,
    },
    Refs {
        symbol: String,
    },
    Callers {
        symbol: String,
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        depth: u32,
    },
    Callees {
        symbol: String,
    },
    Impact {
        symbol: String,
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..))]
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
        Command::Index { all } => run_index(all),
        query => run_query(&query, cli.json),
    };
    std::process::exit(code);
}

struct Out {
    status: Vec<String>,
    json: bool,
}

impl Out {
    fn error(&self, error: &str, hits: &[Hit]) -> i32 {
        print!("{}", render_error(&self.status, error, hits, self.json));
        2
    }
}

fn run_query(cmd: &Command, json: bool) -> i32 {
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(e) => return fail(&e.into(), json),
    };
    let git_root = match git_root(&cwd) {
        Ok(root) => root,
        Err(e) => return fail(&e, json),
    };
    let roots = match discover(&git_root) {
        Ok(roots) => roots,
        Err(e) => return fail(&e, json),
    };
    let manifest = match Manifest::read(&index_dir(&git_root)) {
        Ok(m) => m,
        Err(e) => return fail(&e, json),
    };
    let fresh = check(&git_root, &roots, manifest.as_ref());
    let rebuild = ensure_rebuild(&git_root, &fresh, manifest.as_ref(), &Runner::from_env());
    let built: Vec<RootIndex> = roots
        .into_iter()
        .filter(|r| {
            git_root.join(&r.scip).is_file()
                && manifest
                    .as_ref()
                    .and_then(|m| m.roots.get(&r.name))
                    .is_some_and(|e| e.dir == r.dir)
        })
        .collect();
    let mut out = Out {
        status: if built.is_empty() {
            note_lines(&fresh, &rebuild)
        } else {
            status_lines(&fresh, &rebuild, manifest.as_ref())
        },
        json,
    };
    match cmd {
        Command::Unused { .. } => out.status.insert(0, UNUSED_BLIND.to_string()),
        Command::Deps { .. } => out.status.insert(0, DEPS_BLIND.to_string()),
        _ => {}
    }
    if built.is_empty() {
        let error = match rebuild {
            Rebuild::Started | Rebuild::Running { .. } => {
                "[ecc-graph] no index yet; rebuild started, rerun when it finishes"
            }
            _ => "[ecc-graph] no index yet (run: ecc-graph index)",
        };
        return out.error(error, &[]);
    }
    let g = match Graph::load(&git_root, &built) {
        Ok(g) => g,
        Err(e) => return out.error(&format!("[ecc-graph] {e}"), &[]),
    };
    let hits = match cmd {
        Command::Index { .. } => unreachable!(),
        Command::Unused { crate_name } => {
            let Some(u) = unused(&g, crate_name.as_deref(), &git_root) else {
                let name = crate_name.as_deref().unwrap_or_default();
                return out.error(&format!("[ecc-graph] no crate matches {name}"), &[]);
            };
            out.status.extend(u.unreadable);
            print!("{}", render_unused(&u.hits, &out.status, json));
            return 0;
        }
        Command::Deps { module } => {
            let module = if is_path_module(module) {
                repo_path(module, &cwd, &git_root)
            } else {
                module.clone()
            };
            let Some(d) = deps(&g, &module) else {
                return out.error(&format!("[ecc-graph] no module matches {module}"), &[]);
            };
            print!("{}", render_deps(&d, &out.status, json));
            return 0;
        }
        Command::Defs { name } => match resolve(&g, &locate(name, &cwd, &git_root)) {
            Resolved::One(d) => vec![def_hit(d)],
            Resolved::Many(defs) => defs.into_iter().map(def_hit).collect(),
            Resolved::None => return out.error(&no_symbol(name), &[]),
        },
        Command::Refs { symbol: s }
        | Command::Callers { symbol: s, .. }
        | Command::Callees { symbol: s }
        | Command::Impact { symbol: s, .. } => {
            let d = match resolve(&g, &locate(s, &cwd, &git_root)) {
                Resolved::One(d) => d,
                Resolved::Many(defs) => {
                    let hits: Vec<Hit> = defs.into_iter().map(def_hit).collect();
                    return out.error(&format!("ambiguous: {} matches", hits.len()), &hits);
                }
                Resolved::None => return out.error(&no_symbol(s), &[]),
            };
            match cmd {
                Command::Callers { depth, .. } => callers(&g, d, *depth),
                Command::Callees { .. } => callees(&g, d),
                Command::Impact { depth, .. } => impact(&g, d, *depth),
                _ => refs(&g, d),
            }
        }
    };
    print!("{}", render(&hits, &out.status, json));
    0
}

fn no_symbol(input: &str) -> String {
    format!("[ecc-graph] no symbol matches {input}")
}

fn fail(e: &GraphError, json: bool) -> i32 {
    let message = format!("[ecc-graph] {e}");
    if json {
        print!("{}", render_error(&[], &message, &[], true));
    } else {
        eprintln!("{message}");
    }
    match e {
        GraphError::NotGitRepo | GraphError::NoRoots { .. } | GraphError::Git { .. } => 2,
        _ => 1,
    }
}

fn run_index(all: bool) -> i32 {
    let result = std::env::current_dir()
        .map_err(GraphError::from)
        .and_then(|cwd| git_root(&cwd))
        .and_then(|root| index(&root, !all, &Runner::from_env()));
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
        Err(e) => fail(&e, false),
    }
}
