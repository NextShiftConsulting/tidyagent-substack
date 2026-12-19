//! `tidy-check-substack` — proves the Substack session and names the user.
//! Wraps `user/profile/self`: returns user id + publicationUsers. No
//! side effects. Requires SUBSTACK_SESSION_TOKEN + SUBSTACK_PUBLICATION_URL.
//! Always prints the probe contract on stdout — `status` says ok/fail
//! and `env_vars` declares what the cookbook reads.

use clap::Parser;
use std::process::ExitCode;
use tidy_substack::SubstackClient;

#[derive(Parser)]
#[command(about = "Proves the Substack session and names the user.")]
struct Args {}

fn fail(e: &tidy_substack::SubstackError) -> ExitCode {
    eprintln!("{} {}: {e}", e.code(), e.group());
    println!(
        "{}",
        serde_json::json!({
            "domain": tidy_substack::DOMAIN,
            "contract": tidy_substack::PROBE_CONTRACT,
            "env_vars": tidy_substack::ENV_VARS,
            "status": "fail",
            "error": { "code": e.code(), "group": e.group(), "message": e.to_string() },
        })
    );
    e.exit_code()
}

fn main() -> ExitCode {
    let _args = Args::parse();
    match SubstackClient::from_env().and_then(|c| c.check_access()) {
        Ok(v) => {
            println!(
                "{}",
                serde_json::json!({
                    "domain": tidy_substack::DOMAIN,
                    "contract": tidy_substack::PROBE_CONTRACT,
                    "env_vars": tidy_substack::ENV_VARS,
                    "status": "ok",
                    "access": v,
                })
            );
            ExitCode::SUCCESS
        }
        Err(e) => fail(&e),
    }
}
