//! `tidy-list-drafts` — shows the publication's drafts.
//! Doubles as an "am I an editor" probe.

use clap::Parser;
use std::process::ExitCode;
use tidy_substack::SubstackClient;

#[derive(Parser)]
#[command(about = "Shows the publication's drafts.")]
struct Args {
    #[arg(long, default_value_t = 10)]
    limit: u32,
}

fn main() -> ExitCode {
    let args = Args::parse();
    match SubstackClient::from_env().and_then(|c| c.list_drafts(args.limit)) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{} {}: {e}", e.code(), e.group());
            e.exit_code()
        }
    }
}
