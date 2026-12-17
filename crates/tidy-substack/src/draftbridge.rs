//! DraftBridge: immutable, verifiable local editorial packets.
//! No network client, account credential, or publication capability.
use pulldown_cmark::{Options, Parser, html};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    fs, io,
    path::{Path, PathBuf},
};

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const MAX_BODY: usize = 2 * 1024 * 1024;
const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub issue_id: String,
    pub title: String,
    pub subtitle: String,
    pub author: String,
    pub body_markdown: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    PreparedLocally,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub issue_id: String,
    pub revision: String,
    pub title: String,
    pub subtitle: String,
    pub author: String,
    pub body_sha256: String,
    pub html_sha256: String,
    pub delivery_status: DeliveryStatus,
    pub remote_draft_id: Option<String>,
    pub remote_draft_verified: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Receipt {
    pub manifest: Manifest,
    pub packet_path: PathBuf,
    pub reused_existing: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Handoff {
    pub receipt: Receipt,
    pub body_markdown: String,
    pub body_html: String,
    pub manual_steps: Vec<String>,
}

/// This port intentionally cannot publish or send a newsletter.
pub trait DraftOutbox {
    fn prepare(&self, draft: &Draft) -> Result<Receipt>;
    fn get(&self, issue_id: &str, revision: &str) -> Result<Receipt>;
    fn list(&self) -> Result<Vec<Receipt>>;
    fn handoff(&self, issue_id: &str, revision: &str) -> Result<Handoff>;
}

#[derive(Clone, Debug)]
pub struct FileOutbox {
    root: PathBuf,
}

fn invalid(message: &str) -> Box<dyn Error + Send + Sync> {
    io::Error::new(io::ErrorKind::InvalidData, message).into()
}

fn validate_issue(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        || !id.as_bytes()[0].is_ascii_alphanumeric()
    {
        return Err(invalid(
            "issue_id must be 1–64 lowercase ASCII letters, digits, hyphens or underscores, beginning with a letter or digit",
        ));
    }
    // Reserve DOS device basenames for Windows compatibility.
    if matches!(id, "con" | "prn" | "aux" | "nul")
        || (id.len() == 4
            && (id.starts_with("com") || id.starts_with("lpt"))
            && id.as_bytes()[3].is_ascii_digit())
    {
        return Err(invalid("issue_id is a reserved Windows device name"));
    }
    Ok(())
}

fn validate_revision(revision: &str) -> Result<()> {
    if revision.len() != 64
        || !revision
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid("revision must be a lowercase SHA-256 hex digest"));
    }
    Ok(())
}

impl Draft {
    pub fn validate(&self) -> Result<()> {
        validate_issue(&self.issue_id)?;
        for (name, value, limit) in [
            ("title", &self.title, 512usize),
            ("subtitle", &self.subtitle, 2048),
            ("author", &self.author, 512),
        ] {
            if value.len() > limit
                || (name != "subtitle" && value.trim().is_empty())
                || value.chars().any(char::is_control)
            {
                return Err(invalid(&format!(
                    "invalid {name}: use a single line within {limit} bytes"
                )));
            }
        }
        if self.body_markdown.trim().is_empty() || self.body_markdown.len() > MAX_BODY {
            return Err(invalid("body_markdown must be nonempty and at most 2 MiB"));
        }
        if self.body_markdown.contains('\0') {
            return Err(invalid("body_markdown contains a NUL"));
        }
        Ok(())
    }
}

fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub fn render_body(markdown: &str) -> String {
    let mut rendered = String::new();
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_FOOTNOTES;
    html::push_html(&mut rendered, Parser::new_ext(markdown, options));
    // Strip active HTML, scriptable URLs, and remote image loads. Images remain
    // in original Markdown and can be manually reviewed and inserted by editor.
    let mut cleaner = ammonia::Builder::default();
    cleaner.rm_tags(["img"]);
    cleaner.clean(&rendered).to_string()
}

fn manifest_for(draft: &Draft) -> Result<(Manifest, String)> {
    draft.validate()?;
    let html = render_body(&draft.body_markdown);
    let revision = digest(&serde_json::to_vec(&(SCHEMA_VERSION, draft))?);
    let manifest = Manifest {
        schema_version: SCHEMA_VERSION,
        issue_id: draft.issue_id.clone(),
        revision,
        title: draft.title.clone(),
        subtitle: draft.subtitle.clone(),
        author: draft.author.clone(),
        body_sha256: digest(draft.body_markdown.as_bytes()),
        html_sha256: digest(html.as_bytes()),
        delivery_status: DeliveryStatus::PreparedLocally,
        remote_draft_id: None,
        remote_draft_verified: false,
    };
    Ok((manifest, html))
}

fn ensure_directory(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(invalid("expected ordinary directory, not symlink"));
    }
    Ok(())
}

fn read_regular(path: &Path) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() > (MAX_BODY as u64 * 8)
    {
        return Err(invalid("unexpected file type or oversized packet file"));
    }
    Ok(fs::read(path)?)
}

impl FileOutbox {
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        fs::create_dir_all(root.as_ref())?;
        ensure_directory(root.as_ref())?;
        Ok(Self {
            root: fs::canonicalize(root)?,
        })
    }

    fn packet_path(&self, issue: &str, revision: &str) -> Result<PathBuf> {
        validate_issue(issue)?;
        validate_revision(revision)?;
        let issue_dir = self.root.join(issue);
        ensure_directory(&issue_dir)?;
        let path = issue_dir.join(revision);
        ensure_directory(&path)?;
        Ok(path)
    }

    fn verified_receipt(&self, issue: &str, revision: &str, reused: bool) -> Result<Receipt> {
        let dir = self.packet_path(issue, revision)?;
        let draft: Draft = serde_json::from_slice(&read_regular(&dir.join("draft.json"))?)?;
        let stored: Manifest = serde_json::from_slice(&read_regular(&dir.join("manifest.json"))?)?;
        let (expected, expected_html) = manifest_for(&draft)?;
        if stored != expected || stored.issue_id != issue || stored.revision != revision {
            return Err(invalid("packet metadata or revision integrity mismatch"));
        }
        if read_regular(&dir.join("body.md"))? != draft.body_markdown.as_bytes()
            || read_regular(&dir.join("body.html"))? != expected_html.as_bytes()
            || read_regular(&dir.join("title.txt"))? != draft.title.as_bytes()
            || read_regular(&dir.join("subtitle.txt"))? != draft.subtitle.as_bytes()
            || read_regular(&dir.join("author.txt"))? != draft.author.as_bytes()
        {
            return Err(invalid("packet content integrity mismatch"));
        }
        Ok(Receipt {
            manifest: stored,
            packet_path: dir,
            reused_existing: reused,
        })
    }
}

impl DraftOutbox for FileOutbox {
    fn prepare(&self, draft: &Draft) -> Result<Receipt> {
        let (manifest, html) = manifest_for(draft)?;
        let issue_dir = self.root.join(&draft.issue_id);
        fs::create_dir_all(&issue_dir)?;
        ensure_directory(&issue_dir)?;
        let final_dir = issue_dir.join(&manifest.revision);
        if final_dir.exists() {
            return self.get(&draft.issue_id, &manifest.revision);
        }
        let stage = tempfile::Builder::new()
            .prefix(".staging-")
            .tempdir_in(&issue_dir)?;
        let p = stage.path();
        fs::write(p.join("draft.json"), serde_json::to_vec_pretty(draft)?)?;
        fs::write(
            p.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        fs::write(p.join("body.md"), &draft.body_markdown)?;
        fs::write(p.join("body.html"), html)?;
        fs::write(p.join("title.txt"), &draft.title)?;
        fs::write(p.join("subtitle.txt"), &draft.subtitle)?;
        fs::write(p.join("author.txt"), &draft.author)?;
        // Packet is complete before rename; readers never see a partial revision.
        // Existing populated directories cannot be replaced by this rename.
        if let Err(err) = fs::rename(p, &final_dir) {
            if final_dir.exists() {
                return self.get(&draft.issue_id, &manifest.revision);
            }
            return Err(err.into());
        }
        self.verified_receipt(&draft.issue_id, &manifest.revision, false)
    }

    fn get(&self, issue_id: &str, revision: &str) -> Result<Receipt> {
        self.verified_receipt(issue_id, revision, true)
    }

    fn handoff(&self, issue_id: &str, revision: &str) -> Result<Handoff> {
        let receipt = self.get(issue_id, revision)?;
        let body_markdown = String::from_utf8(read_regular(&receipt.packet_path.join("body.md"))?)?;
        let body_html = String::from_utf8(read_regular(&receipt.packet_path.join("body.html"))?)?;
        // Check content read for handoff again against the verified manifest.
        if digest(body_markdown.as_bytes()) != receipt.manifest.body_sha256
            || digest(body_html.as_bytes()) != receipt.manifest.html_sha256
        {
            return Err(invalid("packet changed during handoff"));
        }
        Ok(Handoff {
            receipt,
            body_markdown,
            body_html,
            manual_steps: vec![
                "Open your authorized publication's normal Substack editor.".into(),
                "Enter the title and subtitle, then copy the rendered body.".into(),
                "Verify formatting and the unpublished draft in the Posts > Drafts list.".into(),
                "Do not publish or send email until the editor authorizes it.".into(),
            ],
        })
    }

    fn list(&self) -> Result<Vec<Receipt>> {
        let mut result = Vec::new();
        for issue in fs::read_dir(&self.root)? {
            let issue = issue?;
            if !issue.file_type()?.is_dir() {
                continue;
            }
            let issue_id = issue.file_name().to_string_lossy().into_owned();
            if validate_issue(&issue_id).is_err() {
                continue;
            }
            for revision in fs::read_dir(issue.path())? {
                let revision = revision?;
                if !revision.file_type()?.is_dir() {
                    continue;
                }
                let rev = revision.file_name().to_string_lossy().into_owned();
                if validate_revision(&rev).is_err() {
                    continue;
                }
                result.push(self.get(&issue_id, &rev)?);
            }
        }
        result.sort_by(|a, b| {
            (&a.manifest.issue_id, &a.manifest.revision)
                .cmp(&(&b.manifest.issue_id, &b.manifest.revision))
        });
        Ok(result)
    }
}
