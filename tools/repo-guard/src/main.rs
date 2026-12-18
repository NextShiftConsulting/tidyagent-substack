// SPDX-License-Identifier: Apache-2.0
//! repo-guard — enforce repository rules mechanically, not by reminder.
//!
//! Rules (all repos that vendor this tool):
//!   * no new Python or shell files (by extension or by shebang)
//!   * no secrets: known token formats, private keys, credential files
//!   * no AI attribution in commit messages or in added lines
//!   * Conventional Commits subject lines
//!   * optional: required author email(s) (`author` in .repo-guard; repeatable —
//!     the accepted identity set for commits in the checked range)
//!
//! Two enforcement points:
//!   * git hooks (advisory — `--no-verify` skips them):
//!     cargo run --release --manifest-path tools/repo-guard/Cargo.toml -- install
//!     copies this binary into the repo's hooks dir as `pre-commit` and
//!     `commit-msg`; it dispatches on the name it is invoked by. No shell.
//!   * CI (the real gate, unbypassable with branch protection):
//!     repo-guard ci <base-sha> <head-sha>
//!     checks every commit in base..head plus the whole tree at head.
//!
//! Config: optional `.repo-guard` at the repo root, one directive per line:
//!   allow <path>      exact path, or a prefix if it ends with '/'
//!   author <email>    every commit must be authored by an allowed address (CI);
//!                     repeat the line to allow several (same person, two addresses)
//!   conventional off  disable the Conventional Commits check
//! `tools/repo-guard/` is always allowed (its own pattern tables match).
//!
//! Exit: 0 clean · 1 violations · 2 usage/git error

use regex::{Regex, RegexBuilder};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

// ------------------------------------------------------------------ rules ---

const FORBIDDEN_EXT: &[&str] = &[
    "py", "pyw", "pyi", "ipynb", "sh", "bash", "zsh", "ksh", "fish", "ps1",
];

const SECRET_FILES: &[&str] = &[
    ".env",
    ".env.local",
    ".env.production",
    "credentials.json",
    "secrets.json",
    "secrets.yaml",
    "secrets.yml",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    ".htpasswd",
    ".netrc",
    ".npmrc",
    ".pypirc",
];

const SECRET_PATTERNS: &[(&str, &str)] = &[
    ("AWS access key id", r"AKIA[0-9A-Z]{16}"),
    (
        "AWS secret",
        r#"aws_secret_access_key\s*=\s*["']?[A-Za-z0-9/+=]{40}"#,
    ),
    ("OpenAI key", r"sk-[a-zA-Z0-9]{48}"),
    ("OpenAI project key", r"sk-proj-[a-zA-Z0-9_-]{40,}"),
    ("GitHub token", r"gh[pousr]_[a-zA-Z0-9]{36}"),
    (
        "GitHub fine-grained PAT",
        r"github_pat_[a-zA-Z0-9]{22}_[a-zA-Z0-9]{59}",
    ),
    (
        "Slack token",
        r"xox[baprs]-[0-9]{10,13}-[0-9]{10,13}-[a-zA-Z0-9]{24}",
    ),
    ("Google API key", r"AIza[0-9A-Za-z_-]{35}"),
    ("Google OAuth token", r"ya29\.[0-9A-Za-z_-]{20,}"),
    ("Stripe key", r"sk_(live|test)_[0-9a-zA-Z]{24}"),
    ("Square token", r"sq0(atp|csp)-[0-9A-Za-z_-]{22,43}"),
    ("HuggingFace token", r"hf_[a-zA-Z0-9]{34}"),
    ("ElevenLabs key", r"sk_[a-f0-9]{48,64}"),
    ("OpenRouter key", r"sk-or-v1-[a-f0-9]{64}"),
    ("Anthropic key", r"sk-ant-[a-zA-Z0-9_-]{32,}"),
    (
        "private key",
        r"-----BEGIN (RSA |DSA |EC |OPENSSH |PGP )?PRIVATE KEY( BLOCK)?-----",
    ),
    (
        "password literal",
        r#"(?i)passw(or)?d\s*=\s*["'][^"']{8,}["']"#,
    ),
    ("secret literal", r#"(?i)secret\s*=\s*["'][^"']{8,}["']"#),
    (
        "api key literal",
        r#"(?i)api_?key\s*=\s*["'][^"']{16,}["']"#,
    ),
    (
        "token literal",
        r#"(?i)(auth|access)_token\s*=\s*["'][^"']{16,}["']"#,
    ),
];

const ATTRIBUTION_PATTERNS: &[&str] = &[
    r"co-authored-by:.*\b(claude|anthropic|openai|chatgpt|gpt-?\d|copilot|devin|cognition|gemini|cursor)\b",
    r"generated (with|by)\b.*\b(claude|anthropic|chatgpt|copilot|devin|gemini|cursor|ai)\b",
    r"noreply@anthropic\.com",
    r"claude\.(ai|com)/(code|claude-code)",
    r"claude-session:",
    r"🤖\s*generated",
];

const CONVENTIONAL: &str =
    r"^(feat|fix|docs|test|tests|chore|refactor|perf|build|ci|style|revert)(\([^()\s]+\))?!?: \S";

struct Rules {
    secrets: Vec<(&'static str, Regex)>,
    attribution: Vec<Regex>,
    conventional: Regex,
}

impl Rules {
    fn new() -> Rules {
        Rules {
            secrets: SECRET_PATTERNS
                .iter()
                .map(|(n, p)| (*n, Regex::new(p).expect("secret pattern")))
                .collect(),
            attribution: ATTRIBUTION_PATTERNS
                .iter()
                .map(|p| {
                    RegexBuilder::new(p)
                        .case_insensitive(true)
                        .build()
                        .expect("attribution pattern")
                })
                .collect(),
            conventional: Regex::new(CONVENTIONAL).expect("conventional pattern"),
        }
    }
}

// ----------------------------------------------------------------- config ---

struct Config {
    allow: Vec<String>,
    authors: Vec<String>,
    conventional: bool,
}

impl Config {
    fn load(root: &Path) -> Config {
        let mut c = Config {
            allow: vec!["tools/repo-guard/".into()],
            authors: Vec::new(),
            conventional: true,
        };
        if let Ok(s) = fs::read_to_string(root.join(".repo-guard")) {
            for line in s.lines().map(str::trim) {
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let (k, v) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
                match (k, v.trim()) {
                    ("allow", v) if !v.is_empty() => c.allow.push(v.to_string()),
                    ("author", v) if !v.is_empty() => c.authors.push(v.to_string()),
                    ("conventional", "off") => c.conventional = false,
                    _ => eprintln!("repo-guard: ignoring config line: {line}"),
                }
            }
        }
        c
    }

    fn allowed(&self, path: &str) -> bool {
        self.allow.iter().any(|a| {
            if a.ends_with('/') {
                path.starts_with(a.as_str())
            } else {
                path == a
            }
        })
    }
}

// -------------------------------------------------------------------- git ---

fn git(args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn repo_root() -> Result<PathBuf, String> {
    Ok(PathBuf::from(
        git(&["rev-parse", "--show-toplevel"])?.trim(),
    ))
}

/// Paths of added lines from a unified=0 diff: (path, line).
fn added_lines(diff: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut file: Option<String> = None;
    for l in diff.lines() {
        if let Some(p) = l.strip_prefix("+++ ") {
            file = p.strip_prefix("b/").map(str::to_string);
        } else if l.starts_with("diff --git ") {
            file = None;
        } else if let (Some(f), Some(rest)) = (&file, l.strip_prefix('+')) {
            out.push((f.clone(), rest.to_string()));
        }
    }
    out
}

// ------------------------------------------------------------------ checks ---

#[derive(Default)]
struct Findings(Vec<String>);

impl Findings {
    fn add(&mut self, s: String) {
        self.0.push(s);
    }
    fn report(&self, context: &str) -> ExitCode {
        if self.0.is_empty() {
            return ExitCode::SUCCESS;
        }
        eprintln!(
            "repo-guard: {context} BLOCKED — {} violation(s):",
            self.0.len()
        );
        for f in &self.0 {
            eprintln!("  - {f}");
        }
        eprintln!("Fix the cause. Do not bypass (CI enforces the same rules).");
        ExitCode::from(1)
    }
}

fn ext_of(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map(|(_, e)| e)
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn check_new_path(path: &str, first_line: Option<&str>, cfg: &Config, f: &mut Findings, at: &str) {
    if cfg.allowed(path) {
        return;
    }
    if let Some(e) = ext_of(path) {
        if FORBIDDEN_EXT.contains(&e.to_ascii_lowercase().as_str()) {
            f.add(format!(
                "{at}{path}: .{e} files are not allowed (Rust only)"
            ));
        }
    }
    if let Some(l) = first_line {
        let l = l.trim();
        if l.starts_with("#!")
            && ["python", "bash", "/sh", " sh", "zsh", "ksh", "fish"]
                .iter()
                .any(|k| l.contains(k))
        {
            f.add(format!("{at}{path}: script shebang `{l}` (Rust only)"));
        }
    }
    if SECRET_FILES.contains(&basename(path)) {
        f.add(format!("{at}{path}: credential file must not be committed"));
    }
}

fn check_line(path: &str, line: &str, rules: &Rules, cfg: &Config, f: &mut Findings, at: &str) {
    if cfg.allowed(path) {
        return;
    }
    for (name, re) in &rules.secrets {
        if re.is_match(line) {
            f.add(format!("{at}{path}: possible {name}"));
        }
    }
    for re in &rules.attribution {
        if re.is_match(line) {
            f.add(format!(
                "{at}{path}: AI attribution in added line: {}",
                line.trim()
            ));
        }
    }
}

fn check_message(msg: &str, rules: &Rules, cfg: &Config, f: &mut Findings, at: &str) {
    let body: Vec<&str> = msg.lines().filter(|l| !l.starts_with('#')).collect();
    for l in &body {
        if rules.attribution.iter().any(|re| re.is_match(l)) {
            f.add(format!("{at}commit message AI attribution: {}", l.trim()));
        }
    }
    if cfg.conventional {
        let subject = body
            .iter()
            .map(|l| l.trim())
            .find(|l| !l.is_empty())
            .unwrap_or("");
        let exempt = subject.starts_with("Merge ") || subject.starts_with("Revert \"");
        if !exempt && !rules.conventional.is_match(subject) {
            f.add(format!(
                "{at}subject is not Conventional Commits (type(scope): summary): `{subject}`"
            ));
        }
    }
}

// ------------------------------------------------------------- entry points ---

fn pre_commit(rules: &Rules, cfg: &Config) -> Result<ExitCode, String> {
    let mut f = Findings::default();
    let names = git(&["diff", "--cached", "--name-only", "--diff-filter=AR"])?;
    for p in names.lines().filter(|p| !p.is_empty()) {
        let first = git(&["show", &format!(":{p}")])
            .ok()
            .and_then(|s| s.lines().next().map(str::to_string));
        check_new_path(p, first.as_deref(), cfg, &mut f, "");
    }
    // Secret file names also block on modification (e.g. a tracked .env).
    let all = git(&["diff", "--cached", "--name-only", "--diff-filter=ACMR"])?;
    for p in all.lines().filter(|p| !p.is_empty()) {
        if SECRET_FILES.contains(&basename(p)) && !cfg.allowed(p) {
            let msg = format!("{p}: credential file must not be committed");
            if !f.0.contains(&msg) {
                f.add(msg);
            }
        }
    }
    let diff = git(&[
        "diff",
        "--cached",
        "--unified=0",
        "--no-color",
        "--no-ext-diff",
    ])?;
    for (p, l) in added_lines(&diff) {
        check_line(&p, &l, rules, cfg, &mut f, "");
    }
    Ok(f.report("commit"))
}

fn commit_msg(path: &str, rules: &Rules, cfg: &Config) -> Result<ExitCode, String> {
    let msg = fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?;
    let mut f = Findings::default();
    check_message(&msg, rules, cfg, &mut f, "");
    Ok(f.report("commit message"))
}

fn ci(base: &str, head: &str, rules: &Rules, cfg: &Config) -> Result<ExitCode, String> {
    let head = git(&["rev-parse", "--verify", &format!("{head}^{{commit}}")])?
        .trim()
        .to_string();
    let base_ok = !base.is_empty()
        && !base.chars().all(|c| c == '0')
        && git(&["rev-parse", "--verify", &format!("{base}^{{commit}}")]).is_ok();
    let commits: Vec<String> = if base_ok {
        git(&["rev-list", "--reverse", &format!("{base}..{head}")])?
            .lines()
            .map(str::to_string)
            .collect()
    } else {
        eprintln!("repo-guard: no usable base; checking head commit only");
        vec![head.clone()]
    };

    let mut f = Findings::default();
    for c in &commits {
        let short = &c[..c.len().min(10)];
        let at = format!("{short} ");
        let msg = git(&["log", "-1", "--format=%B", c])?;
        check_message(&msg, rules, cfg, &mut f, &at);
        if !cfg.authors.is_empty() {
            let got = git(&["log", "-1", "--format=%ae", c])?.trim().to_string();
            if !cfg.authors.iter().any(|w| w == &got) {
                f.add(format!(
                    "{at}author {got} is not in {}",
                    cfg.authors.join(", ")
                ));
            }
        }
        let parents = git(&["rev-list", "--parents", "-n", "1", c])?;
        if parents.split_whitespace().count() > 2 {
            continue; // merge commit: its content is checked in its own parents
        }
        let status = git(&[
            "diff-tree",
            "--root",
            "--no-commit-id",
            "--name-status",
            "-r",
            "-M",
            c,
        ])?;
        for line in status.lines() {
            let cols: Vec<&str> = line.split('\t').collect();
            let (kind, path) = match cols.as_slice() {
                [k, p] => (*k, *p),
                [k, _, p] => (*k, *p),
                _ => continue,
            };
            if kind.starts_with('A') || kind.starts_with('R') {
                let first = git(&["show", &format!("{c}:{path}")])
                    .ok()
                    .and_then(|s| s.lines().next().map(str::to_string));
                check_new_path(path, first.as_deref(), cfg, &mut f, &at);
            }
        }
        let diff = git(&[
            "show",
            "--format=",
            "--unified=0",
            "--no-color",
            "--no-ext-diff",
            c,
        ])?;
        for (p, l) in added_lines(&diff) {
            check_line(&p, &l, rules, cfg, &mut f, &at);
        }
    }

    // Whole tree at head: nothing forbidden may exist, whenever it was added.
    for p in git(&["ls-tree", "-r", "--name-only", &head])?.lines() {
        if cfg.allowed(p) {
            continue;
        }
        if let Some(e) = ext_of(p) {
            if FORBIDDEN_EXT.contains(&e.to_ascii_lowercase().as_str()) {
                f.add(format!("tree {p}: .{e} files are not allowed (Rust only)"));
            }
        }
        if SECRET_FILES.contains(&basename(p)) {
            f.add(format!("tree {p}: credential file is tracked"));
        }
    }

    println!(
        "repo-guard: checked {} commit(s) and the tree at {}",
        commits.len(),
        &head[..10]
    );
    Ok(f.report("CI"))
}

fn install() -> Result<ExitCode, String> {
    if let Ok(hp) = git(&["config", "--get", "core.hooksPath"]) {
        if !hp.trim().is_empty() {
            return Err(format!(
                "core.hooksPath is set to `{}`; run `git config --unset core.hooksPath` first",
                hp.trim()
            ));
        }
    }
    let hooks = PathBuf::from(git(&["rev-parse", "--git-path", "hooks"])?.trim());
    fs::create_dir_all(&hooks).map_err(|e| format!("mkdir {}: {e}", hooks.display()))?;
    let me = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let bytes = fs::read(&me).map_err(|e| format!("read {}: {e}", me.display()))?;
    for name in ["pre-commit", "commit-msg"] {
        let dst = hooks.join(name);
        if let Ok(old) = fs::read(&dst) {
            if old != bytes {
                let bak = hooks.join(format!("{name}.pre-repo-guard"));
                if !bak.exists() {
                    fs::rename(&dst, &bak).map_err(|e| format!("backup {}: {e}", dst.display()))?;
                    println!("backed up existing {name} to {}", bak.display());
                }
            }
        }
        fs::write(&dst, &bytes).map_err(|e| format!("write {}: {e}", dst.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dst, fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("chmod {}: {e}", dst.display()))?;
        }
        println!("installed {}", dst.display());
    }
    Ok(ExitCode::SUCCESS)
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: repo-guard install | ci <base-sha> <head-sha> | check-msg <file> | pre-commit\n\
         (as a hook it is invoked as `pre-commit` or `commit-msg <file>`)"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let invoked = Path::new(&args[0])
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    let root = match repo_root() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("repo-guard: {e}");
            return ExitCode::from(2);
        }
    };
    let cfg = Config::load(&root);
    let rules = Rules::new();

    let result = match (invoked.as_str(), args.get(1).map(String::as_str)) {
        ("pre-commit", _) => pre_commit(&rules, &cfg),
        ("commit-msg", Some(p)) => commit_msg(p, &rules, &cfg),
        (_, Some("pre-commit")) => pre_commit(&rules, &cfg),
        (_, Some("check-msg")) => match args.get(2) {
            Some(p) => commit_msg(p, &rules, &cfg),
            None => return usage(),
        },
        (_, Some("ci")) => match (args.get(2), args.get(3)) {
            (Some(b), Some(h)) => ci(b, h, &rules, &cfg),
            _ => return usage(),
        },
        (_, Some("install")) => install(),
        _ => return usage(),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("repo-guard: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribution_patterns() {
        let r = Rules::new();
        let hit = |s: &str| r.attribution.iter().any(|re| re.is_match(s));
        assert!(hit("Co-Authored-By: Claude Opus <noreply@anthropic.com>"));
        assert!(hit(
            "🤖 Generated with [Claude Code](https://claude.com/claude-code)"
        ));
        assert!(hit("Claude-Session: https://claude.ai/code/session_x"));
        assert!(hit("co-authored-by: Devin AI <devin@cognition.ai>"));
        assert!(!hit("feat(kappa): Claude-free wording about compatibility"));
        assert!(!hit("Co-Authored-By: Dan Lampe <dan@example.com>"));
    }

    #[test]
    fn conventional_subjects() {
        let r = Rules::new();
        assert!(r.conventional.is_match("feat(cores): add tile fit"));
        assert!(r.conventional.is_match("fix: off-by-one"));
        assert!(r.conventional.is_match("feat(api)!: break it"));
        assert!(!r.conventional.is_match("Updated stuff"));
        assert!(!r.conventional.is_match("feat(cores):missing space"));
    }

    #[test]
    fn added_line_parser() {
        let d = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -0,0 +1 @@\n+hello\n\
                 diff --git a/y b/y\n--- a/y\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n";
        assert_eq!(added_lines(d), vec![("x".to_string(), "hello".to_string())]);
    }

    #[test]
    fn allowlist() {
        let c = Config {
            allow: vec!["tools/repo-guard/".into(), "a/b.sh".into()],
            authors: Vec::new(),
            conventional: true,
        };
        assert!(c.allowed("tools/repo-guard/src/main.rs"));
        assert!(c.allowed("a/b.sh"));
        assert!(!c.allowed("a/b.shx"));
    }
}
