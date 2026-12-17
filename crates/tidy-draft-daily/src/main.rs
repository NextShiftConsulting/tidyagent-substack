//! `tidy-draft-daily` — writes one draft a day for a publication repo.
//!
//! Reads the repo's editorial brief, the slugs already taken, and an
//! optional topics queue; asks Claude for one observation article plus a
//! cover SVG; writes `inbox/<slug>/` — never `drafts/`. A human moves the
//! folder to `drafts/` to approve it for push. Requires ANTHROPIC_API_KEY
//! in the environment. No Substack access, no credentials, no commits.

use clap::Parser;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const API_URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2023-06-01";

#[derive(Parser)]
#[command(about = "Writes one draft a day into the repo's inbox/.")]
struct Args {
    /// The publication repo (holds brief.md, inbox/, drafts/, published/).
    #[arg(long, default_value = ".")]
    repo: PathBuf,

    /// The editorial brief file, relative to the repo.
    #[arg(long, default_value = "brief.md")]
    brief: String,

    /// Optional topics queue file, relative to the repo.
    #[arg(long, default_value = "topics.md")]
    topics: String,

    /// Claude model id.
    #[arg(long, default_value = "claude-sonnet-5-5")]
    model: String,

    /// Print the would-be draft JSON without writing files or calling the API.
    #[arg(long)]
    dry_run: bool,
}

fn main() -> ExitCode {
    match run() {
        Ok(receipt) => {
            println!("{}", serde_json::to_string_pretty(&receipt).unwrap());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("tidy-draft-daily/write_draft fix_the_input: {e}");
            ExitCode::from(69)
        }
    }
}

fn run() -> Result<serde_json::Value, String> {
    let args = Args::parse();
    let brief = std::fs::read_to_string(args.repo.join(&args.brief))
        .map_err(|e| format!("{}: {e}", args.brief))?;
    let topics = std::fs::read_to_string(args.repo.join(&args.topics)).ok();
    let taken = taken_slugs(&args.repo);

    if args.dry_run {
        return Ok(serde_json::json!({
            "dry_run": true,
            "brief_bytes": brief.len(),
            "taken_slugs": taken,
            "topics_present": topics.is_some(),
            "model": args.model,
        }));
    }

    let key = std::env::var("ANTHROPIC_API_KEY")
        .map_err(|_| "ANTHROPIC_API_KEY not set".to_string())?;
    let draft = draft_once(&key, &args.model, &brief, topics.as_deref(), &taken)?;
    let slug = valid_slug(&draft.slug)?;

    for dir in ["inbox", "drafts", "published"] {
        if args.repo.join(dir).join(&slug).is_dir() {
            return Err(format!("slug already exists: {slug}"));
        }
    }
    let dir = args.repo.join("inbox").join(&slug);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {dir:?}: {e}"))?;
    let article = dir.join("article.mdx");
    std::fs::write(&article, &draft.markdown).map_err(|e| format!("article.mdx: {e}"))?;
    std::fs::write(
        dir.join("meta.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "slug": slug,
            "title": draft.title,
            "subtitle": draft.subtitle,
            "date": today(),
            "lint_score": score_article(&article),
        }))
        .unwrap(),
    )
    .map_err(|e| format!("meta.json: {e}"))?;
    std::fs::write(dir.join("cover.svg"), &draft.svg)
        .map_err(|e| format!("cover.svg: {e}"))?;
    if let Err(e) = rasterize(&draft.svg, &dir.join("cover.png")) {
        eprintln!("tidy-draft-daily: cover.png skipped ({e})");
    }
    let files = if dir.join("cover.png").exists() {
        vec!["article.mdx", "cover.svg", "cover.png", "meta.json"]
    } else {
        vec!["article.mdx", "cover.svg", "meta.json"]
    };

    Ok(serde_json::json!({
        "slug": slug,
        "title": draft.title,
        "path": dir,
        "files": files,
        "state": "inbox — move to drafts/ to approve for push",
    }))
}

/// Optional quality gate: if `tidy-score-text` (tidyagent-prose) is on
/// PATH, score the article and return `{total, verdict}`. Missing tool
/// or a failed run records null — the gate informs, it never blocks.
fn score_article(path: &Path) -> serde_json::Value {
    let out = match std::process::Command::new("tidy-score-text")
        .args(["--style", "editorial"])
        .arg(path)
        .output()
    {
        Ok(o) if o.status.success() => o.stdout,
        Ok(o) => {
            eprintln!(
                "tidy-draft-daily: tidy-score-text failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            );
            return serde_json::Value::Null;
        }
        Err(_) => return serde_json::Value::Null, // not installed
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out) else {
        return serde_json::Value::Null;
    };
    serde_json::json!({
        "total": v["result"]["lint"]["total"],
        "verdict": v["result"]["lint"]["verdict"],
        "input_sha256": v["provenance"]["input_sha256"],
    })
}

/// Today's UTC date as `YYYY-MM-DD` (days-since-epoch → civil).
fn today() -> String {
    let days = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86400) as i64;
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    format!(
        "{:04}-{:02}-{:02}",
        if mp < 10 { y } else { y + 1 },
        if mp < 10 { mp + 3 } else { mp - 9 },
        doy - (153 * mp + 2) / 5 + 1
    )
}

struct Draft {
    slug: String,
    title: String,
    subtitle: Option<String>,
    markdown: String,
    svg: String,
}

fn taken_slugs(repo: &Path) -> Vec<String> {
    ["inbox", "drafts", "published"]
        .iter()
        .flat_map(|dir| {
            std::fs::read_dir(repo.join(dir))
                .map(|rd| {
                    rd.filter_map(|e| e.ok())
                        .filter(|e| e.path().is_dir())
                        .filter_map(|e| e.file_name().into_string().ok())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .collect()
}

fn draft_once(
    key: &str,
    model: &str,
    brief: &str,
    topics: Option<&str>,
    taken: &[String],
) -> Result<Draft, String> {
    let queue = topics
        .map(|t| format!("\n\nTopics the editor has queued (pick the first one not already covered):\n{t}"))
        .unwrap_or_default();
    let system = format!(
        "{brief}\n\nYou write one daily observation for this publication. \
         Slugs already used — do not cover these again:\n- {}",
        taken.join("\n- ")
    );
    let user = format!(
        "Write today's observation.{queue}\n\n\
         Respond with ONLY a JSON object, no other text:\n\
         {{\"slug\": \"kebab-case-slug\", \"title\": \"...\", \"subtitle\": \"...\", \
         \"markdown\": \"the article body as markdown (no title heading — it is set separately)\", \
         \"svg\": \"a complete inline <svg> cover illustration, viewBox=\\\"0 0 800 480\\\", \
         flat editorial style, one visual metaphor for the observation\"}}"
    );
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 8192,
        "system": system,
        "messages": [{"role": "user", "content": user}],
    });
    // api.anthropic.com publishes AAAA, but many networks have no IPv6
    // route — hyper has no happy-eyeballs, so pin the resolved IPv4.
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(120));
    use std::net::ToSocketAddrs;
    if let Some(v4) = ("api.anthropic.com", 443)
        .to_socket_addrs()
        .ok()
        .and_then(|mut it| it.find(|a| a.is_ipv4()))
    {
        builder = builder.resolve("api.anthropic.com", v4);
    }
    let res = builder
        .build()
        .map_err(|e| format!("client: {e}"))?
        .post(API_URL)
        .header("x-api-key", key)
        .header("anthropic-version", API_VERSION)
        .json(&body)
        .send()
        .map_err(|e| format!("request: {e:?}"))?;
    if !res.status().is_success() {
        return Err(format!("api {}", res.status()));
    }
    let payload: serde_json::Value = res.json().map_err(|e| format!("response: {e}"))?;
    let text = payload["content"]
        .as_array()
        .and_then(|c| c.iter().find_map(|b| b["text"].as_str()))
        .ok_or("response has no text block")?;
    let parsed: serde_json::Value = serde_json::from_str(extract_json(text)?)
        .map_err(|e| format!("draft JSON: {e} — head: {}", &text[..text.len().min(300)]))?;
    let get = |k: &str| {
        parsed[k]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("draft JSON missing `{k}` — keys: {:?}", parsed.as_object().map(|o| o.keys().collect::<Vec<_>>())))
    };
    Ok(Draft {
        slug: get("slug")?,
        title: get("title")?,
        subtitle: parsed["subtitle"].as_str().map(str::to_string),
        markdown: get("markdown")?,
        svg: extract_svg(&get("svg")?)?,
    })
}

/// Pull the first balanced {...} object out of a response that may carry
/// markdown fences or chatter around it.
fn extract_json(text: &str) -> Result<&str, String> {
    let start = text.find('{').ok_or("no JSON object in response")?;
    let mut depth = 0usize;
    for (i, c) in text.char_indices().skip_while(|(i, _)| *i < start) {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(&text[start..=i]);
                }
            }
            _ => {}
        }
    }
    Err("unbalanced JSON in response".into())
}

fn extract_svg(text: &str) -> Result<String, String> {
    let start = text.find("<svg").ok_or("no <svg> in draft")?;
    let end = text.rfind("</svg>").ok_or("unclosed <svg> in draft")?;
    Ok(text[start..end + "</svg>".len()].to_string())
}

fn valid_slug(slug: &str) -> Result<&str, String> {
    if slug.len() >= 3
        && slug.len() <= 80
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        Ok(slug)
    } else {
        Err(format!("bad slug from writer: {slug:?}"))
    }
}

fn rasterize(svg: &str, out: &Path) -> Result<(), String> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default())
        .map_err(|e| format!("svg parse: {e}"))?;
    let size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width() * 2, size.height() * 2)
        .ok_or("pixmap alloc failed")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(2.0, 2.0),
        &mut pixmap.as_mut(),
    );
    pixmap.save_png(out).map_err(|e| format!("png: {e}"))
}
