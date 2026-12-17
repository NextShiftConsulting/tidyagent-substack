//! `tidy-write-draft` — exports a Markdown post to a Substack draft.
//! With `--id` it replaces that draft in place (full-document replace;
//! no partial edits exist). `--dry-run` prints the would-be payload and
//! touches nothing.

use clap::Parser;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use tidy_substack::draftbridge::{Draft, DraftOutbox, FileOutbox};
use tidy_substack::{SubstackClient, prose};

#[derive(Parser)]
#[command(about = "Writes a Markdown post to a Substack draft.")]
struct Args {
    /// Post title.
    #[arg(long)]
    title: String,
    /// Post subtitle.
    #[arg(long)]
    subtitle: Option<String>,
    /// Markdown source file. Reads stdin when omitted.
    #[arg(long)]
    file: Option<String>,
    /// Audience: everyone | only_paid
    #[arg(long, default_value = "everyone")]
    audience: String,
    /// Replace this draft instead of creating a new one.
    #[arg(long)]
    id: Option<u64>,
    /// Local DraftBridge directory. No network or credential access.
    #[arg(long, requires_all = ["issue_id", "author"], conflicts_with_all = ["id", "dry_run", "audience"])]
    outbox: Option<PathBuf>,
    /// Stable editorial issue identifier (local outbox only).
    #[arg(long, requires = "outbox")]
    issue_id: Option<String>,
    /// Editorial byline (local outbox only).
    #[arg(long, requires = "outbox")]
    author: Option<String>,
    /// Print the would-be payload without POSTing.
    #[arg(long)]
    dry_run: bool,
}

fn read_markdown(file: Option<&str>) -> Result<String, std::io::Error> {
    match file {
        Some(path) => std::fs::read_to_string(path),
        None => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            Ok(s)
        }
    }
}

fn main() -> ExitCode {
    let args = Args::parse();
    let md = match read_markdown(args.file.as_deref()) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("tidy-write-draft/input fix_the_input: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(root) = args.outbox {
        let draft = Draft {
            issue_id: args.issue_id.expect("required by clap"),
            title: args.title,
            subtitle: args.subtitle.unwrap_or_default(),
            author: args.author.expect("required by clap"),
            body_markdown: md,
        };
        if draft.validate().is_err() {
            eprintln!("tidy-write-draft/input fix_the_input: invalid local draft");
            return ExitCode::from(64);
        }
        return match FileOutbox::new(root).and_then(|store| store.prepare(&draft)) {
            Ok(receipt) => {
                println!("{}", serde_json::to_string(&receipt).unwrap());
                ExitCode::SUCCESS
            }
            Err(_) => {
                eprintln!(
                    "tidy-write-draft/outbox check_what_happened: local packet could not be written or verified"
                );
                ExitCode::from(74)
            }
        };
    }

    let doc = prose::markdown_to_doc(&md);

    if args.dry_run {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "title": args.title, "audience": args.audience, "doc": doc
            }))
            .unwrap()
        );
        return ExitCode::SUCCESS;
    }

    let out = SubstackClient::from_env().and_then(|c| match args.id {
        Some(id) => c.draft_update(
            id,
            &args.title,
            args.subtitle.as_deref(),
            &doc,
            &args.audience,
        ),
        None => c.draft_create(&args.title, args.subtitle.as_deref(), &doc, &args.audience),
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
