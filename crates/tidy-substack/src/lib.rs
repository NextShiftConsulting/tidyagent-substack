//! `tidy-substack` — engine crate for the `tidyagent-substack` cookbook.
//!
//! Talks to Substack's internal JSON API with a session cookie supplied
//! by the launcher's credential gateway
//! (`r-swarm-auth run --env ... -- tidy-<recipe>`). It never reads a
//! credential store itself; every secret arrives via the child-process
//! environment.
//!
//! Contract source: the observed `AnthonyDavidAdams/substack-api-reference`
//! wire format (drafts / publish / scheduled_release / image), corroborated
//! by conorbronsdon/substack-mcp and ma2za/python-substack. Undocumented API:
//! endpoints can change without notice — all wire shapes live in this crate.
//!
//! Auth: the `connect.sid` cookie value via `SUBSTACK_SESSION_TOKEN`, sent
//! verbatim (it arrives `s%3A...`-encoded) as both `connect.sid` and
//! `substack.sid` per the community-connector convention. Custom-domain
//! publications may need a session issued on that domain — a 403 with
//! Cloudflare HTML means the edge rejected us, not that the payload is
//! wrong. A browser User-Agent is required; Node defaults get Cloudflare
//! 403s.

use std::process::ExitCode;

use reqwest::blocking::Client;
use reqwest::header::{
    ACCEPT, CONTENT_TYPE, COOKIE, HeaderMap, HeaderValue, ORIGIN, REFERER, USER_AGENT,
};
use serde_json::{Value, json};

pub mod prose;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Error codes use the `<program>/<problem>` namespace. The user-facing
/// next action follows the error groups in the TidyAgents glossary §6.
#[derive(Debug, thiserror::Error)]
pub enum SubstackError {
    /// `tidy-substack/config` — Fix the settings.
    #[error("config: {0}")]
    Config(String),

    /// `tidy-substack/http` — Try again later (transport failure).
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),

    /// `tidy-substack/api` — group depends on the HTTP status.
    #[error("api {status}: {body}")]
    Api { status: u16, body: String },
}

impl SubstackError {
    /// Namespaced error code for records and logs.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Config(_) => "tidy-substack/config",
            Self::Http(_) => "tidy-substack/http",
            Self::Api { .. } => "tidy-substack/api",
        }
    }

    /// Glossary §6 error group: the user's next action.
    pub fn group(&self) -> &'static str {
        match self {
            Self::Config(_) => "fix_the_settings",
            Self::Http(_) => "try_again_later",
            Self::Api { status, .. } => match status {
                401 | 403 => "ask_for_permission",
                404 | 400 | 422 => "fix_the_input",
                429 | 500 | 502 | 503 => "try_again_later",
                _ => "report_a_bug",
            },
        }
    }

    /// Process exit code, consistent with sysexits where one fits.
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::Config(_) => ExitCode::from(64),
            Self::Http(_) => ExitCode::from(69),
            Self::Api { status, .. } => ExitCode::from(match status {
                401 | 403 => 77,
                404 => 66,
                429 => 75,
                _ => 70,
            }),
        }
    }
}

pub struct SubstackClient {
    http: Client,
    /// Publication host, e.g. `https://your.pub` or `your.substack.com`.
    pub_url: String,
    /// Whether a session cookie was supplied.
    authed: bool,
}

impl SubstackClient {
    /// Reads `SUBSTACK_PUBLICATION_URL` (required) and
    /// `SUBSTACK_SESSION_TOKEN` (optional — public surfaces like the
    /// archive work without it) from the environment populated by
    /// `r-swarm-auth` at launch.
    pub fn from_env() -> Result<Self, SubstackError> {
        let pub_url = std::env::var("SUBSTACK_PUBLICATION_URL")
            .map_err(|_| SubstackError::Config("SUBSTACK_PUBLICATION_URL not set".into()))?;
        let pub_url = pub_url.trim_end_matches('/').to_string();

        let mut h = HeaderMap::new();
        h.insert(USER_AGENT, HeaderValue::from_static(UA));
        h.insert(ACCEPT, HeaderValue::from_static("application/json"));
        h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        // Session is optional: public surfaces (archive) work without it.
        let mut authed = false;
        if let Ok(token) = std::env::var("SUBSTACK_SESSION_TOKEN") {
            h.insert(
                COOKIE,
                HeaderValue::from_str(&format!("connect.sid={token}; substack.sid={token}"))
                    .map_err(|_| {
                        SubstackError::Config("SUBSTACK_SESSION_TOKEN not header-safe".into())
                    })?,
            );
            authed = true;
        }
        if let Ok(v) = HeaderValue::from_str(&pub_url) {
            h.insert(REFERER, v.clone());
            h.insert(ORIGIN, v);
        }

        let http = Client::builder()
            .default_headers(h)
            .timeout(std::time::Duration::from_secs(30))
            .build()?;
        Ok(Self {
            http,
            pub_url,
            authed,
        })
    }

    /// Authed surfaces error early with a config message rather than a
    /// raw 401 from the wire.
    fn require_auth(&self) -> Result<(), SubstackError> {
        if self.authed {
            Ok(())
        } else {
            Err(SubstackError::Config(
                "SUBSTACK_SESSION_TOKEN not set (read-only mode)".into(),
            ))
        }
    }

    fn get(&self, url: &str) -> Result<Value, SubstackError> {
        let res = self.http.get(url).send()?;
        let status = res.status();
        let body = res.text().unwrap_or_default();
        if !status.is_success() {
            return Err(SubstackError::Api {
                status: status.as_u16(),
                body: truncate(&body, 2000),
            });
        }
        Ok(serde_json::from_str(&body).unwrap_or_else(|_| json!({"raw": body})))
    }

    fn send(&self, method: &str, url: &str, body: &Value) -> Result<Value, SubstackError> {
        let req = match method {
            "POST" => self.http.post(url),
            "PUT" => self.http.put(url),
            "DELETE" => self.http.delete(url),
            _ => unreachable!(),
        };
        let res = req.json(body).send()?;
        let status = res.status();
        let text = res.text().unwrap_or_default();
        if !status.is_success() {
            return Err(SubstackError::Api {
                status: status.as_u16(),
                body: truncate(&text, 2000),
            });
        }
        Ok(serde_json::from_str(&text).unwrap_or_else(|_| json!({"raw": text})))
    }

    /// `GET substack.com/api/v1/user/profile/self` — proves the session and
    /// yields `id` (user id) and per-publication `publicationUsers[].id`.
    pub fn check_access(&self) -> Result<Value, SubstackError> {
        self.require_auth()?;
        self.get("https://substack.com/api/v1/user/profile/self")
    }

    /// Public archive — unauthenticated surface, used for confirm-after-publish.
    /// The API rejects `offset`/`page`/`before_date`; `limit` caps near 25.
    /// Full crawls use `sitemap.xml`, not this endpoint.
    pub fn list_posts(&self, limit: u32, audience: Option<&str>) -> Result<Value, SubstackError> {
        let mut url = format!("{}/api/v1/archive?sort=new&limit={}", self.pub_url, limit);
        if let Some(a) = audience {
            url.push_str(&format!("&audience={a}"));
        }
        self.get(&url)
    }

    pub fn list_drafts(&self, limit: u32) -> Result<Value, SubstackError> {
        self.require_auth()?;
        self.get(&format!("{}/api/v1/drafts?limit={}", self.pub_url, limit))
    }

    pub fn read_draft(&self, id: u64) -> Result<Value, SubstackError> {
        self.require_auth()?;
        self.get(&format!("{}/api/v1/drafts/{id}", self.pub_url))
    }

    /// `POST /api/v1/drafts`. `draft_bylines` requires the profile ids; we
    /// resolve them live so the tool needs no stored user id.
    /// `draft_body` accepts HTML or block JSON; we send the ProseMirror
    /// doc string so paywall breaks and widgets remain possible.
    pub fn draft_create(
        &self,
        title: &str,
        subtitle: Option<&str>,
        doc: &Value,
        audience: &str,
    ) -> Result<Value, SubstackError> {
        self.require_auth()?;
        let bylines = self.bylines()?;
        let payload = json!({
            "type": "newsletter",
            "draft_title": title,
            "draft_subtitle": subtitle.unwrap_or(""),
            "draft_body": doc.to_string(),
            "draft_bylines": bylines,
            "audience": audience,
            "write_comment_permissions": "everyone",
            "section_id": null,
        });
        self.send("POST", &format!("{}/api/v1/drafts", self.pub_url), &payload)
    }

    /// `PUT /api/v1/drafts/{id}` — full-document replace. There is no
    /// partial-edit API; the whole payload rides every update.
    pub fn draft_update(
        &self,
        id: u64,
        title: &str,
        subtitle: Option<&str>,
        doc: &Value,
        audience: &str,
    ) -> Result<Value, SubstackError> {
        self.require_auth()?;
        let bylines = self.bylines()?;
        let payload = json!({
            "type": "newsletter",
            "draft_title": title,
            "draft_subtitle": subtitle.unwrap_or(""),
            "draft_body": doc.to_string(),
            "draft_bylines": bylines,
            "audience": audience,
            "write_comment_permissions": "everyone",
            "section_id": null,
        });
        self.send(
            "PUT",
            &format!("{}/api/v1/drafts/{id}", self.pub_url),
            &payload,
        )
    }

    pub fn draft_delete(&self, id: u64) -> Result<Value, SubstackError> {
        self.require_auth()?;
        self.send(
            "DELETE",
            &format!("{}/api/v1/drafts/{id}", self.pub_url),
            &json!({}),
        )
    }

    /// `POST /api/v1/image` — JSON body `{image: "data:<mime>;base64,<..>"}`.
    /// Multipart is NOT accepted (400). Returns the substackcdn URL to
    /// reference from `captionedImage.src` in the doc.
    pub fn image_upload(&self, path: &str) -> Result<Value, SubstackError> {
        self.require_auth()?;
        use base64::Engine;
        let bytes =
            std::fs::read(path).map_err(|e| SubstackError::Config(format!("read {path}: {e}")))?;
        let mime = match path
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_lowercase()
            .as_str()
        {
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            _ => "image/png",
        };
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        self.send(
            "POST",
            &format!("{}/api/v1/image", self.pub_url),
            &json!({"image": format!("data:{mime};base64,{b64}")}),
        )
    }

    /// `POST substack.com/api/v1/comment/feed` — create a Note. `doc` gets
    /// the Notes schema wrapper (`attrs.schemaVersion`). POST-only; the
    /// read path for Notes is `/api/v1/reader/feed/profile/{user_id}`.
    pub fn note_create(&self, doc: &Value) -> Result<Value, SubstackError> {
        self.require_auth()?;
        let mut body_json = doc.clone();
        body_json["attrs"] = json!({"schemaVersion": "v1", "title": null});
        self.send(
            "POST",
            "https://substack.com/api/v1/comment/feed",
            &json!({"bodyJson": body_json, "replyMinimumRole": "everyone"}),
        )
    }

    /// `POST /api/v1/subscriber-stats` — publication subscriber list/stats.
    /// POST not GET; paginated via {limit, offset}.
    pub fn subscriber_stats(&self, limit: u32, offset: u32) -> Result<Value, SubstackError> {
        self.require_auth()?;
        self.send(
            "POST",
            &format!("{}/api/v1/subscriber-stats", self.pub_url),
            &json!({
                "filters": {"order_by_desc_nulls_last": "subscription_created_at"},
                "limit": limit,
                "offset": offset,
            }),
        )
    }

    /// `GET /api/v1/drafts/{id}/prepublish` — Substack's own pre-flight
    /// check: returns `{errors, suggestions}`. No side effects.
    pub fn check_draft(&self, id: u64) -> Result<Value, SubstackError> {
        self.require_auth()?;
        self.get(&format!("{}/api/v1/drafts/{id}/prepublish", self.pub_url))
    }

    /// `PUT /api/v1/drafts/{id}/publish` — `send=true` emails the list
    /// immediately and irreversibly; `send=false` is web-only publish.
    /// No dedupe, no undo: a retried call can double-send.
    pub fn draft_publish(&self, id: u64, send: bool) -> Result<Value, SubstackError> {
        self.require_auth()?;
        self.send(
            "PUT",
            &format!("{}/api/v1/drafts/{id}/publish", self.pub_url),
            &json!({"send": send, "share_automatically": false}),
        )
    }

    /// `POST /api/v1/drafts/{id}/scheduled_release` — Substack itself ships
    /// the post at `trigger_at` (ISO-8601); the agent never touches `send`.
    /// The field MUST be `trigger_at`, and `post_audience` is required.
    /// Prefer this over `draft_publish` as the default ship path.
    pub fn draft_schedule(
        &self,
        id: u64,
        trigger_at: &str,
        audience: &str,
    ) -> Result<Value, SubstackError> {
        self.require_auth()?;
        self.send(
            "POST",
            &format!("{}/api/v1/drafts/{id}/scheduled_release", self.pub_url),
            &json!({"trigger_at": trigger_at, "post_audience": audience}),
        )
    }

    /// `DELETE /api/v1/drafts/{id}/scheduled_release` — cancels a pending
    /// scheduled release.
    pub fn draft_unschedule(&self, id: u64) -> Result<Value, SubstackError> {
        self.require_auth()?;
        self.send(
            "DELETE",
            &format!("{}/api/v1/drafts/{id}/scheduled_release", self.pub_url),
            &json!({}),
        )
    }

    /// Resolve `draft_bylines` from the live profile. Falls back to
    /// `{id}`-only when no publicationUser matches the publication host.
    fn bylines(&self) -> Result<Value, SubstackError> {
        let me = self.check_access()?;
        let user_id = me.get("id").and_then(Value::as_u64).ok_or_else(|| {
            SubstackError::Config("profile/self: no user id (session invalid?)".into())
        })?;
        let host = host_of(&self.pub_url);
        let pub_user = me
            .get("publicationUsers")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter().find(|pu| {
                    pu.get("publication")
                        .and_then(|p| p.get("subdomain").or_else(|| p.get("custom_domain")))
                        .and_then(Value::as_str)
                        .is_some_and(|d| host.contains(d))
                })
            })
            .and_then(|pu| pu.get("id"))
            .and_then(Value::as_u64);
        Ok(match pub_user {
            Some(pu) => json!([{"id": user_id, "publicationUserId": pu}]),
            None => json!([{"id": user_id}]),
        })
    }
}

fn host_of(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string()
}

fn truncate(s: &str, n: usize) -> String {
    if s.len() > n {
        format!("{}…[truncated {}B]", &s[..n], s.len())
    } else {
        s.to_string()
    }
}
