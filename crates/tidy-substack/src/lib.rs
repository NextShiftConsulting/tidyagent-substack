//! Rust Substack cookbook engine. Credentials arrive via the TidyAgent
//! launch boundary; the HTTP client owns a fresh, in-memory session.
//! No browser-cookie imports, session files, or automatic retries.
//! The community login/draft wire format is unofficial and may change.
//! A denied login, redirect, challenge, or unverified publication stops execution.

use std::process::ExitCode;

use reqwest::Url;
use reqwest::blocking::{Client, Response};
use serde_json::{Value, json};

pub mod draftbridge;
pub mod prose;

/// Domain tag — disambiguates same-named recipes across cookbooks.
/// Emitted by `tidy-check-substack` so the caller knows which
/// implementation answered.
pub const DOMAIN: &str = "substack";

/// Every environment variable this cookbook reads — the runtime form of
/// the greppable credential surface (see tidyagent/docs/ADDING-A-RECIPE.md).
pub const ENV_VARS: &[&str] = &[
    "SUBSTACK_EMAIL",
    "SUBSTACK_PASSWORD",
    "SUBSTACK_PUBLICATION_URL",
    "TIDY_SUBSTACK_API",
];

/// The shared probe contract. Every cookbook's `tidy-check-<domain>`
/// emits this exact string, which makes the rule "same name ⇒ same
/// contract" machine-checkable across cookbooks.
pub const PROBE_CONTRACT: &str = "prove-credential-name-identity";

/// Error codes use the `<program>/<problem>` namespace. The user-facing
/// next action follows the error groups in the TidyAgents glossary §6.
#[derive(Debug, thiserror::Error)]
pub enum SubstackError {
    /// `tidy-substack/config` — Fix the settings.
    #[error("config: {0}")]
    Config(String),

    /// `tidy-substack/http` — Try again later (transport failure).
    #[error("http: transport failure; no automatic retry")]
    Http(#[from] reqwest::Error),

    /// An attempted write needs reconciliation, never a blind retry.
    #[error("draft write outcome unverified; reconcile publication drafts ({0})")]
    Reconcile(String),

    /// Denied or unverified login/publication or unauthorized operation.
    #[error("permission: {0}")]
    Permission(&'static str),

    /// `tidy-substack/api` — group depends on the HTTP status.
    #[error("api {status}: {body}")]
    Api { status: u16, body: String },
}

impl SubstackError {
    /// Namespaced error code for records and logs.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Config(_) => "tidy-substack/config",
            Self::Permission(_) => "tidy-substack/permission",
            Self::Reconcile(_) => "tidy-substack/reconcile",
            Self::Http(_) => "tidy-substack/http",
            Self::Api { .. } => "tidy-substack/api",
        }
    }

    /// Glossary §6 error group: the user's next action.
    pub fn group(&self) -> &'static str {
        match self {
            Self::Config(_) => "fix_the_settings",
            Self::Permission(_) => "ask_for_permission",
            Self::Reconcile(_) => "check_what_happened",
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
            Self::Permission(_) => ExitCode::from(77),
            Self::Reconcile(_) => ExitCode::from(74),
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

const API_ROOT: &str = "https://substack.com";

/// A publication membership confirmed by the server in this launch.
#[derive(Clone)]
struct DraftScope {
    user_id: u64,
    publication_user_id: u64,
    publication_id: u64,
}

/// An HTTPS origin, with no embedded credentials, path, or query.
fn publication_origin(raw: &str, test: bool) -> Result<Url, SubstackError> {
    let url =
        Url::parse(raw).map_err(|_| SubstackError::Config("invalid publication URL".into()))?;
    if (!test && url.scheme() != "https")
        || !matches!(url.scheme(), "https" | "http")
        || url.host_str().is_none()
        || (!test && url.port().is_some())
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(SubstackError::Config(
            "expected a publication origin".into(),
        ));
    }
    Ok(url)
}

fn json_response(res: Response) -> Result<Value, SubstackError> {
    let status = res.status();
    if !status.is_success() {
        if status.is_redirection() || matches!(status.as_u16(), 401 | 403) {
            return Err(SubstackError::Permission(
                "access denied or interactive sign-in required",
            ));
        }
        return Err(SubstackError::Api {
            status: status.as_u16(),
            body: "response body withheld".into(),
        });
    }
    res.json()
        .map_err(|_| SubstackError::Permission("response was not verified JSON; stop and review"))
}

/// Exact membership matching; no substring host match or fallback to a
/// different publication. Custom-domain sessions must work on their own.
fn bind_scope(profile: &Value, origin: &Url) -> Result<DraftScope, SubstackError> {
    let denied = || SubstackError::Permission("publication membership not verified");
    let user_id = profile
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(denied)?;
    let host = origin.host_str().ok_or_else(denied)?;
    let users = profile
        .get("publicationUsers")
        .and_then(Value::as_array)
        .ok_or_else(denied)?;
    let matches = users.iter().filter(|member| {
        let publication = &member["publication"];
        let custom = publication["custom_domain"].as_str();
        let subdomain = publication["subdomain"].as_str();
        custom.is_some_and(|domain| domain.eq_ignore_ascii_case(host))
            || subdomain
                .is_some_and(|name| format!("{name}.substack.com").eq_ignore_ascii_case(host))
    });
    let mut matches = matches;
    let member = matches.next().ok_or_else(denied)?;
    if matches.next().is_some() {
        return Err(denied());
    }
    Ok(DraftScope {
        user_id,
        publication_user_id: member["id"].as_u64().ok_or_else(denied)?,
        publication_id: member["publication"]["id"].as_u64().ok_or_else(denied)?,
    })
}

pub struct SubstackClient {
    http: Client,
    /// Exact, verified publication origin.
    pub_url: String,
    scope: Option<DraftScope>,
}

impl SubstackClient {
    /// The cookbook reads only values injected by the credential launcher.
    /// A fully absent email/password pair permits public reads only.
    pub fn from_env() -> Result<Self, SubstackError> {
        let pub_url = std::env::var("SUBSTACK_PUBLICATION_URL")
            .map_err(|_| SubstackError::Config("SUBSTACK_PUBLICATION_URL not set".into()))?;
        let origin = publication_origin(&pub_url, false)?;
        if std::env::var_os("TIDY_SUBSTACK_API").is_some() {
            return Err(SubstackError::Config(
                "test API override is disabled in production".into(),
            ));
        }
        let email = std::env::var("SUBSTACK_EMAIL").ok();
        let password = std::env::var("SUBSTACK_PASSWORD").ok();
        let credentials = match (email.as_deref(), password.as_deref()) {
            (None, None) => None,
            (Some(e), Some(p)) if !e.trim().is_empty() && !p.is_empty() => Some((e, p)),
            _ => {
                return Err(SubstackError::Permission(
                    "email and password must both be present",
                ));
            }
        };
        Self::connect(credentials, origin, API_ROOT, false)
    }

    /// The explicit connection seam is private; tests use a loopback server.
    /// Passwords go to the issuer only; redirects are disabled.
    fn connect(
        credentials: Option<(&str, &str)>,
        origin: Url,
        issuer: &str,
        test: bool,
    ) -> Result<Self, SubstackError> {
        let http = Client::builder()
            .cookie_store(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(30))
            .user_agent(concat!("tidy-substack/", env!("CARGO_PKG_VERSION")))
            .https_only(!test)
            .build()?;
        let scope = if let Some((email, password)) = credentials {
            // Reference: python-substack's normal email/password login.
            // Do not supply fabricated verification tokens or retry failures.
            let res = http
                .post(format!("{issuer}/api/v1/login"))
                .json(
                    &json!({"email": email, "password": password, "for_pub": "", "redirect": "/"}),
                )
                .send()?;
            let login = json_response(res)?;
            if login.get("error").is_some_and(|v| !v.is_null())
                || login.get("success") == Some(&Value::Bool(false))
                || login.get("captcha_required") == Some(&Value::Bool(true))
                || login.get("verification_required") == Some(&Value::Bool(true))
            {
                return Err(SubstackError::Permission("login needs human review"));
            }
            let profile = json_response(
                http.get(format!("{issuer}/api/v1/user/profile/self"))
                    .send()?,
            )?;
            Some(bind_scope(&profile, &origin)?)
        } else {
            None
        };
        Ok(Self {
            http,
            pub_url: origin.as_str().trim_end_matches('/').to_owned(),
            scope,
        })
    }

    fn require_auth(&self) -> Result<(), SubstackError> {
        if self.scope.is_some() {
            Ok(())
        } else {
            Err(SubstackError::Permission(
                "no verified publication session (read-only mode)",
            ))
        }
    }

    fn get(&self, url: &str) -> Result<Value, SubstackError> {
        json_response(self.http.get(url).send()?)
    }

    /// Password-authenticated sessions are draft-only. The server's own
    /// account session may be broader, so enforce this allowlist locally.
    fn send(&self, method: &str, url: &str, body: &Value) -> Result<Value, SubstackError> {
        self.require_auth()?;
        let base = format!("{}/api/v1/drafts", self.pub_url);
        let create = method == "POST" && url == base;
        let update = method == "PUT"
            && url
                .strip_prefix(&format!("{base}/"))
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()));
        if !(create || update) {
            return Err(SubstackError::Permission(
                "operation outside draft-only session",
            ));
        }
        let req = if create {
            self.http.post(url)
        } else {
            self.http.put(url)
        };
        json_response(req.json(body).send()?)
    }

    /// Redacted proof of verified publication membership from this session.
    pub fn check_access(&self) -> Result<Value, SubstackError> {
        let scope = self
            .scope
            .as_ref()
            .ok_or(SubstackError::Permission("no verified publication session"))?;
        Ok(json!({
            "user": {"id": scope.user_id},
            "publicationUser": {"id": scope.publication_user_id},
            "publication_id": scope.publication_id,
            "scope": "draft_only",
        }))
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
        let created = self
            .send("POST", &format!("{}/api/v1/drafts", self.pub_url), &payload)
            .map_err(|error| match error {
                SubstackError::Permission(_) => error,
                _ => SubstackError::Reconcile("creation response unavailable".into()),
            })?;
        let id = created["id"]
            .as_u64()
            .or_else(|| created["draft"]["id"].as_u64())
            .ok_or_else(|| SubstackError::Reconcile("draft ID unavailable".into()))?;
        self.verify_written_draft(id, title, doc)
    }

    /// Verify the ID and editor payload at the draft endpoint without retry.
    fn verify_written_draft(
        &self,
        id: u64,
        title: &str,
        doc: &Value,
    ) -> Result<Value, SubstackError> {
        let failed = || SubstackError::Reconcile(format!("draft ID {id}"));
        let result = self.read_draft(id).map_err(|_| failed())?;
        let draft = result.get("draft").unwrap_or(&result);
        let body = draft.get("draft_body").ok_or_else(failed)?;
        let observed = match body {
            Value::String(s) => serde_json::from_str::<Value>(s).map_err(|_| failed())?,
            other => other.clone(),
        };
        if draft["id"].as_u64() != Some(id)
            || draft["draft_title"].as_str() != Some(title)
            || observed != *doc
            || draft
                .get("published_at")
                .is_some_and(|value| !value.is_null())
            || draft
                .get("scheduled_release")
                .is_some_and(|value| !value.is_null())
            || draft.get("is_published") == Some(&Value::Bool(true))
        {
            return Err(failed());
        }
        Ok(json!({
            "id": id,
            "delivery_status": "remote_draft_readback_verified",
            "remote_draft_verified": true,
            "draft": draft,
        }))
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
        .map_err(|error| match error {
            SubstackError::Permission(_) => error,
            _ => SubstackError::Reconcile(format!("draft ID {id}")),
        })?;
        self.verify_written_draft(id, title, doc)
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
            &format!("{API_ROOT}/api/v1/comment/feed"),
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

    /// Only the membership selected at session establishment can be used.
    fn bylines(&self) -> Result<Value, SubstackError> {
        let scope = self
            .scope
            .as_ref()
            .ok_or(SubstackError::Permission("no verified publication session"))?;
        Ok(json!([{"id": scope.user_id, "publicationUserId": scope.publication_user_id}]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    type Route = (&'static str, u16, &'static str, &'static str);

    struct Stub {
        base: String,
        seen: mpsc::Receiver<String>,
    }

    impl Stub {
        fn start(routes: Vec<Route>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let (tx, seen) = mpsc::channel();
            std::thread::spawn(move || {
                for (path, status, headers, body) in routes {
                    let (stream, _) = listener.accept().unwrap();
                    stream
                        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                        .unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut request = String::new();
                    let mut size = 0usize;
                    loop {
                        let mut line = String::new();
                        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                        let line = line.trim();
                        if line.is_empty() {
                            break;
                        }
                        if let Some(value) =
                            line.to_ascii_lowercase().strip_prefix("content-length: ")
                        {
                            size = value.parse().unwrap();
                        }
                        request.push_str(line);
                        request.push(' ');
                    }
                    let mut bytes = vec![0; size];
                    reader.read_exact(&mut bytes).unwrap();
                    request.push_str(&String::from_utf8_lossy(&bytes));
                    assert!(request.starts_with(path));
                    tx.send(request).unwrap();
                    let mut stream = reader.into_inner();
                    let response = format!(
                        "HTTP/1.1 {status} OK\r\ncontent-type: application/json\r\nconnection: close\r\n{headers}content-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(response.as_bytes()).unwrap();
                }
            });
            Self { base, seen }
        }

        fn login(&self) -> Result<SubstackClient, SubstackError> {
            SubstackClient::connect(
                Some(("fixture@example.test", "fixture-not-a-real-password")),
                publication_origin(&self.base, true).unwrap(),
                &self.base,
                true,
            )
        }
    }

    const LOGIN: Route = (
        "POST /api/v1/login ",
        200,
        "set-cookie: fixture_session=server-issued; Path=/; HttpOnly\r\n",
        r#"{"success":true}"#,
    );
    const PROFILE: Route = (
        "GET /api/v1/user/profile/self ",
        200,
        "",
        r#"{"id":42,"publicationUsers":[{"id":77,"publication":{"id":10,"custom_domain":"127.0.0.1"}}]}"#,
    );

    #[test]
    fn password_session_creates_and_reads_only_the_verified_draft() {
        let stub = Stub::start(vec![
            LOGIN,
            PROFILE,
            ("POST /api/v1/drafts ", 200, "", r#"{"id":99}"#),
            (
                "GET /api/v1/drafts/99 ",
                200,
                "",
                r#"{"id":99,"draft_title":"Synthetic","draft_body":{"type":"doc","content":[]},"published_at":null,"scheduled_release":null}"#,
            ),
        ]);
        let client = stub.login().unwrap();
        let access = client.check_access().unwrap();
        assert_eq!(access["publication_id"], 10);
        assert_eq!(access["scope"], "draft_only");
        let receipt = client
            .draft_create(
                "Synthetic",
                None,
                &json!({"type":"doc","content":[]}),
                "everyone",
            )
            .unwrap();
        assert_eq!(receipt["id"], 99);
        assert_eq!(receipt["remote_draft_verified"], true);
        assert_eq!(
            client.draft_publish(99, true).unwrap_err().group(),
            "ask_for_permission"
        );
        assert_eq!(
            client
                .draft_schedule(99, "later", "everyone")
                .unwrap_err()
                .group(),
            "ask_for_permission"
        );
        assert_eq!(
            client.draft_delete(99).unwrap_err().group(),
            "ask_for_permission"
        );
        let requests: Vec<_> = stub.seen.iter().collect();
        assert_eq!(requests.len(), 4);
        assert!(requests[0].contains("fixture-not-a-real-password"));
        for request in &requests[1..] {
            assert!(!request.contains("fixture-not-a-real-password"));
            assert!(request.contains("cookie: fixture_session=server-issued"));
        }
    }

    #[test]
    fn denied_login_does_not_continue_or_expose_body() {
        let stub = Stub::start(vec![(
            "POST /api/v1/login ",
            403,
            "",
            r#"{"error":"private fixture body"}"#,
        )]);
        let error = stub.login().err().unwrap();
        assert_eq!(error.group(), "ask_for_permission");
        assert!(!error.to_string().contains("private fixture"));
        assert_eq!(stub.seen.iter().count(), 1);
    }

    #[test]
    fn mismatched_membership_refuses_session() {
        let stub = Stub::start(vec![
            LOGIN,
            (
                "GET /api/v1/user/profile/self ",
                200,
                "",
                r#"{"id":42,"publicationUsers":[{"id":77,"publication":{"id":10,"custom_domain":"wrong.example"}}]}"#,
            ),
        ]);
        assert_eq!(stub.login().err().unwrap().group(), "ask_for_permission");
        assert_eq!(stub.seen.iter().count(), 2);
    }

    #[test]
    fn ambiguous_create_fails_closed_without_retry() {
        let stub = Stub::start(vec![
            LOGIN,
            PROFILE,
            ("POST /api/v1/drafts ", 200, "", r#"{"id":99}"#),
            (
                "GET /api/v1/drafts/99 ",
                200,
                "",
                r#"{"id":99,"draft_title":"Wrong","draft_body":{}}"#,
            ),
        ]);
        let client = stub.login().unwrap();
        let error = client
            .draft_create("Synthetic", None, &json!({}), "everyone")
            .unwrap_err();
        assert_eq!(error.group(), "check_what_happened");
        assert_eq!(stub.seen.iter().count(), 4);
    }

    #[test]
    fn production_origin_refuses_non_https_or_subpaths() {
        for origin in [
            "http://example.test",
            "https://user:pwd@example.test",
            "https://example.test/x",
            "https://example.test/?x=1",
        ] {
            assert!(publication_origin(origin, false).is_err());
        }
    }
}
