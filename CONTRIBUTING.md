# Contributing

Thanks for helping. Issues and pull requests in English or Russian are both fine.

## Before you start

- **Bugs:** open an issue with the version (Settings in the app, or the server window), Windows version, what you did
  and what happened. Logs help.
- **Bigger changes:** open an issue first. OurCamp stays small on purpose: one compact window, no accounts, no
  central service ([ADR-0035](docs/decisions/0035-no-central-service.md)).

## Setup

See [docs/development.md](docs/development.md). In short: Rust stable, Node.js ≥ 22.18, pnpm,
then `pnpm install`, `pnpm livekit:fetch`, `pnpm server`, `pnpm dev`.

## Pull requests

- Branch from `main`, one topic per pull request.
- Run before pushing:
  ```sh
  pnpm typecheck
  pnpm test
  pnpm lint:rust     # clippy (pedantic, warnings are errors) and rustfmt
  ```
- Add tests for new behaviour. TypeScript tests use `node --test`; Rust tests that need a real LiveKit are
  `#[ignore]` and run in CI.
- Audio and video stay in Rust; the UI talks to the engine through commands and events only.
- A non-obvious decision gets a short record in [docs/decisions/](docs/decisions/) (next free number). Records
  are written in Russian, but an English one is fine too.
- UI words are **server, channel, chat**. In code the same things are `camp` and `campfire`; keep those names.

By contributing you agree that your work is licensed under [AGPL-3.0-only](LICENSE).
