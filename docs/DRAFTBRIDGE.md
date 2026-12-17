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

## Credential infrastructure and session scope

The launch boundary remains `r-swarm-auth` → `tidy-auth` / `tidy-run` →
cookbook process environment. The cookbook's `DOMAIN` and `ENV_VARS` are
collected by the existing composition root. No new credential store.

| Name | Meaning |
|---|---|
| `SUBSTACK_EMAIL` | Account identifier |
| `SUBSTACK_PASSWORD` | Account password |
| `SUBSTACK_PUBLICATION_URL` | Exact publication origin (HTTPS) |
| `TIDY_SUBSTACK_API` | Retained optional legacy name; production rejects any override |

The production adapter creates a process-local cookie jar, submits the
password only to the fixed Substack issuer, checks the account's publication
membership, and does not follow redirects. It refuses a missing or ambiguous
publication, permission denial, or response requiring human review. URL scope
and cookie domain policy must both match; no session forwarding to custom domains.
The server session is not equivalent to an AWS STS policy: our client
enforces a separate draft-only write allowlist. Never persist cookies or
passwords. `tidy-check-substack --credentials-only` is a name-presence check,
not a proof of successful login. `tidy-check-substack` establishes the session
and verifies publication membership.

With an approved credential-enabled runner, check membership and then run the
synthetic draft test, not a production publication or release command. For
example (logical names may differ in the credential infrastructure):

```sh
r-swarm-auth run --env SUBSTACK_EMAIL --env SUBSTACK_PASSWORD --env SUBSTACK_PUBLICATION_URL -- tidy-run --domain substack -- tidy-check-substack
r-swarm-auth run --env SUBSTACK_EMAIL --env SUBSTACK_PASSWORD --env SUBSTACK_PUBLICATION_URL -- tidy-run --domain substack -- tidy-write-draft --title "Integration test — unpublished" --file synthetic.md
```

The write performs the readback in the same session, and returns the draft ID
only after matching its title and editor document. A permission failure is
terminal. An ambiguous write requires reconciliation. No credential values
are logged. Live access must be verified independently, and no browser
sessions are imported.

Reference: [python-substack authentication](https://github.com/ma2za/python-substack/blob/main/docs/authentication.md).
The interface is unofficial; an interactive challenge or denied action
requires human review. This repository's CI uses synthetic local fixtures only.

## Release gate

- Verify format, Clippy, and the workspace tests using the Rust toolchain.
- Regenerate and commit Cargo.lock on an approved build host.
- Verify the local recipes without an injected credential and without egress.
- Verify identical and edited revisions, tampering rejection, safe HTML,
  and that local receipts never claim a remote draft.
- Before enabling remote automation, verify the publication-bound session and
  readback on an authorized host. On permission failure stop; on ambiguous
  writes reconcile before any retry.
