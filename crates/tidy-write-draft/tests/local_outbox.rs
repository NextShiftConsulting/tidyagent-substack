use serde_json::Value;
use std::process::Command;

#[test]
fn local_outbox_is_idempotent_without_credentials_or_network() {
    let root = std::env::temp_dir().join(format!(
        "tidy-draft-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let work = root.join("outbox");
    std::fs::create_dir(&root).unwrap();
    let source = root.join("synthetic.md");
    std::fs::write(&source, "**Synthetic editorial example.**").unwrap();

    let run = || {
        Command::new(env!("CARGO_BIN_EXE_tidy-write-draft"))
            .args(["--outbox"])
            .arg(&work)
            .args([
                "--issue-id",
                "test-001",
                "--author",
                "Editor",
                "--title",
                "Example",
                "--file",
            ])
            .arg(&source)
            .env_remove("SUBSTACK_EMAIL")
            .env_remove("SUBSTACK_PASSWORD")
            .env("SUBSTACK_PUBLICATION_URL", "invalid-url")
            .env("TIDY_SUBSTACK_API", "invalid-url")
            .output()
            .unwrap()
    };

    let first = run();
    let second = run();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(first.status.success());
    assert!(second.status.success());
    let first: Value = serde_json::from_slice(&first.stdout).unwrap();
    let second: Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(first["manifest"]["delivery_status"], "prepared_locally");
    assert_eq!(first["manifest"]["remote_draft_verified"], false);
    assert!(first["manifest"]["remote_draft_id"].is_null());
    assert_eq!(first["manifest"], second["manifest"]);
    assert_eq!(first["reused_existing"], false);
    assert_eq!(second["reused_existing"], true);
}
