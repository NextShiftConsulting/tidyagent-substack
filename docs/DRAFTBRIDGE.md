# DraftBridge editorial workflow

The cookbook has two distinct operation modes. Existing online commands use
Substack's **unofficial** internal interface; their existence is not evidence
that an automated write is supported or authorized. The weekly editorial job
must use the local DraftBridge outbox until an authorized write interface is
available and independently verified. It must never publish, schedule, send,
or automatically fall back to an online command after an access error.

## Local recipes (no credentials, no HTTP)

Run from a trusted, access-controlled directory outside the repository,
on the host that holds the editorial queue:

```sh
tidy-write-draft --outbox ./outbox --issue-id issue-001 --author "Editorial team" --title "Example" --subtitle "Review copy" --file article.md
tidy-list-drafts --outbox ./outbox --limit 100
tidy-read-draft --outbox ./outbox --issue-id issue-001 --revision <revision-from-receipt>
```

Use the stable issue identifier for each weekly edition. Each write returns
a JSON receipt with a SHA-256 revision and content hashes, and
`delivery_status: "prepared_locally"`, `remote_draft_id: null`,
`remote_draft_verified: false`. A byte-identical retry reuses the packet;
a changed draft makes a new immutable revision. Reads validate the packet
before returning an editorial handoff. Sanitized HTML removes active content
and remote image loads; Markdown is preserved. The output location
contains unpublished content, not credentials, and must not be committed
or shared indiscriminately. Use a directory trusted against concurrent local
writers; hashes detect changed content, not a malicious owner of the directory.

To complete the handoff, open the authorized publication editor, copy the
title, subtitle and body, and verify that the article is in **Drafts**.
Only the editor can authorize publication. A local receipt must never be
reported as a remote draft. Remote delivery is explicitly out of scope
pending a supported and authorized write mechanism.

## Credential infrastructure

Follow the same launch-only injection convention as tidyagent-slack. The
credential gateway resolves logical names and injects the child environment;
the adapter must never read a credential store, a browser profile, or a
dotenv file. The current legacy engine's contract includes these names:

| Name | Purpose |
|---|---|
| `SUBSTACK_SESSION_TOKEN` | Legacy session credential; rotation and access policy are the credential owner's responsibility. |
| `SUBSTACK_PUBLICATION_URL` | Publication target, not a secret. |
| `TIDY_SUBSTACK_API` | Test seam only; not part of the production credential contract. |

Run `tidy-check-substack --credentials-only` inside the credential gateway's
normal child-process launch boundary to validate **presence only**. This
returns names, present/missing status, and `remote_access_verified: false`.
It does not prove a credential valid, an identity authorized, or a draft
saved. Do not supply a session copied from a chat or expose credentials in
a command, config, log or Git repository. Leave the local weekly job
uncredentialed. Provisioning a remote credential and enabling delivery
require separate owner authorization and a supported integration.

## Password-based adapter candidate (not implemented)

The maintained community `python-substack` package documents a convenient
email/password + publication URL interface and a Markdown-to-unpublished-draft
operation. It is a reference for the Rust interface, not an official Substack
write API or a production dependency.

If an acceptable authenticated write interface becomes available, propose
`SUBSTACK_EMAIL`, `SUBSTACK_PASSWORD`, and `SUBSTACK_PUBLICATION_URL`
as distinct launch-injected names. The application must not load a dotenv file,
persist a session, automate around an access denial, or treat the presence
check as valid login. Test only against a publication the credential owner
explicitly authorizes; use a synthetic draft and verify its returned identity
and unpublished state by reading it back. Require manual handling of any
sign-in challenge. A 401/403 or human verification requirement is a permission
blocker, not a retry or a reason to switch authentication methods.

Reference: [python-substack authentication](https://github.com/ma2za/python-substack/blob/main/docs/authentication.md)
and [draft-only Markdown interface](https://pypi.org/project/python-substack/).

## Release gate

- Verify format, Clippy, and the workspace tests using the Rust toolchain.
- Regenerate and commit Cargo.lock on an approved build host.
- Verify the local recipes without an injected credential and without egress.
- Verify identical and edited revisions, tampering rejection, safe HTML,
  and that local receipts never claim a remote draft.
- Before enabling a future remote adapter, require a publication-bound
  credential, a least-privilege draft-write capability, explicit approval,
  an idempotency strategy and a verified read-back receipt. On permission
  failure stop; on ambiguous writes reconcile before any retry.
