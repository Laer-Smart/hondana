# CLAUDE.md

hondana is a self-hosted replacement for the Manatan reader, written in Rust. Manatan is gone:
the app talks to Suwayomi-Server, local files and Google Lens.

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

## Prove it works
"It compiles" and "the tests pass" are not the same as "it works". Before saying something is
done, drive it the way a person would: the page in a browser at 390x844 and at desktop width, or
the request an agent would send. Say what you saw, and say what you did not check. When a check
fails, doubt the check before the system. A report from another agent is a claim: verify it.

## When a mistake repeats
Fix it at the strongest level that works: make it impossible in the design or types, else a lint
or `scripts/check.sh` whose message names the fix, else a test, and only then a sentence here.

| Rule | What enforces it |
|---|---|
| Formatted, no warnings, tests pass | `scripts/check.sh`, CI |
| No home addresses, home folders or keys in the repo | `scripts/check.sh` |
| Pages run no inline script and load nothing from elsewhere | the Content-Security-Policy in `src/web.rs` |
| Other sites cannot make the app do things | the guard in `src/web.rs` |
| No other personal data in the repo | nothing: read the diff |

## Working habits
- Remove before adding. No setting, layer or dependency until something needs it.
- Go ahead with anything that can be undone. Ask before force-pushing, deleting data, or
  sending anything to another person.
- Delegated work gets a fresh agent in its own git worktree, with a brief that says what to
  build, what not to touch, and how to prove it. See `.claude/agents/builder.md`.
- Plain words and short sentences, in the app, the docs and the commits. Lead with what changes
  for the person using it.

## Commands
- `scripts/check.sh` runs everything that must pass before a push.
- `cargo test <name>` runs one test. On an 8 GB machine, add `-j 2`.
- `cargo run -- serve` serves the app on http://127.0.0.1:4600; `HONDANA_DATA` picks the data folder.

## Layout
- `src/store.rs` SQLite storage, review queue, FSRS scheduling
- `src/render.rs` card fields to sanitised HTML. Imported content is untrusted
- `src/ai/` agent page explanation, photo cards, speech, MCP server. Pictures and agent output are untrusted
- `src/manatan.rs`, `src/library/manatan.rs` import through Manatan's local API, read only: kept only for people moving away from Manatan (`hondana import manatan`, `hondana import library`)
- `src/web.rs`, `src/web/` HTTP server and the pages, embedded in the binary
- `src/read.rs`, `docs/reader.md` the word-tapping reader: design and API
- `src/library.rs`, `src/library/` manga library and reader: local files and Suwayomi-Server
- `src/anime.rs`, `src/anime/` player: local files and miwayomi; subtitles, source answers and video addresses are untrusted
- `src/shorts.rs`, `src/shorts/` Japanese YouTube Shorts feed: a yt-dlp helper (`deploy/shorts.sh`) lists, the browser plays in an embed; helper answers are untrusted
- `src/dictionary/` Yomitan import, lookup, deinflection
