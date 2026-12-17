//! `tidy-check-access` — proves the Substack session and names the user.
//! Wraps `user/profile/self`: returns user id + publicationUsers. No
//! side effects. Requires SUBSTACK_SESSION_TOKEN + SUBSTACK_PUBLICATION_URL.

use clap::Parser;
use std::process::ExitCode;
use tidy_substack::SubstackClient;

#[derive(Parser)]
#[command(about = "Proves the Substack session and names the user.")]
struct Args {}

fn main() -> ExitCode {
    let _args = Args::parse();
    match SubstackClient::from_env().and_then(|c| c.check_access()) {
        Ok(v) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "domain": tidy_substack::DOMAIN,
                    "contract": tidy_substack::PROBE_CONTRACT,
                    "access": v,
                }))
                .unwrap()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{} {}: {e}", e.code(), e.group());
            e.exit_code()
        }
    }
}
