# Contributing to clyde

Clyde is a Rust bot for Colibri Social, in its own repo: [ewanc26/clyde](https://github.com/ewanc26/clyde).

Start with the [root contributing guide](https://github.com/ewanc26/pkgs/blob/main/CONTRIBUTING.md) for the workflow common to the monorepo: commit style, the checks expected before opening a pull request, and the licence terms for contributions.

## Notes for this repo

- Build and test with Cargo: `cargo test`.
- Build incrementally: keep `target/` and use build caching, so only what changed is rebuilt. A failed step never restarts the whole build from scratch: fix that step and resume.
- Never test moderation or announcement actions against a real space. Use a throwaway space on a test account.
- Keep `COLIBRI_BOT_*` environment variable names stable: existing `.env` files depend on them.
- Avatar seed prefix in `src/avatar.rs` must not change, or every avatar already set on the profile changes. A test pins it.
- This project is licensed under the AGPL-3.0-only. Contributions are accepted under the same licence.
