# Naming review — tidyagent-substack

Review against `NextShiftConsulting/tidyagent`:
`docs/COOKBOOK-ACCEPTANCE.md` rules, `docs/design/GLOSSARY-draft.md` words.

## Names reviewed

| Item | Name | Rule | Result |
|---|---|---|---|
| Cookbook | `tidyagent-substack` | `tidyagent-<domain>` | Pass |
| Engine crate | `tidy-substack` | `tidy-<thing>` | Pass |
| Recipe | `tidy-check-substack` | verb `check`; same name as the tidyagent-slack recipe for the same meaning | Pass, `access` open (shared with slack cookbook) |
| Recipe | `tidy-list-posts` | `list <noun>` | Pass |
| Recipe | `tidy-list-drafts` | `list <noun>` | Pass, `draft` is domain vocab |
| Recipe | `tidy-read-draft` | verb `read` | Pass |
| Recipe | `tidy-write-draft` | verb `write` (export) | Pass |
| Recipe | `tidy-check-draft` | verb `check` — Substack's prepublish IS a check | Pass |
| Recipe | `tidy-publish-post` | different risk needs a different word | **Open word** `publish` (below) |
| Recipe | `tidy-schedule-release` | same | **Open word** `schedule` |
| Recipe | `tidy-write-note` | verb `write` | Pass, `note` is domain vocab |
| Recipe | `tidy-write-image` | verb `write` | Pass |
| Recipe | `tidy-list-subscribers` | `list <noun>` | Pass |
| Error codes | `tidy-substack/config`, `tidy-substack/http`, `tidy-substack/api`, `tidy-write-draft/input`, `tidy-write-note/input`, `tidy-write-note/empty_text`, `tidy-publish-post/not_confirmed` | `<program>/<problem>` | Pass |
| Types | `SubstackClient`, `SubstackError` | — | Pass |
| Env vars | `SUBSTACK_SESSION_TOKEN`, `SUBSTACK_PUBLICATION_URL` | standard names, not a glossary surface | Noted |
| Env var (test seam) | `TIDY_SUBSTACK_API` | same seam shape as `TIDY_SLACK_API` in tidyagent-slack | Noted |
| Constructor | `SubstackClient::with_base` | same name as `SlackClient::with_base` for the same meaning | Pass |
| meta.json cycle field | `trigger` (`gate_outcome` \| `weak_reading`) | names which selector fired the morph — gate-typed or legacy fallback | Pass |
| meta.json cycle field | `morph_type` (`pruning` \| `verification` \| `ensemble` \| `event_expansion` \| `untyped`) | filed claim-7 vocabulary, FIG. 35 table — same words as the spec | Pass |
| meta.json cycle field | `decision_before` / `decision_after` | `outcome` or `outcome:decision_type` compact form | Pass |
| terminal_reason value | `no_morph_target` | choke selected a morph the lint findings can't target — recorded, not repaired | Pass |

## Collisions found

Searched crates.io (`/api/v1/crates/<name>`) on 2026-12-17:

- `tidy-substack`: 404 — free.
- Recipe names mirror the tidyagent-slack set (checked there first);
  `tidy-check-substack` is intentionally the same name for the same meaning.

## Not in glossary — sent to the maintainer

| Word | Where used | Proposal |
|---|---|---|
| `publish` | `tidy-publish-post` | Accept. `write` covers drafts but publish is irreversible-email risk — rule 5 demands a different word. `send` was rejected (glossary has no `send` and it hides the risk in a generic verb). |
| `schedule` | `tidy-schedule-release` | Accept. Substack-side release is a distinct action from publish (cancelable, Substack sends). `--cancel` folds unschedule in rather than adding an `unschedule` word. |
| `access` | `tidy-check-substack` | Same open word as tidyagent-slack; decide once for both. |
| `draft`, `post`, `note`, `release`, `subscriber` | recipe objects | Substack domain vocabulary; recommend accepting like `channel`/`thread` in the slack cookbook. |

## Choices made to avoid new words

- Draft creation AND replacement share `tidy-write-draft` (`--id` selects
  replace) — Substack offers only full-document replace, so no
  `update`/`edit` word was needed.
- Schedule cancellation is `tidy-schedule-release --cancel`, not an
  `unschedule` recipe — one word covers both directions.
- `tidy-check-draft` rather than a `prepublish`/`preflight` name — the
  glossary `check` already means "will it work".

## Daily-pipeline additions (login + draft + push)

| Item | Name | Rule | Result |
|---|---|---|---|
| Recipe | `tidy-login-substack` | `login` — new verb, same meaning as `aws sso login` (interactive once, cached session) | Accept; `login` names the interactive exception rather than pretending a check covers it |
| Recipe | `tidy-draft-daily` | `draft` verb already means "compose a draft" in the glossary; `daily` scopes cadence, not the object | Accept; note it *writes files in a repo*, nothing remote |
| Recipe | `tidy-push-drafts` | `push` — new verb; `write` was rejected: this moves a *repo gate*, not a document body, and "write" already owns doc semantics | Accept; `push` = repo-side promotion to remote draft |
