//! `tidy-list-drafts` — shows the publication's drafts.
//! Doubles as an "am I an editor" probe.

use clap::Parser;
use std::path::PathBuf;
use std::process::ExitCode;
use tidy_substack::SubstackClient;
use tidy_substack::draftbridge::{DraftOutbox, FileOutbox};

#[derive(Parser)]
#[command(about = "Shows the publication's drafts.")]
struct Args {
    #[arg(long, default_value_t = 10)]
    limit: u32,
    /// List verified local editorial packets; no network or credentials.
    #[arg(long)]
    outbox: Option<PathBuf>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    if let Some(root) = args.outbox {
        return match FileOutbox::new(root).and_then(|store| store.list()) {
            Ok(receipts) => {
                for receipt in receipts.into_iter().take(args.limit as usize) {
                    println!("{}", serde_json::to_string(&receipt).unwrap());
                }
                ExitCode::SUCCESS
            }
            Err(_) => {
                eprintln!(
                    "tidy-list-drafts/outbox check_what_happened: local packet verification failed"
                );
                ExitCode::from(74)
            }
        };
    }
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
