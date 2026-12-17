//! `tidy-login-substack` — interactive Substack sign-in and session launcher.
//!
//! `tidy-login-substack` opens a controlled Chrome window on the Substack
//! sign-in page, waits for an authenticated session, and stores the session
//! cookie in the OS credential store. The cookie value is never printed.
//!
//! `tidy-login-substack -- <cmd> [args...]` loads the stored session and runs
//! one command with `SUBSTACK_SESSION_TOKEN` (and a stored
//! `SUBSTACK_PUBLICATION_URL`, if one was set at login) injected into its
//! environment. Nothing else sees the value.

use chromiumoxide::browser::{Browser, BrowserConfig};
use futures::StreamExt;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

const SESSION_CANDIDATES: &[&str] = &["connect.sid", "substack.sid", "substack_session"];
const TIMEOUT: Duration = Duration::from_secs(300);
const POLL: Duration = Duration::from_secs(3);

const KEYRING_SERVICE: &str = "tidyagent-substack";
const KEYRING_SESSION: &str = "substack.sid";
const KEYRING_PUB_URL: &str = "publication-url";

fn chrome_path() -> String {
    if let Ok(p) = std::env::var("CHROME_PATH") {
        return p;
    }
    for p in [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
    ] {
        if std::path::Path::new(p).exists() {
            return p.to_string();
        }
    }
    "chrome".to_string()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--verify") {
        let session = match keyring::Entry::new(KEYRING_SERVICE, KEYRING_SESSION)
            .and_then(|e| e.get_password())
        {
            Ok(v) => v,
            Err(e) => {
                eprintln!("tidy-login-substack: no stored session ({e})");
                return ExitCode::from(77);
            }
        };
        let who = reqwest::blocking::Client::new()
            .get("https://substack.com/api/v1/user/profile/self")
            .header(reqwest::header::COOKIE, format!("substack.sid={session}"))
            .send()
            .and_then(|res| res.json::<serde_json::Value>());
        return match who {
            Ok(who) => {
                let pubs = who["publicationUsers"]
                    .as_array()
                    .map(|users| {
                        users
                            .iter()
                            .map(|u| {
                                serde_json::json!({
                                    "name": u["publication"]["name"],
                                    "subdomain": u["publication"]["subdomain"],
                                    "custom_domain": u["publication"]["custom_domain"],
                                    "role": u["role"],
                                })
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "id": who.get("id"),
                        "handle": who.get("handle"),
                        "publications": pubs,
                    }))
                    .unwrap()
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("tidy-login-substack: session rejected ({e})");
                ExitCode::from(77)
            }
        };
    }
    if let Some(pos) = args.iter().position(|a| a == "--") {
        return run_child(&args[pos + 1..]);
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("tidy-login-substack: {e}");
            return ExitCode::from(70);
        }
    };
    match runtime.block_on(login()) {
        Ok(report) => {
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("tidy-login-substack: {e}");
            ExitCode::from(78)
        }
    }
}

/// Inject the stored session into one child process. The stored
/// SUBSTACK_PUBLICATION_URL is injected only when the caller has not set one.
fn run_child(cmd: &[String]) -> ExitCode {
    if cmd.is_empty() {
        eprintln!("tidy-login-substack: expected a command after `--`");
        return ExitCode::from(64);
    }
    let session = match keyring::Entry::new(KEYRING_SERVICE, KEYRING_SESSION)
        .and_then(|e| e.get_password())
    {
        Ok(v) => v,
        Err(e) => {
            eprintln!(
                "tidy-login-substack: no stored session ({e}); run `tidy-login-substack` first"
            );
            return ExitCode::from(77);
        }
    };
    let mut child = Command::new(&cmd[0]);
    child
        .args(&cmd[1..])
        .env("SUBSTACK_SESSION_TOKEN", &session);
    if std::env::var_os("SUBSTACK_PUBLICATION_URL").is_none()
        && let Ok(url) =
            keyring::Entry::new(KEYRING_SERVICE, KEYRING_PUB_URL).and_then(|e| e.get_password())
    {
        child.env("SUBSTACK_PUBLICATION_URL", url);
    }
    match child.status() {
        Ok(status) => ExitCode::from(status.code().unwrap_or(70) as u8),
        Err(e) => {
            eprintln!("tidy-login-substack: cannot run {}: {e}", cmd[0]);
            ExitCode::from(69)
        }
    }
}

fn store(key: &str, value: &str) -> Result<(), Box<dyn std::error::Error>> {
    keyring::Entry::new(KEYRING_SERVICE, key)?.set_password(value)?;
    Ok(())
}

/// Resolve SUBSTACK_PUBLICATION_URL to its canonical origin: substack
/// subdomains may redirect to a custom domain, and the session cookie is
/// only honored on the origin that issued it.
fn canonical_origin() -> Result<String, String> {
    let input = std::env::var("SUBSTACK_PUBLICATION_URL")
        .unwrap_or_else(|_| "https://substack.com".to_string());
    let res = reqwest::blocking::Client::new()
        .get(&input)
        .send()
        .map_err(|e| e.to_string())?;
    Ok(res.url().origin().ascii_serialization())
}

async fn login() -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let pub_origin = tokio::task::spawn_blocking(canonical_origin).await??;
    let login_url = format!("{pub_origin}/sign-in");
    eprintln!("tidy-login-substack: signing in on {pub_origin}");
    let verify_url = format!("{pub_origin}/api/v1/user/profile/self");

    let config = BrowserConfig::builder()
        .chrome_executable(chrome_path())
        .with_head()
        .build()
        .map_err(|e| format!("browser config: {e}"))?;
    let (mut browser, mut handler) = Browser::launch(config).await?;
    tokio::spawn(async move { while let Some(_event) = handler.next().await {} });

    let page = browser.new_page(login_url).await?;
    eprintln!("tidy-login-substack: sign in to Substack in the window that just opened");

    let deadline = Instant::now() + TIMEOUT;
    let session = loop {
        if Instant::now() > deadline {
            return Err("timed out waiting for sign-in".into());
        }
        let all = page.get_cookies().await?;
        if let Some(cookie) = all
            .iter()
            .find(|c| SESSION_CANDIDATES.contains(&c.name.as_str()))
            .cloned()
        {
            // The session cookie exists pre-login; only a value that proves
            // an authenticated profile counts.
            let cookie_header = format!("{}={}", cookie.name, cookie.value);
            let url = verify_url.clone();
            let who = tokio::task::spawn_blocking(move || {
                reqwest::blocking::Client::new()
                    .get(url)
                    .header(reqwest::header::COOKIE, cookie_header)
                    .send()
                    .and_then(|res| res.json::<serde_json::Value>())
            })
            .await?;
            if let Ok(who) = who
                && who.get("id").is_some()
            {
                let jar = all
                    .iter()
                    .map(|c| format!("{}={}", c.name, c.value))
                    .collect::<Vec<_>>()
                    .join("; ");
                break (cookie, who, jar);
            }
        }
        tokio::time::sleep(POLL).await;
    };
    let (session, who, _jar) = session;

    store(KEYRING_SESSION, &session.value)?;
    store(KEYRING_PUB_URL, &pub_origin)?;
    let stored = vec![KEYRING_SESSION, KEYRING_PUB_URL];

    drop(page);
    browser.close().await?;
    browser.wait().await?;

    Ok(serde_json::json!({
        "cookie": session.name,
        "domain": session.domain,
        "httpOnly": session.http_only,
        "secure": session.secure,
        "captured": true,
        "stored": stored,
        "credentialStore": KEYRING_SERVICE,
        "authenticatedAs": {
            "id": who.get("id"),
            "handle": who.get("handle"),
            "name": who.get("name"),
        },
    }))
}
