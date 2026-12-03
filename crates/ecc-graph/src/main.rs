use clap::{Parser, Subcommand};
use ecc_graph::{git_root, index, GraphError};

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
}

impl Command {
    fn name(&self) -> &'static str {
        match self {
            Command::Index { .. } => "index",
            Command::Defs { .. } => "defs",
            Command::Refs { .. } => "refs",
            Command::Callers { .. } => "callers",
            Command::Callees { .. } => "callees",
            Command::Impact { .. } => "impact",
        }
    }
}

fn main() {
    let cli = Cli::parse();
    let code = match cli.command {
        Command::Index { all, .. } => run_index(all),
        other => {
            eprintln!("[ecc-graph] {} is not implemented yet", other.name());
            2
        }
    };
    std::process::exit(code);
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
        Err(e) => {
            eprintln!("[ecc-graph] {e}");
            match e {
                GraphError::NotGitRepo | GraphError::NoRoots { .. } => 2,
                _ => 1,
            }
        }
    }
}
