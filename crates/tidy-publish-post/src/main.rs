//! `tidy-publish-post` — publishes a draft. Irreversible.
//! Default is web-only; `--send` emails the whole list immediately.
//! Both need `--yes`. A retried call can double-send — never retry this.

use clap::Parser;
use std::process::ExitCode;
use tidy_substack::SubstackClient;

#[derive(Parser)]
#[command(about = "Publishes a draft. Irreversible; gated by --yes.")]
struct Args {
    /// Draft id (from tidy-list-drafts).
    id: u64,
    /// Also email the list. Irreversible.
    #[arg(long)]
    send: bool,
    /// Confirmation gate for any publish.
    #[arg(long)]
    yes: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();
    if !args.yes {
        eprintln!(
            "tidy-publish-post/not_confirmed fix_the_input: publish is irreversible; \
             re-run with --yes (--send {} means {})",
            args.send,
            if args.send {
                "EMAIL THE LIST"
            } else {
                "web-only publish"
            }
        );
        return ExitCode::from(64);
    }
    match SubstackClient::from_env().and_then(|c| c.draft_publish(args.id, args.send)) {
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
