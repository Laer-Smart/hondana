# hondana

A self-hosted app for learning Japanese by reading. No account, no hosted service: your books,
cards and review history stay on your own machine.

The goal is to replace [Manatan](https://github.com/KolbyML/Manatan) for daily use, as a web app
that works well on a phone. There are no desktop or mobile apps, and none are planned.
hondana is a separate project and is not affiliated with Manatan.

**Early days.** Today it imports flashcards, lets you review them, and explains photos of printed
pages. It does not read books yet.

## Use

```
cargo run --release -- import manatan http://127.0.0.1:4567   # copy cards from a running Manatan
cargo run --release -- serve                                  # http://127.0.0.1:4600
```

The import only reads from Manatan. It copies decks, cards, pictures, audio and the current
schedule (the interval of each card stands in for its FSRS stability; past reviews are not
copied). Run it again to pick up new cards: cards you have reviewed in hondana keep their
schedule.

| Variable | Meaning | Default |
|---|---|---|
| `HONDANA_DATA` | Data folder | `./data` |
| `HONDANA_LISTEN` | Address to serve on | `127.0.0.1:4600` |
| `HONDANA_PASSWORD` | Password (any user name). Required to listen beyond this machine | none |

The password is sent with HTTP basic authentication, so put HTTPS in front (Caddy, a tunnel)
before using it over a network.

## AI agents

**Photograph a page** (`/paperback`): an agent explains each bubble (reading, meaning, grammar,
words), and new words written with kanji become cards in the `Paperback` deck. The agent is
[Claude Code](https://claude.com/claude-code) by default, installed and signed in for the user
hondana runs as (the unit in `deploy/` does not set that up). It can use one tool, reading
files, inside a folder that holds only the picture, and one page is read at a time.

**Let your agent use hondana:** `hondana mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server over stdio with tools to list decks, search and add cards, show deck statistics and explain a
picture. With Claude Code, using the same data folder as the web app:

```
claude mcp add hondana --env HONDANA_DATA=/path/to/data -- hondana mcp
```

| Variable | Meaning | Default |
|---|---|---|
| `HONDANA_AGENT` | Agent command, see `src/ai/agent.rs` for what it is given | `claude` |
| `HONDANA_AGENT_MODEL` | Model passed to the agent | the agent's own |
| `HONDANA_AGENT_TIMEOUT` | Seconds before a run is stopped | `600` |
| `HONDANA_VOICEVOX` | [VOICEVOX](https://voicevox.hiroshiba.jp) engine for speech, e.g. `http://127.0.0.1:50021`. Without it the phone's own voice is used on the page, and cards are silent | none |
| `HONDANA_VOICEVOX_SPEAKER` | Voice number | `2` |

## Roadmap

In the order needed to stop using Manatan:

- [x] Import from Manatan, FSRS review with audio and pictures
- [ ] Create cards: the card API that Manatan add-ons already use, so they work unchanged
- [ ] Dictionaries (Yomitan format) with tap-to-look-up, and known-word status
- [ ] OCR, and photographing a printed page
- [ ] Manga library and reader, with online sources through [Suwayomi-Server](https://github.com/Suwayomi/Suwayomi-Server)
- [ ] Novels and anime, if they turn out to be needed

## Running it on a server

`deploy/` has systemd units: `hondana.service` serves the app, and `hondana-import.timer` copies
new cards from a Manatan on the same machine while you still use it. Cards deleted in Manatan stay.

## License

MIT
