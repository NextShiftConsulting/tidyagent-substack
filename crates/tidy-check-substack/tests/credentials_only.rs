use serde_json::Value;
use std::process::Command;

#[test]
fn presence_probe_never_verifies_remote_access_or_prints_values() {
    let run = |with_placeholder: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tidy-check-substack"));
        command
            .arg("--credentials-only")
            .env_remove("SUBSTACK_EMAIL")
            .env_remove("SUBSTACK_PASSWORD")
            .env("SUBSTACK_PUBLICATION_URL", "synthetic-url")
            .env("TIDY_SUBSTACK_API", "invalid-url");
        if with_placeholder {
            command
                .env("SUBSTACK_EMAIL", "fixture@example.test")
                .env("SUBSTACK_PASSWORD", "synthetic-placeholder");
        }
        command.output().unwrap()
    };
    let missing = run(false);
    let present = run(true);
    assert_eq!(missing.status.code(), Some(77));
    assert!(present.status.success());
    for result in [missing, present] {
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(!text.contains("synthetic-placeholder"));
        assert!(!text.contains("synthetic-url"));
        let proof: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(proof["contract"], "credential-presence-only");
        assert_eq!(proof["remote_access_verified"], false);
    }
}
