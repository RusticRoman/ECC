use clap::{Parser, Subcommand};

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
    Index,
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
            Command::Index => "index",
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
    eprintln!("[ecc-graph] {} is not implemented yet", cli.command.name());
    std::process::exit(2);
}
