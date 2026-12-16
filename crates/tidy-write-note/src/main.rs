//! `tidy-write-note` — writes a Substack Note from Markdown.
//! Wraps `comment/feed` on substack.com. Visible side effect.

use clap::Parser;
use std::io::Read;
use std::process::ExitCode;
use tidy_substack::{SubstackClient, prose};

#[derive(Parser)]
#[command(about = "Writes a Substack Note from Markdown text.")]
struct Args {
    /// Note text. Reads stdin or --file when omitted.
    #[arg(long)]
    text: Option<String>,
    /// Markdown source file.
    #[arg(long)]
    file: Option<String>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let md = match (args.text, args.file) {
        (Some(t), _) => t,
        (None, Some(f)) => match std::fs::read_to_string(&f) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("tidy-write-note/input fix_the_input: {f}: {e}");
                return ExitCode::FAILURE;
            }
        },
        (None, None) => {
            let mut s = String::new();
            if let Err(e) = std::io::stdin().read_to_string(&mut s) {
                eprintln!("tidy-write-note/input fix_the_input: stdin: {e}");
                return ExitCode::FAILURE;
            }
            s
        }
    };
    if md.trim().is_empty() {
        eprintln!("tidy-write-note/empty_text fix_the_input: note text is empty");
        return ExitCode::FAILURE;
    }
    let doc = prose::markdown_to_doc(&md);
    match SubstackClient::from_env().and_then(|c| c.note_create(&doc)) {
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
