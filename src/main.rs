mod schema;
mod generator;
mod sorter;

use clap::{Parser, Subcommand};
use sqlx::postgres::PgPoolOptions;
use crate::generator::Generator;
use std::path::Path;
use std::time::Instant;

#[derive(Parser)]
#[command(name = "synthdb")]
#[command(about = "Production-Ready Synthetic Data Engine")]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Clone a database structure and data patterns
    Clone {
        /// Postgres connection string
        #[arg(short, long)]
        url: String,

        /// Output file path
        #[arg(short, long, default_value = "seed.sql")]
        output: String,

        /// Overwrite the output file if it already exists
        #[arg(long)]
        force: bool,

        /// Rows to generate per table
        #[arg(short, long, default_value = "1000")]
        rows: usize,

        /// Percentage of real data to sample (0-100)
        #[arg(long, default_value = "20")]
        sample_percent: u8,

        /// Number of concurrent threads (placeholder for v0.2)
        #[arg(long, default_value = "4")]
        concurrency: usize,

        /// Database schema to seed
        #[arg(long, default_value = "public")]
        schema: String,

        /// Tables to exclude, comma-separated; `*` works as a wildcard
        /// (e.g. --exclude "logs,temp_*"). Migration history tables such as
        /// flyway_schema_history are always excluded.
        #[arg(long, value_delimiter = ',')]
        exclude: Vec<String>,

        /// Dry run (analyze only, don't generate)
        #[arg(long)]
        dry_run: bool,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Clone {
            url,
            output,
            force,
            rows,
            sample_percent,
            concurrency: _,
            schema: schema_name,
            exclude,
            dry_run,
        } => {
            let start = Instant::now();

            if rows == 0 {
                anyhow::bail!("--rows must be at least 1");
            }
            if sample_percent > 100 {
                anyhow::bail!("--sample-percent must be between 0 and 100");
            }
            if schema_name.trim().is_empty() {
                anyhow::bail!("--schema must not be empty");
            }

            // Never silently overwrite an existing seed file (issue #4).
            if !dry_run && !force && Path::new(&output).exists() {
                anyhow::bail!(
                    "Output file '{}' already exists. Use --force to overwrite it.",
                    output
                );
            }

            if dry_run {
                println!("🐫 Dry run active. Analyzing schema only...");
            } else {
                println!("🚀 Connecting to database...");
            }

            let pool = PgPoolOptions::new()
                .max_connections(5)
                .connect(&url)
                .await?;

            println!(
                "🔍 Analyzing schema '{}' & sampling data ({}%)...",
                schema_name, sample_percent
            );
            let raw_schema =
                schema::extract_schema(&pool, &schema_name, &exclude).await?;

            if raw_schema.is_empty() {
                anyhow::bail!(
                    "No tables found in schema '{}'. Check the schema name and --exclude patterns.",
                    schema_name
                );
            }

            println!("✅ Found {} tables. Calculating dependencies...", raw_schema.len());

            // 2. Topological Sort
            let sorted_schema = sorter::sort_tables(raw_schema)?;
            println!("✅ Dependencies resolved. Insertion order determined.");

            if dry_run {
                println!("📋 Execution Plan (Dry Run):");
                for (i, table) in sorted_schema.iter().enumerate() {
                    println!("  {}. {}", i + 1, table.table_name);
                }
                println!("✨ Dry run complete.");
                return Ok(());
            }

            println!("🔨 Generating synthetic data...");
            // 3. Generate
            let mut generator = Generator::new(sorted_schema, schema_name);
            generator.generate_sql_dump(&output, rows)?;

            println!("✨ Done in {:.2?}! Saved to {}", start.elapsed(), output);
        }
    }

    Ok(())
}
