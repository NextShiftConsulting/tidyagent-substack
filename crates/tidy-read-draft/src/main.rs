//! `tidy-read-draft` — brings one draft into a run, by id.
//! Shows what Substack normalized the doc to — the observable check on
//! schema drift in our ProseMirror output.

use clap::Parser;
use std::process::ExitCode;
use tidy_substack::SubstackClient;

#[derive(Parser)]
#[command(about = "Reads one draft by id.")]
struct Args {
    /// Draft id (from tidy-list-drafts).
    id: u64,
}

fn main() -> ExitCode {
    let args = Args::parse();
    match SubstackClient::from_env().and_then(|c| c.read_draft(args.id)) {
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
