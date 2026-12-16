# CLAUDE.md

## Git commits

**Never add AI attribution of any kind** to commit messages, code comments, docs or PR
bodies. Author: `Rudy Martin <realrudymartin@gmail.com>`. Conventional Commits with scopes.

Changes reach `main` through a pull request, never a direct push.

## Rules for this repo

- **Rust only.** No Python files, including tooling.
- **No credentials** in the repo, in config files or in logs. Tokens come from
  `r-swarm-auth` at launch; recipes read only the injected environment.
- **Names.** Every new public name passes the naming review in
  `docs/NAMING-REVIEW.md`, which follows the rules in
  `tidyagent/docs/COOKBOOK-ACCEPTANCE.md`.
- **Publishing.** `tidy-publish-post --send` emails the whole subscriber
  list irreversibly. The default ship path is `tidy-schedule-release`.
