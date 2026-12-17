use tidy_substack::draftbridge::{DeliveryStatus, Draft, DraftOutbox, FileOutbox, render_body};

fn draft() -> Draft {
    Draft {
        issue_id: "issue-01".into(),
        title: "Who decides?".into(),
        subtitle: "An editorial draft".into(),
        author: "Rudy Martin".into(),
        body_markdown: "## Heading\n\n**Evidence:** [Source](https://example.org)".into(),
    }
}

#[test]
fn prepare_verify_and_reuse() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileOutbox::new(dir.path()).unwrap();
    let record = store.prepare(&draft()).unwrap();
    assert!(!record.reused_existing);
    assert_eq!(
        record.manifest.delivery_status,
        DeliveryStatus::PreparedLocally
    );
    assert!(!record.manifest.remote_draft_verified);
    assert!(record.manifest.remote_draft_id.is_none());
    assert!(record.packet_path.join("body.html").is_file());
    let repeated = store.prepare(&draft()).unwrap();
    assert!(repeated.reused_existing);
    assert_eq!(repeated.manifest, record.manifest);
    assert_eq!(store.list().unwrap().len(), 1);
    let handoff = store
        .handoff("issue-01", &record.manifest.revision)
        .unwrap();
    assert!(handoff.body_html.contains("<strong>Evidence:</strong>"));
    assert_eq!(handoff.body_markdown, draft().body_markdown);
    assert!(!handoff.receipt.manifest.remote_draft_verified);
}

#[test]
fn edited_draft_creates_a_new_revision_without_overwriting() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileOutbox::new(dir.path()).unwrap();
    let first = store.prepare(&draft()).unwrap();
    let mut edited = draft();
    edited.body_markdown.push_str("\n\nA revision.");
    let second = store.prepare(&edited).unwrap();
    assert_ne!(first.manifest.revision, second.manifest.revision);
    assert_eq!(store.list().unwrap().len(), 2);
    assert_eq!(
        store
            .get("issue-01", &first.manifest.revision)
            .unwrap()
            .manifest,
        first.manifest
    );
}

#[test]
fn tampered_packet_fails_verification() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileOutbox::new(dir.path()).unwrap();
    let record = store.prepare(&draft()).unwrap();
    std::fs::write(record.packet_path.join("body.md"), "Changed").unwrap();
    assert!(store.get("issue-01", &record.manifest.revision).is_err());
    assert!(store.prepare(&draft()).is_err());
    assert!(store.list().is_err());
}

#[test]
fn reject_path_traversal_and_empty_content() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileOutbox::new(dir.path()).unwrap();
    for invalid in ["../outside", "a/b", "CON", "nul", "com1", ".x", ""] {
        let mut d = draft();
        d.issue_id = invalid.into();
        assert!(store.prepare(&d).is_err());
    }
    let mut empty = draft();
    empty.body_markdown.clear();
    assert!(store.prepare(&empty).is_err());
}

#[test]
fn sanitize_html_and_prevent_remote_image_loads() {
    let html = render_body(
        "<script>alert(1)</script>\n\n![tracking](https://example.org/pixel.png)\n\n[unsafe](javascript:alert(1))\n\n**Safe**",
    );
    assert!(!html.contains("<script"));
    assert!(!html.contains("<img"));
    assert!(!html.contains("href=\"javascript:"));
    assert!(html.contains("<strong>Safe</strong>"));
}
