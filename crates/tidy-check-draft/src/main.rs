//! `tidy-check-draft` — runs Substack's own pre-flight check on a draft.
//! Wraps `prepublish`: returns {errors, suggestions}. No side effects.
//! Run this before publish or schedule.

use clap::Parser;
use std::process::ExitCode;
use tidy_substack::SubstackClient;

#[derive(Parser)]
#[command(about = "Checks a draft against Substack's pre-flight rules.")]
struct Args {
    /// Draft id (from tidy-list-drafts).
    id: u64,
}

fn main() -> ExitCode {
    let args = Args::parse();
    match SubstackClient::from_env().and_then(|c| c.check_draft(args.id)) {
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
