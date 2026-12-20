# Contributing to Hantera

For a bug report, include the page, the steps to reproduce it, what happened and what you expected. For a new feature, describe the household problem it solves. Please use fictional examples and keep invitation links, database files and personal details private.

## Working on a change

1. Fork Hantera and branch from `main`.
2. Run `cargo test --locked` for the domain and HTTP tests.
3. For interface changes, build with `cargo build --locked` and follow the browser test instructions in the [README](README.md#development). The suite starts its own server on port 5162.
4. Open a pull request describing the change and how you tested it. For visual changes, include a screenshot with sample data.

The Rust application lives in `src/`, the MiniJinja templates in `resources/views/` and the browser tests in `e2e/tests/`. The public Compose file is for self-hosting. Keep host-specific deployment settings outside this repository.
