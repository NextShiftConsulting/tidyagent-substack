//! `tidy-check-substack` — proves the Substack session and names the user.
//! Wraps `user/profile/self`: returns user id + publicationUsers. No
//! side effects. Requires SUBSTACK_EMAIL, SUBSTACK_PASSWORD, SUBSTACK_PUBLICATION_URL.

use clap::Parser;
use std::process::ExitCode;
use tidy_substack::SubstackClient;

#[derive(Parser)]
#[command(about = "Proves the Substack session and names the user.")]
struct Args {
    /// Check injected credential names only, without contacting Substack.
    #[arg(long)]
    credentials_only: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();
    if args.credentials_only {
        let names = [
            "SUBSTACK_EMAIL",
            "SUBSTACK_PASSWORD",
            "SUBSTACK_PUBLICATION_URL",
        ];
        let present = names.map(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()));
        println!(
            "{}",
            serde_json::json!({
                "domain": tidy_substack::DOMAIN,
                "contract": "credential-presence-only",
                "credentials": names.iter().zip(present).map(|(name, resolved)| {
                    serde_json::json!({"name": name, "status": if resolved {"present"} else {"missing"}})
                }).collect::<Vec<_>>(),
                "remote_access_verified": false,
            })
        );
        return if present.iter().all(|v| *v) {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(77)
        };
    }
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
