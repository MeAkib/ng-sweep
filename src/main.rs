mod analyze;
mod discover;
mod model;
mod report;
mod selector;
mod template;
mod ts;

use analyze::Rule;
use clap::{Parser, ValueEnum};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

/// Find unused Angular components, directives, pipes, services, inputs and outputs.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Workspace root to scan.
    #[arg(default_value = ".")]
    path: PathBuf,

    /// Output format.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,

    /// Only run these rules (comma separated). Available: unused-component,
    /// unused-directive, unused-pipe, unused-injectable, unused-ngmodule,
    /// unused-input, unused-output.
    #[arg(long, value_delimiter = ',')]
    rules: Vec<String>,

    /// Glob of files or folders to skip, relative to the root (repeatable).
    #[arg(long)]
    ignore: Vec<String>,

    /// Glob of extra files to treat as tests, relative to the root (repeatable).
    /// Test files never count as usage and their classes are never reported.
    /// Example: --test-pattern '**/test/**'
    #[arg(long)]
    test_pattern: Vec<String>,

    /// Explain the verdict for one class or member, e.g. --why UserCardComponent
    /// or --why UserCardComponent.size. Prints the evidence instead of the report.
    #[arg(long, value_name = "SYMBOL")]
    why: Option<String>,

    /// Also check classes exported from library public APIs (ng-package.json entry files).
    #[arg(long)]
    include_public_api: bool,

    /// Exit with code 0 even when issues are found.
    #[arg(long)]
    no_exit_code: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("ng-sweep: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn run() -> anyhow::Result<ExitCode> {
    let cli = Cli::parse();
    let start = Instant::now();
    let root = std::fs::canonicalize(&cli.path)
        .map_err(|e| anyhow::anyhow!("cannot open {}: {e}", cli.path.display()))?;

    let mut rules = Vec::new();
    for r in &cli.rules {
        rules.push(Rule::from_id(r.trim()).ok_or_else(|| anyhow::anyhow!("unknown rule '{r}'"))?);
    }

    let ignore = discover::build_globset(&cli.ignore)?;
    let files = discover::discover(&root, &ignore);
    if files.ts.is_empty() {
        anyhow::bail!("no TypeScript files found under {}", root.display());
    }

    let mut analysis = analyze::analyze(
        &files,
        &analyze::Options {
            include_public_api: cli.include_public_api,
            root: root.clone(),
            test_globs: discover::build_globset(&cli.test_pattern)?,
            why: cli.why.clone(),
        },
    );
    if let Some(lines) = &analysis.why {
        if !analysis.why_found {
            anyhow::bail!("{}", lines.join("\n"));
        }
        match cli.format {
            Format::Text => println!("{}", lines.join("\n")),
            Format::Json => println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({ "why": lines }))?
            ),
        }
        return Ok(ExitCode::SUCCESS);
    }
    if !rules.is_empty() {
        analysis.findings.retain(|f| rules.contains(&f.rule));
    }

    let elapsed = start.elapsed();
    match cli.format {
        Format::Text => print!("{}", report::text(&analysis, &root, elapsed)),
        Format::Json => println!("{}", report::json(&analysis, &root, elapsed)),
    }

    Ok(if analysis.findings.is_empty() || cli.no_exit_code {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}
