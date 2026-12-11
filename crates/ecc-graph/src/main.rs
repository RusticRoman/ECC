use std::cell::Cell;
use std::path::Path;
use std::time::Instant;

use clap::{Parser, Subcommand};
use ecc_gain::TestSel;
use ecc_graph::health::{health, HealthArgs, Section};
use ecc_graph::{
    calibration, callees, callers, changed, changed_status_lines, check, def_hit, deps,
    diff_impact, discover, effects, ensure_rebuild, gain_build, git_root, impact, index, index_dir,
    is_path_module, locate, nextest_lines, note_lines, parse_since, reaches, rebuild_cost, refs,
    render, render_deps, render_error, render_gain_json, render_gain_text, render_reaches,
    render_rebuild_cost, render_tests_for, render_untested, render_unused, repo_path, resolve,
    sources, status_lines, target, tests_for, untested, unused, Def, Filter, Graph, GraphError,
    Hit, Manifest, Rebuild, Resolved, Runner,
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
    TestsFor {
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        nextest: bool,
        symbols: Vec<String>,
    },
    DiffImpact {
        #[arg(long)]
        base: Option<String>,
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        depth: u32,
    },
    Reaches {
        from: String,
        to: String,
    },
    Effects {
        from: String,
    },
    Untested {
        #[arg(long = "crate")]
        crate_name: Option<String>,
        #[arg(long)]
        all: bool,
    },
    RebuildCost {
        file: String,
    },
    Gain {
        #[arg(long, conflicts_with = "all")]
        project: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        since: Option<String>,
        #[arg(long)]
        history: bool,
        #[arg(long, default_value = "claude-opus-5-5")]
        model: String,
    },
    Health {
        #[arg(long)]
        root: Option<String>,
        #[arg(long, value_enum)]
        only: Vec<Section>,
        #[arg(long)]
        report_only: bool,
        #[arg(long)]
        runner: Option<String>,
    },
}

const UNUSED_BLIND: &str = "[ecc-graph] unused cannot see: main/bin entry points, macro- or attribute-registered handlers, dyn and generic trait dispatch, serde/derive use, extern/FFI, config/shell/other repos";

const DEPS_BLIND: &str = "[ecc-graph] deps cannot see: macro- or attribute-registered handlers, dyn and generic trait dispatch, serde/derive use, extern/FFI, config/shell/other repos; cycles are crate-level only";

const DIFF_BLIND: &str = "[ecc-graph] diff queries cannot see: callers through macros or attributes that register handlers, dyn dispatch on traits from other crates, doctests, callers in other repos";

const UNTESTED_BLIND: &str = "[ecc-graph] untested cannot see: handlers registered by macros or attributes, dyn dispatch on traits from other crates, doctests, tests in other repos; this is the static call graph, not coverage";

const REACH_BLIND: &str = "[ecc-graph] reaches cannot see: handlers registered by macros or attributes, dyn dispatch on traits from other crates, doctests, tests in other repos";

const EFFECTS_BLIND: &str = "[ecc-graph] effects cannot see: unsafe blocks, statics and other global state, FFI, macros that expand to I/O, dyn dispatch on traits from other crates, crates outside its rule list (fs, net, process, env, stdio, time, thread, panic)";

const COST_BLIND: &str = "[ecc-graph] rebuild-cost cannot see: features, build scripts, proc-macro expansion, crates outside this repo; seconds come from the last health run";

fn from_path(from: &str, cwd: &Path, git_root: &Path) -> String {
    if is_path_module(from) && !from.contains(':') {
        repo_path(from, cwd, git_root)
    } else {
        locate(from, cwd, git_root)
    }
}

fn main() {
    let cli = Cli::parse();
    let code = match cli.command {
        Command::Index { all } => run_index(all),
        Command::Gain {
            project,
            all,
            since,
            history,
            model,
        } => run_gain(
            project.as_deref(),
            all,
            since.as_deref(),
            history,
            &model,
            cli.json,
        ),
        Command::Health {
            root,
            only,
            report_only,
            runner,
        } => run_health(
            &HealthArgs {
                root,
                only,
                report_only,
                runner,
            },
            cli.json,
        ),
        query => {
            let start = Instant::now();
            let q = run_query(&query, cli.json);
            record_query(&query, &q, start.elapsed().as_micros() as u64);
            q.code
        }
    };
    std::process::exit(code);
}

fn record_query(cmd: &Command, q: &QueryOut, us: u64) {
    let get = |k: &str| std::env::var(k).ok();
    let project = std::env::current_dir()
        .map(|cwd| ecc_gain::project_of(&cwd))
        .unwrap_or_default();
    if let Err(err) = ecc_gain::record(
        &ecc_gain::Event {
            v: ecc_gain::SCHEMA,
            ts: ecc_gain::now_secs(),
            tool: "graph".to_string(),
            kind: kind_of(cmd).to_string(),
            project,
            session_id: ecc_gain::session_id("", get),
            measured: ecc_gain::Amount {
                tokens: ecc_gain::tokens_of(q.bytes as usize),
                us,
                calls: 1,
            },
            tests: q.tests,
            ok: q.code == 0,
        },
        get,
    ) {
        eprintln!("[ecc-gain] {err}");
    }
}

fn kind_of(cmd: &Command) -> &'static str {
    match cmd {
        Command::Index { .. } => "index",
        Command::Defs { .. } => "defs",
        Command::Refs { .. } => "refs",
        Command::Callers { .. } => "callers",
        Command::Callees { .. } => "callees",
        Command::Impact { .. } => "impact",
        Command::Unused { .. } => "unused",
        Command::Deps { .. } => "deps",
        Command::TestsFor { .. } => "tests-for",
        Command::DiffImpact { .. } => "diff-impact",
        Command::Reaches { .. } => "reaches",
        Command::Effects { .. } => "effects",
        Command::Untested { .. } => "untested",
        Command::RebuildCost { .. } => "rebuild-cost",
        Command::Gain { .. } => "gain",
        Command::Health { .. } => "health",
    }
}

struct Out {
    status: Vec<String>,
    json: bool,
    bytes: Cell<u64>,
    tests: Cell<Option<TestSel>>,
}

impl Out {
    fn emit(&self, text: &str) {
        print!("{text}");
        self.bytes.set(self.bytes.get() + text.len() as u64);
    }

    fn error(&self, error: &str, hits: &[Hit]) -> i32 {
        self.emit(&render_error(&self.status, error, hits, self.json));
        2
    }

    fn count_tests(&self, selected: usize, g: &Graph) {
        let total = g.defs().filter(|d| d.is_test).count();
        self.tests.set(Some(TestSel {
            selected: selected as u64,
            total: total as u64,
        }));
    }
}

struct QueryOut {
    code: i32,
    bytes: u64,
    tests: Option<TestSel>,
}

fn run_query(cmd: &Command, json: bool) -> QueryOut {
    let mut sink = None;
    let code = query(cmd, json, &mut sink);
    let (bytes, tests) = sink
        .map(|o: Out| (o.bytes.get(), o.tests.get()))
        .unwrap_or_default();
    QueryOut { code, bytes, tests }
}

fn query(cmd: &Command, json: bool, sink: &mut Option<Out>) -> i32 {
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
    let built = manifest
        .as_ref()
        .map(|m| m.built(&git_root, &roots))
        .unwrap_or_default();
    let out = sink.insert(Out {
        status: if built.is_empty() {
            note_lines(&fresh, &rebuild)
        } else {
            status_lines(&fresh, &rebuild, manifest.as_ref())
        },
        json,
        bytes: Cell::new(0),
        tests: Cell::new(None),
    });
    match cmd {
        Command::Unused { .. } => out.status.insert(0, UNUSED_BLIND.to_string()),
        Command::Deps { .. } => out.status.insert(0, DEPS_BLIND.to_string()),
        Command::TestsFor { .. } | Command::DiffImpact { .. } => {
            out.status.insert(0, DIFF_BLIND.to_string())
        }
        Command::Reaches { .. } => out.status.insert(0, REACH_BLIND.to_string()),
        Command::Effects { .. } => out.status.insert(0, EFFECTS_BLIND.to_string()),
        Command::Untested { .. } => out.status.insert(0, UNTESTED_BLIND.to_string()),
        Command::RebuildCost { .. } => out.status.insert(0, COST_BLIND.to_string()),
        _ => {}
    }
    let Some(manifest) = manifest.as_ref().filter(|_| !built.is_empty()) else {
        let error = match rebuild {
            Rebuild::Started | Rebuild::Running { .. } => {
                "[ecc-graph] no index yet; rebuild started, rerun when it finishes"
            }
            _ => "[ecc-graph] no index yet (run: ecc-graph index)",
        };
        return out.error(error, &[]);
    };
    let g = match Graph::load(&git_root, &built) {
        Ok(g) => g,
        Err(e) => return out.error(&format!("[ecc-graph] {e}"), &[]),
    };
    let hits = match cmd {
        Command::Index { .. } | Command::Health { .. } | Command::Gain { .. } => unreachable!(),
        Command::Unused { crate_name } => {
            let Some(u) = unused(&g, crate_name.as_deref(), &git_root) else {
                let name = crate_name.as_deref().unwrap_or_default();
                return out.error(&format!("[ecc-graph] no crate matches {name}"), &[]);
            };
            out.status.extend(u.unreadable);
            out.emit(&render_unused(&u.hits, &out.status, json));
            return 0;
        }
        Command::Untested { crate_name, all } => {
            let Some(u) = untested(&g, crate_name.as_deref(), *all, &git_root) else {
                let name = crate_name.as_deref().unwrap_or_default();
                return out.error(&format!("[ecc-graph] no crate matches {name}"), &[]);
            };
            out.emit(&render_untested(&u, &out.status, json));
            return 0;
        }
        Command::RebuildCost { file } => {
            let file = repo_path(file, &cwd, &git_root);
            match rebuild_cost(&g, &git_root, &roots, &file) {
                Ok(Some(c)) => out.emit(&render_rebuild_cost(&c, &out.status, json)),
                Ok(None) => return out.error(&format!("[ecc-graph] no crate owns {file}"), &[]),
                Err(e) => return out.error(&format!("[ecc-graph] {e}"), &[]),
            }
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
            out.emit(&render_deps(&d, &out.status, json));
            return 0;
        }
        Command::TestsFor {
            base,
            nextest,
            symbols,
        } => {
            let mut targets: Vec<&Def> = Vec::new();
            if symbols.is_empty() {
                match changed_defs(out, &g, &git_root, manifest, base.as_deref()) {
                    Ok(defs) => targets.extend(defs.iter().filter_map(|s| g.def(s))),
                    Err(code) => return code,
                }
            }
            for s in symbols {
                match one_def(out, &g, &locate(s, &cwd, &git_root), s) {
                    Ok(d) => targets.push(d),
                    Err(code) => return code,
                }
            }
            let t = tests_for(&g, &targets, &git_root);
            if !t.unreached.is_empty() {
                out.status.push(format!(
                    "[ecc-graph] no test reaches: {}",
                    t.unreached.join(", ")
                ));
            }
            out.status.extend(t.unreadable.iter().cloned());
            let lines = nextest.then(|| nextest_lines(&t.tests, &built));
            out.count_tests(t.tests.len(), &g);
            out.emit(&render_tests_for(&t, lines.as_deref(), &out.status, json));
            return 0;
        }
        Command::DiffImpact { base, depth } => {
            let defs = match changed_defs(out, &g, &git_root, manifest, base.as_deref()) {
                Ok(defs) => defs,
                Err(code) => return code,
            };
            let d = diff_impact(&g, &defs, *depth);
            out.count_tests(d.hits.iter().filter(|h| h.is_test).count(), &g);
            if !d.lone.is_empty() {
                out.status.push(format!(
                    "[ecc-graph] no callers outside the change: {}",
                    d.lone.join(", ")
                ));
            }
            d.hits
        }
        Command::Effects { from } => {
            let srcs = sources(&g, &from_path(from, &cwd, &git_root));
            if srcs.is_empty() {
                return out.error(&no_symbol(from), &[]);
            }
            let hits = effects(&g, &srcs);
            if hits.is_empty() {
                out.status
                    .push(format!("[ecc-graph] no effects found from {from}"));
            }
            hits
        }
        Command::Reaches { from, to } => {
            let srcs = sources(&g, &from_path(from, &cwd, &git_root));
            if srcs.is_empty() {
                return out.error(&no_symbol(from), &[]);
            }
            let Some(t) = target(&g, &locate(to, &cwd, &git_root)) else {
                return out.error(&no_symbol(to), &[]);
            };
            let hits = match reaches(&g, &srcs, &t) {
                Some(hits) => {
                    out.status.push(format!(
                        "[ecc-graph] reaches: {from} -> {to} in {} calls",
                        hits.len()
                    ));
                    hits
                }
                None => {
                    out.status
                        .push(format!("[ecc-graph] no call path from {from} to {to}"));
                    Vec::new()
                }
            };
            out.emit(&render_reaches(&hits, &out.status, json));
            return 0;
        }
        Command::Defs { name } => match resolve(&g, &locate(name, &cwd, &git_root)).into_vec() {
            defs if defs.is_empty() => return out.error(&no_symbol(name), &[]),
            defs => defs.into_iter().map(def_hit).collect(),
        },
        Command::Refs { symbol: s }
        | Command::Callers { symbol: s, .. }
        | Command::Callees { symbol: s }
        | Command::Impact { symbol: s, .. } => {
            let d = match one_def(out, &g, &locate(s, &cwd, &git_root), s) {
                Ok(d) => d,
                Err(code) => return code,
            };
            match cmd {
                Command::Callers { depth, .. } => callers(&g, d, *depth),
                Command::Callees { .. } => callees(&g, d),
                Command::Impact { depth, .. } => impact(&g, d, *depth),
                _ => refs(&g, d),
            }
        }
    };
    out.emit(&render(&hits, &out.status, json));
    0
}

fn one_def<'a>(out: &Out, g: &'a Graph, located: &str, input: &str) -> Result<&'a Def, i32> {
    match resolve(g, located) {
        Resolved::One(d) => Ok(d),
        Resolved::Many(defs) => {
            let hits: Vec<Hit> = defs.into_iter().map(def_hit).collect();
            Err(out.error(&format!("ambiguous: {} matches", hits.len()), &hits))
        }
        Resolved::None => Err(out.error(&no_symbol(input), &[])),
    }
}

fn changed_defs(
    out: &mut Out,
    g: &Graph,
    git_root: &Path,
    manifest: &Manifest,
    base: Option<&str>,
) -> Result<Vec<String>, i32> {
    let c = changed(g, git_root, manifest, base)
        .map_err(|e| out.error(&format!("[ecc-graph] {e}"), &[]))?;
    out.status.extend(changed_status_lines(&c));
    Ok(c.defs)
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
        GraphError::NotGitRepo
        | GraphError::NoRoots { .. }
        | GraphError::Git { .. }
        | GraphError::NeedsRoot { .. } => 2,
        _ => 1,
    }
}

fn run_health(args: &HealthArgs, json: bool) -> i32 {
    let result = std::env::current_dir()
        .map_err(GraphError::from)
        .and_then(|cwd| {
            let git_root = git_root(&cwd)?;
            let roots = discover(&git_root)?;
            health(&git_root, &cwd, &roots, args)
        });
    match result {
        Ok(path) => {
            println!("[ecc-graph] health report: {}", path.display());
            0
        }
        Err(e) => fail(&e, json),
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

fn run_gain(
    project: Option<&str>,
    all: bool,
    since: Option<&str>,
    history: bool,
    model: &str,
    json: bool,
) -> i32 {
    let get = |k: &str| std::env::var(k).ok();
    let since = match since.map(|s| (s, parse_since(s, ecc_gain::now_secs()))) {
        Some((s, None)) => {
            let msg = format!("--since takes YYYY-MM-DD or Nd, got {s}");
            if json {
                print!("{}", render_error(&[], &msg, &[], true));
            } else {
                eprintln!("[ecc-graph] {msg}");
            }
            return 2;
        }
        Some((_, at)) => at,
        None => None,
    };
    let project = match (all, project) {
        (true, _) => None,
        (false, Some(p)) => Some(ecc_gain::project_of(Path::new(p))),
        (false, None) => match std::env::current_dir() {
            Ok(cwd) => Some(ecc_gain::project_of(&cwd)),
            Err(e) => return fail(&e.into(), json),
        },
    };
    let mut events = Vec::new();
    let mut skipped = 0;
    if let Some(ledger) = ecc_gain::ledger_path(get) {
        skipped += ecc_gain::read(&ledger, |e| events.push(e));
        skipped += ecc_gain::read(&ecc_gain::hooks_path(&ledger), |e| events.push(e));
    }
    let report = gain_build(
        events,
        skipped,
        &Filter { project, since },
        &calibration(get),
        model,
    );
    if json {
        print!("{}", render_gain_json(&report));
    } else {
        print!("{}", render_gain_text(&report, history));
    }
    0
}
