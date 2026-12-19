//! `tidy-push-drafts` — pushes every approved draft in a drafts repo to
//! Substack Drafts. Walks `drafts/<slug>/`, creates a remote draft from
//! `article.mdx` (+ `cover.png` as the lead image), then moves the folder
//! to `published/<slug>/` with a `pushed.json` receipt. Folders already
//! carrying `pushed.json` are skipped — reruns are safe.
//!
//! Never publishes: what lands on Substack is a draft; a human publishes
//! in the editor. Run under `tidy-login-substack --` so the session is
//! injected.

use clap::Parser;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use tidy_substack::{SubstackClient, prose};

#[derive(Parser)]
#[command(about = "Push approved drafts/ folders to Substack Drafts.")]
struct Args {
    /// Repo root holding drafts/ and published/.
    #[arg(long, default_value = ".")]
    repo: PathBuf,
    /// Audience: everyone | only_paid
    #[arg(long, default_value = "everyone")]
    audience: String,
    /// List what would push; touch nothing remote and move nothing.
    #[arg(long)]
    dry_run: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();
    match run(&args) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("tidy-push-drafts: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Staged {
    slug: String,
    dir: PathBuf,
    title: String,
    subtitle: Option<String>,
}

fn run(args: &Args) -> Result<Value, String> {
    let drafts_dir = args.repo.join("drafts");
    if !drafts_dir.is_dir() {
        return Err(format!("no drafts/ under {}", args.repo.display()));
    }
    let mut staged: Vec<Staged> = Vec::new();
    let mut skipped = Vec::new();
    for entry in std::fs::read_dir(&drafts_dir).map_err(|e| format!("read drafts/: {e}"))? {
        let entry = entry.map_err(|e| format!("read_dir: {e}"))?;
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let slug = entry.file_name().to_string_lossy().into_owned();
        if !dir.join("article.mdx").is_file() {
            skipped.push(json!({"slug": slug, "reason": "no article.mdx"}));
            continue;
        }
        if dir.join("pushed.json").is_file() {
            skipped.push(json!({"slug": slug, "reason": "already pushed"}));
            continue;
        }
        let meta = dir.join("meta.json");
        let (title, subtitle) = if meta.is_file() {
            let m: Value = serde_json::from_str(
                &std::fs::read_to_string(&meta).map_err(|e| format!("{slug}: meta.json: {e}"))?,
            )
            .map_err(|e| format!("{slug}: meta.json parse: {e}"))?;
            (
                m["title"].as_str().unwrap_or(&slug).to_string(),
                m["subtitle"].as_str().map(str::to_string),
            )
        } else {
            (title_from_article(&dir, &slug), None)
        };
        staged.push(Staged {
            slug,
            dir,
            title,
            subtitle,
        });
    }
    staged.sort_by(|a, b| a.slug.cmp(&b.slug));

    if args.dry_run {
        return Ok(json!({
            "would_push": staged.iter().map(|s| json!({
                "slug": s.slug, "title": s.title,
                "cover": s.dir.join("cover.png").is_file(),
            })).collect::<Vec<_>>(),
            "skipped": skipped,
        }));
    }

    let client = SubstackClient::from_env().map_err(|e| e.to_string())?;
    let mut pushed = Vec::new();
    let mut failed = Vec::new();
    for s in &staged {
        match push_one(&client, s, &args.audience) {
            Ok(v) => {
                std::fs::write(
                    s.dir.join("pushed.json"),
                    serde_json::to_string_pretty(&v).unwrap(),
                )
                .map_err(|e| format!("{}: write pushed.json: {e}", s.slug))?;
                let dest = args.repo.join("published").join(&s.slug);
                std::fs::create_dir_all(dest.parent().unwrap())
                    .map_err(|e| format!("{}: mkdir published: {e}", s.slug))?;
                std::fs::rename(&s.dir, &dest).map_err(|e| {
                    format!(
                        "{}: move to published/ (pushed as {}): {e}",
                        s.slug, v["remote_draft_id"]
                    )
                })?;
                pushed.push(json!({
                    "slug": s.slug, "title": s.title,
                    "remote_draft_id": v["remote_draft_id"],
                }));
            }
            Err(e) => failed.push(json!({"slug": s.slug, "error": e})),
        }
    }
    Ok(json!({"pushed": pushed, "failed": failed, "skipped": skipped}))
}

/// Upload cover.png (if present), fold it into the doc as the lead
/// image, create the remote draft. Returns the pushed.json receipt.
fn push_one(client: &SubstackClient, s: &Staged, audience: &str) -> Result<Value, String> {
    let md = std::fs::read_to_string(s.dir.join("article.mdx"))
        .map_err(|e| format!("read article.mdx: {e}"))?;
    let mut doc = prose::markdown_to_doc(&md);

    let cover = s.dir.join("cover.png");
    let mut cover_url = None;
    if cover.is_file() {
        let up = client
            .image_upload(&cover.to_string_lossy())
            .map_err(|e| format!("cover upload: {e}"))?;
        prepend_image(&mut doc, &up)?;
        cover_url = up["url"].as_str().map(str::to_string);
    }

    let resp = client
        .draft_create(&s.title, s.subtitle.as_deref(), &doc, audience)
        .map_err(|e| format!("draft_create: {e}"))?;
    let id = resp["id"]
        .as_u64()
        .ok_or_else(|| format!("draft response missing id: {resp}"))?;
    Ok(json!({
        "remote_draft_id": id,
        "title": s.title,
        "cover_image": cover_url,
        "pushed_at_unix": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    }))
}

/// Insert a `captionedImage > image2` block as the doc's first content
/// node — Substack's editor schema requires the nested shape and real
/// width/height/bytes, else the image silently renders as a placeholder.
fn prepend_image(doc: &mut Value, upload: &Value) -> Result<(), String> {
    let url = upload["url"]
        .as_str()
        .ok_or("image upload response missing url")?;
    let image2 = json!({
        "type": "image2",
        "attrs": {
            "src": url,
            "srcNoWatermark": null,
            "fullscreen": null,
            "imageSize": null,
            "width": upload["imageWidth"],
            "height": upload["imageHeight"],
            "resizeWidth": null,
            "bytes": upload["bytes"],
            "alt": null,
            "title": null,
            "type": upload["contentType"],
            "href": null,
            "belowTheFold": false,
            "topImage": true,
            "internalRedirect": null,
        },
    });
    let Some(content) = doc["content"].as_array_mut() else {
        return Err("doc has no content array".into());
    };
    content.insert(0, json!({"type": "captionedImage", "content": [image2]}));
    Ok(())
}

/// No meta.json — title is the first `# ` heading, else the slug
/// rehumanized.
fn title_from_article(dir: &Path, slug: &str) -> String {
    let md = std::fs::read_to_string(dir.join("article.mdx")).unwrap_or_default();
    for line in md.lines() {
        if let Some(t) = line.strip_prefix("# ") {
            return t.trim().to_string();
        }
    }
    slug.replace('-', " ")
}
