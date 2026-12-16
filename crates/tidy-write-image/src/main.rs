//! `tidy-write-image` — exports an image file to Substack's CDN.
//! Returns the substackcdn URL to reference from captionedImage.src.

use clap::Parser;
use std::process::ExitCode;
use tidy_substack::SubstackClient;

#[derive(Parser)]
#[command(about = "Uploads an image file; prints the hosted URL.")]
struct Args {
    /// Image file (png, jpeg, gif, webp).
    file: String,
}

fn main() -> ExitCode {
    let args = Args::parse();
    match SubstackClient::from_env().and_then(|c| c.image_upload(&args.file)) {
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
