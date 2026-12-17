# tidyagent-substack

Substack cookbook for TidyAgent, by Next Shift Consulting LLC.

> **Status: early.** The recipes call Substack's undocumented internal API
> directly and work standalone today. Binding them as providers waits on
> port traits in `tidyagent` — none of the eight exist yet.
> **The API is unofficial and can change without notice.** All wire shapes
> live in the `tidy-substack` engine crate so a moved endpoint is a
> one-file patch.

Each recipe is a small binary named `tidy-<verb>-<object>`; shared calls
and the Markdown→ProseMirror converter live in `tidy-substack`.

## Install

**Windows** — PowerShell:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/NextShiftConsulting/tidyagent-substack/releases/download/v0.1.0/tidy-check-substack-installer.ps1 | iex"
```

**macOS / Linux**:

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/NextShiftConsulting/tidyagent-substack/releases/download/v0.1.0/tidy-check-substack-installer.sh | sh
```

That installs `tidy-check-substack`. Swap the recipe name for the
others — `tidy-write-draft`, `tidy-schedule-release`, and so on;
every recipe has an installer on the
[Releases](https://github.com/NextShiftConsulting/tidyagent-substack/releases)
page.

## Credentials

Every recipe reads `SUBSTACK_SESSION_TOKEN` and
`SUBSTACK_PUBLICATION_URL` from its environment — set them any way
you like, directly or through a credential service that injects them
at launch. The recipe only ever sees its environment.

`SUBSTACK_SESSION_TOKEN` is the session cookie value of a logged-in
session (`connect.sid` on custom domains, `substack.sid` on
substack.com). Substack demands an interactive captcha for password
login, so `tidy-login-substack` mints one: it opens a controlled Chrome
window for you to sign in, verifies the captured cookie against
`profile/self`, stores it in the OS credential store, and
`tidy-login-substack -- <cmd>` injects it into one command — the
`aws sso login` shape. Custom-domain publications are signed in on
their own domain; a session is only honored on the origin that issued it.
`SUBSTACK_PUBLICATION_URL` is the publication's base URL,
e.g. `https://example.substack.com`.

## Recipes

| Recipe | Endpoint | Side effects |
|---|---|---|
| `tidy-check-substack` | `GET user/profile/self` | None. Proves the session; returns user + publicationUser ids. |
| `tidy-list-posts` | `GET /api/v1/archive` | None. Public; works with no session. |
| `tidy-list-drafts` | `GET /api/v1/drafts` | None. |
| `tidy-read-draft` | `GET /api/v1/drafts/{id}` | None. Shows Substack's normalized doc. |
| `tidy-write-draft` | `POST`/`PUT /api/v1/drafts` | Creates a draft (or `--id` replace). `--dry-run` touches nothing. |
| `tidy-check-draft` | `GET /drafts/{id}/prepublish` | None. `{errors, suggestions}` pre-flight. |
| `tidy-publish-post` | `PUT /drafts/{id}/publish` | **Irreversible.** `--yes` required; `--send` emails the list. Never retry. |
| `tidy-schedule-release` | `POST`/`DELETE /drafts/{id}/scheduled_release` | Sets (`--at`) or cancels (`--cancel`) a Substack-side release. |
| `tidy-write-note` | `POST /api/v1/comment/feed` | Posts a Note. |
| `tidy-write-image` | `POST /api/v1/image` | Uploads; prints the substackcdn URL. |
| `tidy-list-subscribers` | `POST /api/v1/subscriber-stats` | None. `{limit, offset}` pages. |
| `tidy-login-substack` | browser sign-in → `profile/self` | Stores a verified session in the OS credential store; `-- <cmd>` injects it into one child process. `--verify` prints who the stored session resolves to. |
| `tidy-draft-daily` | Anthropic API (writing only) | Writes `inbox/<slug>/` in a drafts repo: `article.mdx`, `cover.svg`, `cover.png`, `meta.json`. Reads `brief.md`; never touches Substack. |
| `tidy-push-drafts` | `POST /api/v1/image` + `POST /api/v1/drafts` | Pushes each approved `drafts/<slug>/` folder, writes `pushed.json`, moves it to `published/`. Lands as drafts, never publishes. |

Default ship path is `tidy-schedule-release` — Substack sends the post,
there is a cancel window, and the agent never presses the email trigger.
`--send` publishing stays available for web-only posts behind `--yes`.

## Output conventions

- **Stdout is JSON.** Single results print one JSON object; lists
  print JSON lines (one object per line).
- **Errors print `<program>/<problem> <group>: <message>` on stderr** —
  e.g. `tidy-substack/api fix_the_input: substack api error: …`. The
  group names the caller's next action: `fix_the_input`,
  `fix_the_settings`, `ask_for_permission`, `try_again_later`,
  `report_a_bug`.

## Examples

```bash
tidy-check-substack
# {"domain":"substack","contract":"prove-credential-name-identity",
#  "access":{"user":{...}, "publicationUser":{...}}}

tidy-list-drafts --limit 2
# {"id":123,"title":"Notes on naming", ...}

tidy-write-draft --title "Hello" --file post.md --dry-run
# {"title":"Hello","audience":"everyone","doc":{...}}   ← would-be
# payload; --dry-run sends nothing

tidy-schedule-release 123 --at 2026-12-20T15:00:00.000Z
# {"id":123,"scheduled_release":"2026-12-20T15:00:00.000Z", ...}
```

## Adding new recipes

A recipe is one small program that wraps one API call — adding one
is the normal way to make this cookbook do more, not a big rewrite.
The [guide in tidyagent](https://github.com/NextShiftConsulting/tidyagent/blob/main/docs/ADDING-A-RECIPE.md)
walks through a whole example end to end; public names are reviewed
against [docs/NAMING-REVIEW.md](docs/NAMING-REVIEW.md). Share what
you build by opening a pull request — or publish your own
`tidyagent-<domain>` repository and `tidy-get` installs it the same
way.

You need [Rust](https://rustup.rs) installed to work on this repo.
Clone it, then:

```bash
cargo build                      # build all recipes
cargo install --path crates/<recipe>           # install one
```

To check your work before sending it — `cargo clippy` checks the
code for problems and `cargo test` runs the tests that prove it
still works:

```bash
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
```

## License

Apache-2.0. See `LICENSE` and `NOTICE`.
