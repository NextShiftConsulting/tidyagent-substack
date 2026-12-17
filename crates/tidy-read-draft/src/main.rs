//! `tidy-read-draft` — brings one draft into a run, by id.
//! Shows what Substack normalized the doc to — the observable check on
//! schema drift in our ProseMirror output.

use clap::Parser;
use std::path::PathBuf;
use std::process::ExitCode;
use tidy_substack::SubstackClient;
use tidy_substack::draftbridge::{DraftOutbox, FileOutbox};

#[derive(Parser)]
#[command(about = "Reads one draft by id.")]
struct Args {
    /// Draft id (from tidy-list-drafts).
    #[arg(required_unless_present = "outbox", conflicts_with = "outbox")]
    id: Option<u64>,
    /// Read a verified local packet and its editorial handoff.
    #[arg(long, requires_all = ["issue_id", "revision"])]
    outbox: Option<PathBuf>,
    #[arg(long, requires = "outbox")]
    issue_id: Option<String>,
    #[arg(long, requires = "outbox")]
    revision: Option<String>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    if let Some(root) = args.outbox {
        let issue = args.issue_id.expect("required by clap");
        let revision = args.revision.expect("required by clap");
        return match FileOutbox::new(root).and_then(|store| store.handoff(&issue, &revision)) {
            Ok(handoff) => {
                println!("{}", serde_json::to_string(&handoff).unwrap());
                ExitCode::SUCCESS
            }
            Err(_) => {
                eprintln!(
                    "tidy-read-draft/outbox check_what_happened: local packet verification failed"
                );
                ExitCode::from(74)
            }
        };
    }
    match SubstackClient::from_env().and_then(|c| c.read_draft(args.id.expect("required by clap")))
    {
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
