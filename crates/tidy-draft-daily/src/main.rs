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

    /// Register fit.json from tidy-fit-baseline. When set, scoring also
    /// emits the kappa reading and the corpus arm joins the arms table.
    #[arg(long)]
    fit: Option<PathBuf>,

    /// Declared policy JSON. When set (with --fit), tidy-certify-text
    /// produces the gated decision recorded in meta.json.
    #[arg(long)]
    policy: Option<PathBuf>,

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

    let key =
        std::env::var("ANTHROPIC_API_KEY").map_err(|_| "ANTHROPIC_API_KEY not set".to_string())?;
    let draft = draft_once(&key, &args.model, &brief, topics.as_deref(), &taken)?;
    let slug = valid_slug(&draft.slug)?;

    for dir in ["inbox", "drafts", "published"] {
        if args.repo.join(dir).join(slug).is_dir() {
            return Err(format!("slug already exists: {slug}"));
        }
    }
    let dir = args.repo.join("inbox").join(slug);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {dir:?}: {e}"))?;
    let article = dir.join("article.mdx");
    std::fs::write(&article, &draft.markdown).map_err(|e| format!("article.mdx: {e}"))?;

    // The bounded repair cycle (DGM port): measure → decide → repair
    // XOR accept — at most ONE repair call, remeasured, best-of-two
    // kept. CycleGuard bound = 1; TerminalReason is typed.
    //
    // The morph is typed by the gate outcome (claim-7 map): when a
    // policy+fit are declared the decision's `decision_type` selects
    // pruning / verification / ensemble / event_expansion; a passing
    // or evidence-choked decision triggers none. With no gate the
    // legacy weak-reading trigger applies an untyped findings repair.
    let mut cycle = serde_json::json!({"attempts": 1});
    let mut terminal = "passed_first";
    let mut decision = gate_article(&article, &args);
    let score_before = score_article(&article, args.fit.as_deref());
    let morph = morph_for_decision(&decision)
        .map(|m| (m, "gate_outcome"))
        .or_else(|| {
            if decision.is_null() {
                repair_findings(score_before.clone()).map(|_| ("untyped", "weak_reading"))
            } else {
                None
            }
        });
    if let Some((morph_type, trigger)) = morph {
        let findings = score_before
            .as_ref()
            .and_then(|s| s["findings"].as_array().cloned())
            .unwrap_or_default();
        if findings.is_empty() {
            // A choke can select a morph the lint findings can't target —
            // an untargeted rewrite would violate byte-stability. Record
            // and stop short of the model call.
            terminal = "no_morph_target";
            cycle = serde_json::json!({
                "attempts": 1,
                "trigger": trigger,
                "morph_type": morph_type,
                "decision_before": decision_outcome(&decision),
            });
        } else {
            let repaired = if morph_type == "ensemble" {
                // Fan-out → blend (claim 7): K solver-variant rewrites on
                // the same flagged spans, each rescored, argmax kept.
                ensemble_fan_out(
                    &key,
                    &args.model,
                    &draft.markdown,
                    &findings,
                    &dir,
                    &args,
                    Baseline {
                        decision: &decision,
                        score: &score_before,
                    },
                )
            } else {
                repair_once(&key, &args.model, &draft.markdown, &findings, morph_type)
            };
            match repaired {
                Ok(revised) => {
                    let tmp = dir.join("article.repaired.mdx");
                    std::fs::write(&tmp, &revised).map_err(|e| format!("repaired write: {e}"))?;
                    let score_after = score_article(&tmp, args.fit.as_deref());
                    let decision_after = gate_article(&tmp, &args);
                    let before_out = decision_outcome(&decision);
                    let after_out = decision_outcome(&decision_after);
                    let better = improved(&decision, &decision_after, &score_before, &score_after);
                    if better {
                        std::fs::rename(&tmp, &article).map_err(|e| format!("rename: {e}"))?;
                        terminal = "repaired";
                        decision = decision_after;
                    } else {
                        std::fs::remove_file(&tmp).ok();
                        terminal = "bound_exhausted";
                    }
                    cycle = serde_json::json!({
                        "attempts": 2,
                        "trigger": trigger,
                        "morph_type": morph_type,
                        "decision_before": before_out,
                        "decision_after": after_out,
                        "before": score_before,
                        "after": score_after,
                        "kept": if better { "revised" } else { "original" },
                    });
                }
                Err(e) => {
                    eprintln!("tidy-draft-daily: repair skipped ({e})");
                    terminal = "bound_exhausted";
                }
            }
        }
    }

    let final_score = score_article(&article, args.fit.as_deref());
    let gate = decision;
    std::fs::write(
        dir.join("meta.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "slug": slug,
            "title": draft.title,
            "subtitle": draft.subtitle,
            "date": today(),
            "lint_score": final_score.as_ref().map(|s| s["lint"].clone()),
            "prose": {
                "register": "editorial",
                "input_sha256": final_score.as_ref().map(|s| s["input_sha256"].clone()),
                "kappa": final_score.as_ref().map(|s| s["kappa"].clone()),
                "findings": final_score.as_ref().map(|s| s["findings"].clone()),
                "arms": final_score.as_ref().map(|s| s["arms"].clone()),
                "decision": gate,
                "cycle": cycle,
                "terminal_reason": terminal,
            },
        }))
        .unwrap(),
    )
    .map_err(|e| format!("meta.json: {e}"))?;
    std::fs::write(dir.join("cover.svg"), &draft.svg).map_err(|e| format!("cover.svg: {e}"))?;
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

/// Score the article via `tidy-score-text` (tidyagent-prose) when it's
/// on PATH. With `--fit`, the corpus arm joins the measurement. Missing
/// tool or failed run records None — the gate informs, it never blocks.
/// Returns `{lint, kappa, findings, arms, input_sha256}`.
fn score_article(path: &Path, fit: Option<&Path>) -> Option<serde_json::Value> {
    let mut cmd = std::process::Command::new("tidy-score-text");
    cmd.args(["--style", "editorial"]).arg(path);
    if let Some(f) = fit {
        cmd.arg("--fit").arg(f);
    }
    let out = match cmd.output() {
        Ok(o) if o.status.success() => o.stdout,
        Ok(o) => {
            eprintln!(
                "tidy-draft-daily: tidy-score-text failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            );
            return None;
        }
        Err(_) => return None, // not installed
    };
    let v = serde_json::from_slice::<serde_json::Value>(&out).ok()?;
    let kappa = &v["result"]["kappa"];
    Some(serde_json::json!({
        "lint": {
            "total": v["result"]["lint"]["total"],
            "verdict": v["result"]["lint"]["verdict"],
        },
        "kappa": if kappa.get("kappa_coupling").is_some() {
            serde_json::json!({
                "kappa_coupling": kappa["kappa_coupling"],
                "kappa_bottleneck": kappa["kappa_bottleneck"],
                "bottleneck_site": kappa["bottleneck_site"],
                "simplex": kappa["simplex"],
                "basis_digest": kappa["basis_digest"],
            })
        } else { kappa.clone() },
        "findings": v["result"]["measurement"]["findings"],
        "arms": v["result"]["arms"],
        "input_sha256": v["provenance"]["input_sha256"],
    }))
}

/// The repair trigger: findings exist AND the reading is weak —
/// κ_bottleneck < 0.3 under a fitted basis, else lint < 35 unfitted.
/// Returns the finding set that feeds the repair prompt.
fn repair_findings(score: Option<serde_json::Value>) -> Option<Vec<serde_json::Value>> {
    let s = score?;
    let findings: Vec<serde_json::Value> = s["findings"].as_array()?.clone();
    if findings.is_empty() {
        return None;
    }
    let weak = match s["kappa"]["kappa_bottleneck"].as_f64() {
        Some(kb) => kb < 0.3,
        None => s["lint"]["total"].as_f64().unwrap_or(50.0) < 35.0,
    };
    if weak { Some(findings) } else { None }
}

/// The claim-7 map: a claim-gate choke's `decision_type` selects the
/// morph. reject → pruning, block → verification, re_encode →
/// ensemble, repair → event_expansion. Pass/caution outcomes and
/// evidence-path chokes (no decision_type) select none.
fn morph_for_decision(decision: &serde_json::Value) -> Option<&'static str> {
    match decision["decision_type"].as_str()? {
        "reject" => Some("pruning"),
        "block" => Some("verification"),
        "re_encode" => Some("ensemble"),
        "repair" => Some("event_expansion"),
        _ => None,
    }
}

/// Compact outcome string for the cycle record — "outcome" or
/// "outcome:decision_type" on a choke, "none" when no gate ran.
fn decision_outcome(decision: &serde_json::Value) -> serde_json::Value {
    match decision["outcome"].as_str() {
        Some(o) => match decision["decision_type"].as_str() {
            Some(t) => serde_json::json!(format!("{o}:{t}")),
            None => serde_json::json!(o),
        },
        None => serde_json::json!("none"),
    }
}

/// Keep/revert comparator — the spec's "may not degrade a passing
/// scalar". Gate outcomes rank first (pass > caution > observe/warn >
/// choke > insufficient_evidence); a tie breaks on the κ/lint scalar.
/// When no gate ran on either side the scalar decides alone.
fn improved(
    before: &serde_json::Value,
    after: &serde_json::Value,
    score_before: &Option<serde_json::Value>,
    score_after: &Option<serde_json::Value>,
) -> bool {
    fn rank(d: &serde_json::Value) -> Option<i32> {
        match d["outcome"].as_str()? {
            "pass" => Some(5),
            "caution" => Some(4),
            "observe" | "warn" => Some(3),
            "choke" => Some(2),
            "insufficient_evidence" => Some(1),
            _ => None,
        }
    }
    let scalar = kappa_or_total(score_after) > kappa_or_total(score_before);
    match (rank(before), rank(after)) {
        (Some(b), Some(a)) => a > b || (a == b && scalar),
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (None, None) => scalar,
    }
}

/// Comparative scalar for best-of-two: κ_coupling when fitted,
/// lint total/50 otherwise. Missing scores lose.
fn kappa_or_total(score: &Option<serde_json::Value>) -> f64 {
    score
        .as_ref()
        .and_then(|s| s["kappa"]["kappa_coupling"].as_f64())
        .or_else(|| {
            score
                .as_ref()
                .and_then(|s| s["lint"]["total"].as_f64())
                .map(|t| t / 50.0)
        })
        .unwrap_or(0.0)
}

/// The gated decision via `tidy-certify-text` — only when both --fit
/// and --policy are declared; otherwise null. A choke is an outcome,
/// not an error.
fn gate_article(path: &Path, args: &Args) -> serde_json::Value {
    let (Some(fit), Some(policy)) = (&args.fit, &args.policy) else {
        return serde_json::Value::Null;
    };
    let out = std::process::Command::new("tidy-certify-text")
        .args(["--style", "editorial", "--fit"])
        .arg(fit)
        .arg("--policy")
        .arg(policy)
        .arg(path)
        .output();
    match out {
        Ok(o) if o.status.success() => serde_json::from_slice(&o.stdout)
            .map(|v: serde_json::Value| v["result"]["decision"].clone())
            .unwrap_or(serde_json::Value::Null),
        _ => serde_json::Value::Null,
    }
}

/// The single bounded morph call: hand the writer its own draft plus
/// the quoted findings and a morph-typed directive — replace only the
/// flagged lines, keep everything else byte-stable where possible.
/// The directive is chosen by the gate's decision_type (claim 7);
/// `untyped` is the legacy findings-driven repair.
fn repair_once(
    key: &str,
    model: &str,
    markdown: &str,
    findings: &[serde_json::Value],
    morph_type: &str,
) -> Result<String, String> {
    let directive = match morph_type {
        // reject (noise saturation): delete flagged tell spans outright
        "pruning" => {
            "Delete each flagged sentence outright — the flagged \
                      patterns are tells, not content. Do not rewrite them; \
                      remove them and stitch the remaining text cleanly."
        }
        // block (incoherence): insert verifier / re-cadence flagged sentences
        "verification" => {
            "Rewrite each flagged sentence so it carries a \
                           checkable claim — name who did what, when, with \
                           what number — and smooth the cadence around it. \
                           Vary sentence length where the rhythm is uniform."
        }
        // re_encode (compat failure): register rewrite — when this arm
        // runs through ensemble_fan_out, each solver variant supplies
        // its own directive and this slot is the register variant.
        "ensemble" => {
            "Rewrite each flagged passage in the publication's \
                       register — same claims, different phrasing. Break up \
                       the structures the findings flag; keep the argument \
                       and ordering intact."
        }
        // repair (ungrounded signal): inject grounding material
        "event_expansion" => {
            "Where the findings flag thin signal, inject \
                              grounding: named entities, concrete incidents, \
                              verifiable specifics. Expand the claim, do not \
                              hedge it."
        }
        _ => {
            "Rewrite ONLY the flagged sentences to remove each finding; \
              keep the rest of the draft unchanged. Add concrete specifics \
              (names, numbers, observed detail) only where a signal finding \
              asks for them."
        }
    };
    repair_directive(key, model, markdown, findings, directive)
}

/// The ensemble's solver variants (claim 7 fan-out): three distinct
/// rewrite laws over the same flagged spans. The blend below is
/// score-guided selection — each variant is rescored through the same
/// gate+score path and the argmax survives; the may-not-degrade
/// comparator still applies against the original afterwards.
const ENSEMBLE_VARIANTS: [(&str, &str); 3] = [
    (
        "register",
        "Rewrite each flagged passage in the publication's register — \
         same claims, different phrasing. Break up the structures the \
         findings flag; keep the argument and ordering intact.",
    ),
    (
        "structure",
        "Restructure each flagged passage — reorder sentences, reshape \
         paragraph breaks, change the cadence. Same claims in a new \
         arrangement; do not add or drop content.",
    ),
    (
        "compression",
        "Compress each flagged passage — cut hedged scaffolding and keep \
         the sharpest version of each claim. Shorter is the goal; the \
         argument must survive intact.",
    ),
];

/// The pre-morph baseline a variant must beat: the original gate
/// decision plus its score row.
struct Baseline<'a> {
    decision: &'a serde_json::Value,
    score: &'a Option<serde_json::Value>,
}

/// Fan-out → blend: run every solver variant, rescore each through the
/// same score+gate path as the main cycle, keep the best-scoring
/// variant that improves on the original. Returns Err when no variant
/// beats the baseline — the caller records bound_exhausted either way.
fn ensemble_fan_out(
    key: &str,
    model: &str,
    markdown: &str,
    findings: &[serde_json::Value],
    dir: &std::path::Path,
    args: &Args,
    baseline: Baseline<'_>,
) -> Result<String, String> {
    let mut best: Option<(f64, String)> = None;
    let mut ran = 0usize;
    for (name, directive) in ENSEMBLE_VARIANTS {
        let revised = match repair_directive(key, model, markdown, findings, directive) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("tidy-draft-daily: ensemble variant {name} failed ({e})");
                continue;
            }
        };
        ran += 1;
        let tmp = dir.join(format!("article.variant-{name}.mdx"));
        if let Err(e) = std::fs::write(&tmp, &revised) {
            eprintln!("tidy-draft-daily: variant {name} write: {e}");
            continue;
        }
        let score_v = score_article(&tmp, args.fit.as_deref());
        let decision_v = gate_article(&tmp, args);
        std::fs::remove_file(&tmp).ok();
        let scalar = kappa_or_total(&score_v);
        if improved(baseline.decision, &decision_v, baseline.score, &score_v)
            && best.as_ref().is_none_or(|(b, _)| scalar > *b)
        {
            best = Some((scalar, revised));
        }
    }
    if ran == 0 {
        return Err("all ensemble variants failed".to_string());
    }
    best.map(|(_, text)| text)
        .ok_or_else(|| "no variant improved".to_string())
}

/// One bounded rewrite call under an explicit directive — shared by the
/// typed-morph path (repair_once) and the ensemble variants.
fn repair_directive(
    key: &str,
    model: &str,
    markdown: &str,
    findings: &[serde_json::Value],
    directive: &str,
) -> Result<String, String> {
    let findings_json = serde_json::to_string_pretty(findings).unwrap();
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 8192,
        "system": format!(
            "You are a copy editor. You receive a draft and a list of \
             measured style findings — each quotes a flagged line, the \
             pattern that caught it, and a fix hint. {directive} \
             Everything outside the findings stays unchanged."),
        "messages": [{"role": "user", "content": format!(
            "DRAFT:\n{markdown}\n\nFINDINGS:\n{findings_json}\n\n\
             Respond with ONLY the revised markdown body, no commentary."
        )}],
    });
    let res = http_client()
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
    payload["content"]
        .as_array()
        .and_then(|c| c.iter().find_map(|b| b["text"].as_str()))
        .map(str::to_string)
        .ok_or_else(|| "repair response has no text block".to_string())
}

fn http_client() -> reqwest::blocking::Client {
    let mut builder =
        reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(120));
    use std::net::ToSocketAddrs;
    if let Some(v4) = ("api.anthropic.com", 443)
        .to_socket_addrs()
        .ok()
        .and_then(|mut it| it.find(|a| a.is_ipv4()))
    {
        builder = builder.resolve("api.anthropic.com", v4);
    }
    builder.build().expect("reqwest client")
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
        .map(|t| {
            format!(
                "\n\nTopics the editor has queued (pick the first one not already covered):\n{t}"
            )
        })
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
    let res = http_client()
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
        parsed[k].as_str().map(str::to_string).ok_or_else(|| {
            format!(
                "draft JSON missing `{k}` — keys: {:?}",
                parsed.as_object().map(|o| o.keys().collect::<Vec<_>>())
            )
        })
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
    let mut pixmap =
        tiny_skia::Pixmap::new(size.width() * 2, size.height() * 2).ok_or("pixmap alloc failed")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(2.0, 2.0),
        &mut pixmap.as_mut(),
    );
    pixmap.save_png(out).map_err(|e| format!("png: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn score(kappa: f64) -> Option<serde_json::Value> {
        Some(json!({"kappa": {"kappa_coupling": kappa}}))
    }

    #[test]
    fn morph_selected_by_decision_type() {
        for (dtype, want) in [
            ("reject", "pruning"),
            ("block", "verification"),
            ("re_encode", "ensemble"),
            ("repair", "event_expansion"),
        ] {
            let d = json!({"outcome": "choke", "decision_type": dtype});
            assert_eq!(morph_for_decision(&d), Some(want), "{dtype}");
        }
    }

    #[test]
    fn morph_none_on_pass_null_and_evidence_choke() {
        assert_eq!(morph_for_decision(&json!({"outcome": "pass"})), None);
        assert_eq!(morph_for_decision(&json!({"outcome": "caution"})), None);
        assert_eq!(
            morph_for_decision(&json!({"outcome": "insufficient_evidence"})),
            None
        );
        assert_eq!(morph_for_decision(&serde_json::Value::Null), None);
        // Released (observe-mode) chokes still carry the type — they morph.
        let d = json!({"outcome": "observe", "decision_type": "block"});
        assert_eq!(morph_for_decision(&d), Some("verification"));
    }

    #[test]
    fn outcome_string_encodes_type_on_choke() {
        let d = json!({"outcome": "choke", "decision_type": "re_encode"});
        assert_eq!(decision_outcome(&d), json!("choke:re_encode"));
        assert_eq!(decision_outcome(&json!({"outcome": "pass"})), json!("pass"));
        assert_eq!(decision_outcome(&serde_json::Value::Null), json!("none"));
    }

    #[test]
    fn improved_prefers_better_gate_outcome() {
        let choke = json!({"outcome": "choke", "decision_type": "reject"});
        let pass = json!({"outcome": "pass"});
        let s_low = score(0.2);
        let s_high = score(0.9);
        // choke -> pass keeps even when the scalar drops
        assert!(improved(&choke, &pass, &s_high, &s_low));
        // pass -> choke reverts even when the scalar rises
        assert!(!improved(&pass, &choke, &s_low, &s_high));
    }

    #[test]
    fn improved_breaks_ties_on_scalar() {
        let a = json!({"outcome": "choke"});
        let b = json!({"outcome": "choke"});
        assert!(improved(&a, &b, &score(0.3), &score(0.4)));
        assert!(!improved(&a, &b, &score(0.4), &score(0.3)));
    }

    #[test]
    fn improved_falls_back_to_scalar_without_gate() {
        assert!(improved(
            &serde_json::Value::Null,
            &serde_json::Value::Null,
            &score(0.1),
            &score(0.5)
        ));
        assert!(!improved(
            &serde_json::Value::Null,
            &serde_json::Value::Null,
            &score(0.5),
            &score(0.1)
        ));
        // Gaining a decision from none keeps; losing it reverts.
        assert!(improved(
            &serde_json::Value::Null,
            &json!({"outcome": "choke"}),
            &None,
            &None
        ));
        assert!(!improved(
            &json!({"outcome": "pass"}),
            &serde_json::Value::Null,
            &None,
            &None
        ));
    }
}
