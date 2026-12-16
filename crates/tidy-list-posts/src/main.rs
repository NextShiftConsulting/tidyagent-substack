//! `tidy-list-posts` — shows the publication's recent posts.
//! Wraps the public archive endpoint; no session needed.

use clap::Parser;
use std::process::ExitCode;
use tidy_substack::SubstackClient;

#[derive(Parser)]
#[command(about = "Shows the publication's recent posts (public archive).")]
struct Args {
    /// Max posts (the API caps near 25; no offset/cursor exists).
    #[arg(long, default_value_t = 10)]
    limit: u32,
    /// Audience filter: everyone | only_paid | all
    #[arg(long)]
    audience: Option<String>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    match SubstackClient::from_env().and_then(|c| c.list_posts(args.limit, args.audience.as_deref())) {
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
