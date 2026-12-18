// SPDX-License-Identifier: Apache-2.0
//! secret-scan — gitleaks wrapper (Rust port of .github/secret-scan.sh
//! plus its self-test secret-scan-test.sh).
//!
//!   secret-scan files FOLDER        the files as they are now
//!   secret-scan commits RANGE       every commit in the range
//!   secret-scan push BEFORE AFTER   the commits of a push to a branch
//!   secret-scan history             every commit of every branch and tag
//!   secret-scan --self-test         planted-key tests in temporary repos
//!
//! Exit code 9 means a secret was found. 1 means the scan could not
//! finish ("The scan did not finish: ..."). Any other code is an error.
//!
//! GITLEAKS is the program (default: "gitleaks" on PATH); GITLEAKS_RULES
//! is its default rules file (required). The rules file is rewritten
//! before use: the upstream [allowlist].paths list is replaced by the
//! lock-file/.git skip list, and the run fails if the file carries a
//! second allowlist table (a later version cannot smuggle skips back).
//!
//! It does not find a secret that is split into parts, in a Git LFS
//! object, or inside an archive, a PDF or another binary format in
//! "files" mode. Nothing here prints a secret: gitleaks runs --redact.

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const LOCK_ENTRY: &str =
    "    '''(?:^|/)(?:\\.git/|(?:Cargo\\.lock|go\\.sum|yarn\\.lock|package-lock\\.json|pnpm-lock\\.yaml)$)''',";

// ------------------------------------------------------------------ utils ---

/// The `(^| )(ERR|FTL) ` check from run(): gitleaks can exit 0 while
/// still reporting an error, so an ERR/FTL token is a failure too.
fn has_err_ftl(out: &str) -> bool {
    out.lines().any(|l| {
        l.starts_with("ERR ") || l.starts_with("FTL ") || l.contains(" ERR ") || l.contains(" FTL ")
    })
}

/// `leaks found: <nonzero digit>` — the found-marker in gitleaks output.
fn leaks_found(out: &str) -> bool {
    const MARK: &str = "leaks found: ";
    out.match_indices(MARK).any(|(i, _)| {
        out[i + MARK.len()..]
            .chars()
            .next()
            .is_some_and(|c| ('1'..='9').contains(&c))
    })
}

fn git(args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git {} failed", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_ok(args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

struct Work(PathBuf);

impl Work {
    fn new(tag: &str) -> Result<Work, String> {
        let dir = env::temp_dir().join(format!("secret-scan-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        Ok(Work(dir))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ------------------------------------------------------------------ rules ---

/// Rewrite the upstream rules: replace the first [allowlist].paths
/// array with the lock-file skip list only. Fail if there is no such
/// array, a second [allowlist], or any [[allowlists]] table.
fn build_rules(src: &Path, dst: &Path) -> Result<(), String> {
    let text = fs::read_to_string(src).map_err(|_| "cannot read the rules".to_string())?;
    let mut out = String::with_capacity(text.len() + 256);
    let mut table = String::new();
    let mut seen = false;
    let mut done = false;
    let mut skip = false;
    let mut extra = false;
    for line in text.lines() {
        if line.starts_with('[') {
            let t = line.split_whitespace().next().unwrap_or("").to_string();
            if t == "[[allowlists]]" || (t == "[allowlist]" && seen) {
                extra = true;
            }
            if t == "[allowlist]" {
                seen = true;
            }
            table = t;
        }
        if table == "[allowlist]" && !done && line.starts_with("paths = [") {
            out.push_str(line);
            out.push('\n');
            out.push_str(LOCK_ENTRY);
            out.push('\n');
            skip = true;
            continue;
        }
        if skip && line.starts_with(']') {
            skip = false;
            done = true;
        }
        if !skip {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !done || extra {
        return Err("cannot read the rules".into());
    }
    fs::write(dst, out).map_err(|e| format!("cannot write rules: {e}"))
}

// ------------------------------------------------------------------- scan ---

struct Scan {
    gitleaks: String,
    rules_dst: PathBuf,
}

impl Scan {
    /// Read GITLEAKS / GITLEAKS_RULES and rewrite the rules into `work`.
    fn prepare(work: &Work) -> Result<Scan, String> {
        Self::prepare_with(
            &env::var("GITLEAKS").unwrap_or_else(|_| "gitleaks".into()),
            &env::var("GITLEAKS_RULES").map_err(|_| "GITLEAKS_RULES is not set".to_string())?,
            work,
        )
    }

    fn prepare_with(gitleaks: &str, rules_src: &str, work: &Work) -> Result<Scan, String> {
        let rules_dst = work.0.join("rules.toml");
        build_rules(Path::new(rules_src), &rules_dst)?;
        Ok(Scan {
            gitleaks: gitleaks.into(),
            rules_dst,
        })
    }

    /// gitleaks <args> <options>; returns (exit code, combined output).
    fn run(&self, args: &[&str], stdin_data: Option<&[u8]>) -> Result<(i32, String), String> {
        let mut cmd = Command::new(&self.gitleaks);
        cmd.args(args)
            .arg("--redact")
            .arg("--no-banner")
            .arg("--no-color")
            .arg("--exit-code")
            .arg("9")
            .arg("--ignore-gitleaks-allow")
            .arg("--config")
            .arg(&self.rules_dst)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if stdin_data.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("cannot run gitleaks: {e}"))?;
        if let Some(d) = stdin_data {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(d);
            }
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("cannot run gitleaks: {e}"))?;
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        let code = out.status.code().unwrap_or(1);
        if code == 0 && has_err_ftl(&text) {
            return Err("gitleaks reported an error".into());
        }
        Ok((code, text))
    }

    fn files(&self, dir: &str) -> Result<(i32, String), String> {
        if !Path::new(dir).is_dir() {
            return Err("there is no such folder".into());
        }
        self.run(&["dir", dir], None)
    }

    /// -m compares a merge with each parent, because gitleaks cannot
    /// read a combined comparison. --text searches files marked binary.
    fn commits(&self, range: &str) -> Result<(i32, String), String> {
        let shallow = git(&["rev-parse", "--is-shallow-repository"]).unwrap_or_default();
        if shallow.trim() != "false" {
            return Err("some commits are not here".into());
        }
        let mut log_args = vec!["log", "--format=%H%n%B"];
        log_args.extend(range.split_whitespace());
        let messages = git(&log_args).map_err(|_| "cannot read the commit messages".to_string())?;

        let mut out = String::new();
        let log_opts = format!("--log-opts=-m --text {range}");
        let (mut found, o) = self.run(&["git", ".", &log_opts], None)?;
        out.push_str(&o);
        if found != 0 && found != 9 {
            return Ok((found, out));
        }
        // A commit message can hold a secret too.
        let (c2, o2) = self.run(&["stdin"], Some(messages.as_bytes()))?;
        out.push_str(&o2);
        if c2 == 9 {
            found = 9;
        } else if c2 != 0 {
            return Ok((1, out));
        }
        Ok((found, out))
    }

    /// A new branch has no "before". After a forced push, "before" is
    /// not part of the branch. Search everything in both cases.
    fn push(&self, before: &str, after: &str) -> Result<(i32, String), String> {
        if git_ok(&["merge-base", "--is-ancestor", before, after]) {
            self.commits(&format!("{before}..{after}"))
        } else {
            self.commits("--all --full-history")
        }
    }

    fn history(&self) -> Result<(i32, String), String> {
        self.commits("--all --full-history")
    }
}

// --------------------------------------------------------------- self test ---

fn self_test() -> i32 {
    let work = match Work::new("test") {
        Ok(w) => w,
        Err(e) => {
            eprintln!("The scan did not finish: {e}");
            return 1;
        }
    };
    let mut t = Tester {
        work: &work,
        repo: work.0.join("repo"),
        host_root: git(&["rev-parse", "--show-toplevel"])
            .unwrap_or_default()
            .trim()
            .to_string(),
        key: format!("id = \"AKIAQZ7XKJ2P{}\"", "W5VM3TRB"),
        marker: "W5VM3TRB",
        failed: 0,
    };

    t.fresh();
    t.write("a.txt", "clean\n");
    t.save("clean");
    t.expect("clean", "clean files", &["files", "."]);
    let base = t.head();
    t.expect(
        "clean",
        "clean commits",
        &["commits", &format!("{base}..HEAD")],
    );

    for file in [
        "a.txt",
        "a.svg",
        "a.gltf",
        "a.bin",
        "a.pdf",
        "vendor/github.com/a.go",
        "node_modules/a.js",
        "my-gitleaks.toml",
    ] {
        t.fresh();
        let base = t.head();
        t.write(file, &t.key.clone());
        t.expect("found", &format!("{file}: files"), &["files", "."]);
        t.save("key");
        t.expect(
            "found",
            &format!("{file}: commits"),
            &["commits", &format!("{base}..HEAD")],
        );
    }

    t.fresh();
    t.write(".git/planted", &t.key.clone());
    t.write("Cargo.lock", &t.key.clone());
    t.expect("clean", "a key in .git or a lock file", &["files", "."]);
    t.write(".github/a.txt", &t.key.clone());
    t.expect("found", "a key in .github", &["files", "."]);
    fs::remove_file(t.repo.join(".github/a.txt")).ok();
    t.write("foo.git/a.txt", &t.key.clone());
    t.expect("found", "a key in a folder named foo.git", &["files", "."]);
    fs::remove_file(t.repo.join("foo.git/a.txt")).ok();
    t.write("Cargo.lock.bak", &t.key.clone());
    t.expect("found", "a key in Cargo.lock.bak", &["files", "."]);

    t.fresh();
    let base = t.head();
    t.write("a.txt", "plain\n");
    t.save(&format!("the key is {}", t.key.clone()));
    t.expect(
        "found",
        "a key in a commit message",
        &["commits", &format!("{base}..HEAD")],
    );

    t.fresh();
    let base = t.head();
    t.write("a.txt", &format!("{} # gitleaks:allow", t.key.clone()));
    t.expect("found", "an allow comment: files", &["files", "."]);
    t.save("key");
    t.expect(
        "found",
        "an allow comment: commits",
        &["commits", &format!("{base}..HEAD")],
    );

    t.fresh();
    t.write(".gitleaks.toml", "[allowlist]\npaths = [\".*\"]\n");
    t.write("a.txt", &t.key.clone());
    t.expect(
        "found",
        "a settings file in the repository",
        &["files", "."],
    );

    t.fresh();
    let base = t.head();
    t.add_then_remove();
    t.expect("clean", "added, then removed: files", &["files", "."]);
    t.expect(
        "found",
        "added, then removed: commits",
        &["commits", &format!("{base}..HEAD")],
    );
    t.expect(
        "found",
        "added, then removed: push",
        &["push", &base, "HEAD"],
    );
    t.expect("found", "added, then removed: history", &["history"]);

    t.fresh();
    t.add_then_remove();
    let after = t.head();
    t.write("b.txt", "more\n");
    t.save("more");
    t.expect(
        "clean",
        "a later push does not repeat an old finding",
        &["push", &after, "HEAD"],
    );
    t.expect(
        "found",
        "a push of a new branch",
        &["push", "0000000000000000000000000000000000000000", "HEAD"],
    );
    t.expect(
        "found",
        "a forced push",
        &["push", "0123456789012345678901234567890123456789", "HEAD"],
    );

    t.fresh();
    t.git_in_repo(&["switch", "-qc", "other"]);
    t.add_then_remove();
    t.git_in_repo(&["switch", "-q", "main"]);
    t.expect("found", "history of another branch", &["history"]);

    t.fresh();
    let base = t.head();
    t.write(".gitattributes", "*.txt binary\n");
    t.add_then_remove();
    t.expect(
        "found",
        "a file marked binary",
        &["commits", &format!("{base}..HEAD")],
    );

    let main_head = t.merge_with("main", "other.txt", "evil.txt");
    t.expect(
        "found",
        "a key that only a merge added",
        &["commits", &format!("{main_head}..HEAD")],
    );
    let main_head = t.merge_with("main", "shared.txt", "shared.txt");
    t.expect(
        "found",
        "a key in a resolved conflict",
        &["commits", &format!("{main_head}..HEAD")],
    );

    t.fresh();
    t.add_then_remove();
    let short = t.work.0.join("repo/short");
    let _ = git(&[
        "clone",
        "-q",
        "--depth",
        "1",
        &format!("file://{}", t.repo.display().to_string().replace('\\', "/")),
        &short.display().to_string(),
    ]);
    if short.is_dir() {
        let _ = env::set_current_dir(&short);
        t.expect(
            "unfinished",
            "a history that is cut short",
            &["commits", "HEAD"],
        );
        let _ = env::set_current_dir(&t.repo);
    }

    t.fresh();
    let missing = t.work.0.join("missing").display().to_string();
    t.expect(
        "unfinished",
        "a folder that does not exist",
        &["files", &missing],
    );
    t.expect(
        "unfinished",
        "a commit range that does not exist",
        &["commits", "missing..HEAD"],
    );

    // Rules failures: the rewritten file must carry exactly one skip list.
    let rules_src = env::var("GITLEAKS_RULES").unwrap_or_default();
    let bad = t.work.0.join("rules-empty");
    fs::write(&bad, "no list here\n").ok();
    t.expect_rules(
        "unfinished",
        "rules without a skip list",
        &bad,
        &["files", "."],
    );
    let orig = fs::read_to_string(&rules_src).unwrap_or_default();
    let bad = t.work.0.join("rules-array");
    fs::write(
        &bad,
        format!("{orig}\n[[allowlists]]  # extra\npaths = [\".*\"]\n"),
    )
    .ok();
    t.expect_rules(
        "unfinished",
        "rules with a second skip list",
        &bad,
        &["files", "."],
    );
    let bad = t.work.0.join("rules-second");
    fs::write(
        &bad,
        format!("{orig}\n[allowlist] # again\npaths = [\".*\"]\n"),
    )
    .ok();
    t.expect_rules(
        "unfinished",
        "rules with a second global list",
        &bad,
        &["files", "."],
    );

    t.check_workflow();
    t.failed
}

struct Tester<'a> {
    work: &'a Work,
    repo: PathBuf,
    host_root: String,
    key: String,
    marker: &'a str,
    failed: i32,
}

impl Tester<'_> {
    fn fresh(&mut self) {
        let _ = fs::remove_dir_all(&self.repo);
        fs::create_dir_all(&self.repo).unwrap();
        let _ = env::set_current_dir(&self.repo);
        git(&["init", "-q", "-b", "main", "."]).ok();
        git(&["config", "core.hooksPath", "/dev/null"]).ok();
        git(&["config", "user.name", "test"]).ok();
        git(&["config", "user.email", "test@example.invalid"]).ok();
        self.write("base.txt", "base\n");
        self.save("base");
    }

    fn head(&self) -> String {
        git(&["rev-parse", "HEAD"])
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    fn save(&self, msg: &str) {
        git(&["add", "-A"]).ok();
        git(&["commit", "-qm", msg]).ok();
    }

    fn write(&self, path: &str, content: &str) {
        let p = self.repo.join(path);
        if let Some(d) = p.parent() {
            fs::create_dir_all(d).ok();
        }
        fs::write(p, format!("{content}\n")).unwrap();
    }

    fn add_then_remove(&self) {
        self.write("a.txt", &self.key);
        self.save("key");
        git(&["rm", "-q", "a.txt"]).ok();
        self.save("clean");
    }

    /// main and change both edit one file; returns MAIN's head.
    fn merge_with(&mut self, _on_main: &str, file_on_main: &str, file_with_key: &str) -> String {
        self.fresh();
        self.git_in_repo(&["switch", "-qc", "change"]);
        self.write("shared.txt", "change\n");
        self.save("change");
        self.git_in_repo(&["switch", "-q", "main"]);
        self.write(file_on_main, "main\n");
        self.save("main");
        let main = self.head();
        self.git_in_repo(&["switch", "-q", "change"]);
        let _ = git(&["merge", "-q", "--no-commit", "main"]);
        self.write(file_with_key, &self.key);
        self.save("merge");
        self.write(file_with_key, "clean\n");
        self.save("clean");
        main
    }

    fn git_in_repo(&self, args: &[&str]) {
        let _ = env::set_current_dir(&self.repo);
        git(args).ok();
    }

    fn scan(&self, args: &[&str]) -> (i32, String) {
        self.scan_rules(&env::var("GITLEAKS_RULES").unwrap_or_default(), args)
    }

    fn scan_rules(&self, rules_src: &str, args: &[&str]) -> (i32, String) {
        let w = match Work::new("case") {
            Ok(w) => w,
            Err(e) => return (1, format!("The scan did not finish: {e}")),
        };
        let gitleaks = env::var("GITLEAKS").unwrap_or_else(|_| "gitleaks".into());
        let scan = match Scan::prepare_with(&gitleaks, rules_src, &w) {
            Ok(s) => s,
            Err(e) => return (1, format!("The scan did not finish: {e}")),
        };
        let result = match args {
            ["files", d] => scan.files(d),
            ["commits", r] => scan.commits(r),
            ["push", b, a] => scan.push(b, a),
            ["history"] => scan.history(),
            _ => return (2, "usage".into()),
        };
        match result {
            Ok((code, out)) => (code, out),
            Err(e) => (1, format!("The scan did not finish: {e}")),
        }
    }

    fn report(&mut self, name: &str, why: &str) {
        if why == "ok" {
            println!("ok   {name}");
        } else {
            println!("FAIL {name}: {why}");
            self.failed = 1;
        }
    }

    fn expect(&mut self, want: &str, name: &str, args: &[&str]) {
        let (code, output) = self.scan(args);
        self.judge(want, name, code, &output);
    }

    fn expect_rules(&mut self, want: &str, name: &str, rules: &Path, args: &[&str]) {
        let (code, output) = self.scan_rules(&rules.display().to_string(), args);
        self.judge(want, name, code, &output);
    }

    fn judge(&mut self, want: &str, name: &str, code: i32, output: &str) {
        let got = match code {
            0 => "clean",
            1 if output.contains("The scan did not finish") => "unfinished",
            9 if leaks_found(output) => "found",
            _ => "unknown",
        };
        if output.contains(self.marker) {
            self.report(name, "the scan printed the key");
        } else if got == want {
            self.report(name, "ok");
        } else {
            self.report(name, &format!("{got} (exit {code}), want {want}"));
        }
    }

    /// The download step must be exactly this, so that both files are
    /// verified before use. Change it here too when it changes on purpose.
    fn check_workflow(&mut self) {
        const EXPECTED: &str = r#"      - name: download gitleaks and its rules, and verify both
        run: |
          get() { curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 -o "$RUNNER_TEMP/$1" "$2"; }
          get gitleaks.tgz "https://github.com/gitleaks/gitleaks/releases/download/v${GITLEAKS_VERSION}/gitleaks_${GITLEAKS_VERSION}_linux_x64.tar.gz"
          get rules.toml "https://raw.githubusercontent.com/gitleaks/gitleaks/v${GITLEAKS_VERSION}/config/gitleaks.toml"
          cd "$RUNNER_TEMP"
          printf '%s  %s\n' "$GITLEAKS_SHA256" gitleaks.tgz "$GITLEAKS_RULES_SHA256" rules.toml | sha256sum --check --strict
          tar -xzf gitleaks.tgz gitleaks
          echo "GITLEAKS=$RUNNER_TEMP/gitleaks" >> "$GITHUB_ENV"
          echo "GITLEAKS_RULES=$RUNNER_TEMP/rules.toml" >> "$GITHUB_ENV"
"#;
        let path = Path::new(&self.host_root).join(".github/workflows/secret-scan.yml");
        let text = fs::read_to_string(&path).unwrap_or_default();
        // The step runs from "- name: download gitleaks" to the next "- name:".
        let mut step = String::new();
        let mut on = false;
        for line in text.lines() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if on && line.starts_with("      - name: ") && !line.contains("download gitleaks") {
                break;
            }
            if line.contains("download gitleaks and its rules") {
                on = true;
            }
            if on {
                step.push_str(line);
                step.push('\n');
            }
        }
        let pins = text
            .lines()
            .filter(|l| {
                let l = l.trim();
                (l.starts_with("GITLEAKS_SHA256:") || l.starts_with("GITLEAKS_RULES_SHA256:"))
                    && l.ends_with('"')
                    && l.len() >= 68
                    && l[l.len() - 65..l.len() - 1]
                        .chars()
                        .all(|c| c.is_ascii_hexdigit())
            })
            .count();
        if step != EXPECTED || pins != 2 {
            self.report(
                "the workflow verifies its downloads",
                "the download step or a pinned hash changed",
            );
        } else if text.contains("continue-on-error")
            || text.contains("set +e")
            || text.contains("shell:")
        {
            self.report(
                "the workflow verifies its downloads",
                "a step may ignore a failure",
            );
        } else {
            self.report("the workflow verifies its downloads", "ok");
        }
    }
}

// -------------------------------------------------------------------- main ---

fn usage() -> ExitCode {
    eprintln!(
        "usage: secret-scan files FOLDER | commits RANGE | push BEFORE AFTER | history | --self-test"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args == ["--self-test"] {
        return ExitCode::from(self_test() as u8);
    }
    let work = match Work::new("run") {
        Ok(w) => w,
        Err(e) => {
            eprintln!("The scan did not finish: {e}");
            return ExitCode::from(1);
        }
    };
    let scan = match Scan::prepare(&work) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("The scan did not finish: {e}");
            return ExitCode::from(1);
        }
    };
    let result = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["files", d] => scan.files(d),
        ["commits", r] => scan.commits(r),
        ["push", b, a] => scan.push(b, a),
        ["history"] => scan.history(),
        _ => return usage(),
    };
    match result {
        Ok((code, out)) => {
            print!("{out}");
            ExitCode::from(code as u8)
        }
        Err(e) => {
            eprintln!("The scan did not finish: {e}");
            ExitCode::from(1)
        }
    }
}
