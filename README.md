# hondana

A self-hosted app for learning Japanese by reading. No account, no hosted service: your books,
cards and review history stay on your own machine.

The goal is to be a drop-in replacement for [Manatan](https://github.com/KolbyML/Manatan).
hondana is a separate project and is not affiliated with it.

**Early days.** Today it imports flashcards and lets you review them. It does not read books yet.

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

## Roadmap

- [x] Import from Manatan, FSRS review with audio and pictures
- [ ] Create cards: the API that Manatan add-ons use, and `.apkg` export
- [ ] Docker image
- [ ] Dictionaries (Yomitan format) with tap-to-look-up
- [ ] OCR, and photographing a printed page
- [ ] Manga library and reader, with online sources through [Suwayomi-Server](https://github.com/Suwayomi/Suwayomi-Server)
- [ ] Novels
- [ ] Anime
- [ ] Sync between your own devices

## License

MIT
