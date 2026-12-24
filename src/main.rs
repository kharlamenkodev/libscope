use clap::{Parser, Subcommand, error::ErrorKind};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Main DOT export from cmake --graphviz
    #[arg(long, short)]
    input: PathBuf,
    /// Simulate removing directed links in memory. Repeat for multiple links.
    #[arg(long,num_args=2,value_names=["FROM","TO"],action=clap::ArgAction::Append)]
    without: Vec<String>,
    /// Existing CMake build directory with File API replies. Never created or modified.
    #[arg(long, value_name = "DIR")]
    build_dir: Option<PathBuf>,
    /// Configuration name inside the build directory
    #[arg(long, value_name = "NAME", requires = "build_dir")]
    config: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Count targets, links and cyclic groups
    Summary,
    /// Dump target metadata and all scoped direct links
    Graph,
    /// List cyclic groups with a closed path per group
    Cycles {
        /// Exit 1 if any cycle remains
        #[arg(long)]
        fail: bool,
    },
    /// Query direct or transitive dependencies
    Deps {
        target: String,
        #[arg(long)]
        reverse: bool,
        #[arg(long)]
        transitive: bool,
    },
    /// Explain the declared relationship between two targets
    Why { from: String, to: String },
    /// Inspect selected configuration and artifact coverage
    Doctor,
    /// Find a shortest nonempty dependency path, or null
    Path { from: String, to: String },
    /// Write a self-contained offline HTML report to a new file
    Report { output: PathBuf },
}

fn run(cli: Cli) -> Result<(Value, bool), String> {
    let input =
        fs::read_to_string(&cli.input).map_err(|e| format!("{}: {e}", cli.input.display()))?;
    let mut graph = libscope::cmake::parse(&input)?;
    let (without, _) = cli.without.as_chunks::<2>();
    for [from, to] in without {
        graph.without(from, to)?;
    }
    let mut fail = false;
    let data = match cli.command {
        Command::Summary => {
            let (targets, links) = graph.counts();
            let cycles = graph.index().cycles();
            json!({"targets":targets,"links":links,"cyclic_groups":cycles.len(),"cyclic_targets":cycles.iter().map(|g|g.members.len()).sum::<usize>()})
        }
        Command::Graph => json!(graph),
        Command::Cycles { fail: check } => {
            let cycles = graph.index().cycles();
            fail = check && !cycles.is_empty();
            json!({"cycles":cycles})
        }
        Command::Deps {
            target,
            reverse,
            transitive,
        } => json!({"targets":graph.index().dependencies(&target,reverse,transitive)?}),
        Command::Why { from, to } => {
            let selection = cli
                .build_dir
                .as_ref()
                .map(|root| libscope::build::BuildSelection {
                    root: root.clone(),
                    config: cli.config.clone(),
                });
            json!(graph.explain_with_build(&from, &to, selection.as_ref())?)
        }
        Command::Doctor => {
            let selection = cli
                .build_dir
                .as_ref()
                .map(|root| libscope::build::BuildSelection {
                    root: root.clone(),
                    config: cli.config.clone(),
                });
            json!(libscope::build::inspect(&graph, selection.as_ref())?)
        }
        Command::Path { from, to } => json!({"path":graph.index().path(&from,&to)?}),
        Command::Report { output } => {
            let html = graph.html();
            fs::File::create_new(&output)
                .and_then(|mut f| f.write_all(html.as_bytes()))
                .map_err(|e| format!("{}: {e}", output.display()))?;
            json!({"report":output.display().to_string()})
        }
    };
    Ok((
        json!({"schema_version":1,"without":without,"data":data}),
        fail,
    ))
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(args) => args,
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            e.exit()
        }
        Err(e) => return error(e.to_string()),
    };
    match run(cli) {
        Ok((data, fail)) => {
            if let Err(e) = writeln!(io::stdout().lock(), "{data}") {
                return error(e.to_string());
            }
            ExitCode::from(u8::from(fail))
        }
        Err(e) => error(e),
    }
}
fn error(message: String) -> ExitCode {
    eprintln!("{}", json!({"schema_version":1,"error":message}));
    ExitCode::from(2)
}
