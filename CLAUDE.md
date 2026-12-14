# CLAUDE.md

hondana is a self-hosted replacement for the Manatan reader, written in Rust.

The goal is to replace daily use of Manatan. Web only, and it must work well on a phone:
no desktop or mobile apps, and no feature just because Manatan has it.

## Written to be public
Never commit personal data: no real cards, book or manga pages, addresses of real servers,
tokens, or anything from a user's data folder. Test data is made up.

Do not copy code or assets from Manatan's closed server. Its public repository is MIT licensed;
keep its notice with anything taken from it.

AI agents are first-class users: what a person can do in the app, an agent should be able to do
through the API or MCP.

Commit and push often. Before every push, review the diff for personal data, secrets and security
holes; this includes work handed back by other agents.

Commit subjects become the release notes: write them for users, as `Area: what changed`
(for example `Flashcards: add an undo button`). `CI:`, `Docs:` and `CLAUDE.md:` commits are left out.

## Commands
- `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
- On an 8 GB machine, add `-j 2`.

## Layout
- `src/store.rs` SQLite storage, review queue, FSRS scheduling
- `src/render.rs` card fields to sanitised HTML. Imported content is untrusted
- `src/ai/` agent page explanation, photo cards, speech, MCP server. Pictures and agent output are untrusted
- `src/manatan.rs` import through Manatan's local API, read only
- `src/web.rs`, `src/web/` HTTP server and the pages, embedded in the binary
- `src/read.rs`, `docs/reader.md` the word-tapping reader: design and API
- `src/library.rs`, `src/library/` manga library and reader: local files and Suwayomi-Server
