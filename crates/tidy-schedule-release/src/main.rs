//! `tidy-schedule-release` — schedules a draft for Substack-side release.
//! Substack ships the post at `trigger_at`; the agent never touches
//! `send`. `--cancel` removes a pending schedule instead.

use clap::Parser;
use std::process::ExitCode;
use tidy_substack::SubstackClient;

#[derive(Parser)]
#[command(about = "Schedules a draft for release, or cancels a pending schedule.")]
struct Args {
    /// Draft id (from tidy-list-drafts).
    id: u64,
    /// Release instant, ISO-8601, e.g. 2026-12-20T15:00:00.000Z.
    /// Required unless --cancel.
    #[arg(long)]
    at: Option<String>,
    /// post_audience: everyone | only_paid
    #[arg(long, default_value = "everyone")]
    audience: String,
    /// Cancel the pending scheduled release instead of setting one.
    #[arg(long)]
    cancel: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let out = SubstackClient::from_env().and_then(|c| {
        if args.cancel {
            c.draft_unschedule(args.id)
        } else {
            match &args.at {
                Some(at) => c.draft_schedule(args.id, at, &args.audience),
                None => Err(tidy_substack::SubstackError::Config(
                    "--at is required unless --cancel".into(),
                )),
            }
        }
    });
    match out {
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
