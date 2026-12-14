# hondana

A self-hosted app for learning Japanese by reading. No account, no hosted service: your books,
cards and review history stay on your own machine.

The goal is to replace [Manatan](https://github.com/KolbyML/Manatan) for daily use, as a web app
that works well on a phone. There are no desktop or mobile apps, and none are planned.
hondana is a separate project and is not affiliated with Manatan.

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

Dictionaries are Yomitan zips (format 3), with their frequency lists and tags:

```
cargo run --release -- import dictionary jmdict.zip frequencies.zip
cargo run --release -- import dictionary --first names.zip      # show this one's entries first
```

Look words up at `/dictionary`. Importing a title again replaces it. Pitch accent, IPA, kanji
dictionaries and pictures inside dictionaries are not supported yet.

| Variable | Meaning | Default |
|---|---|---|
| `HONDANA_DATA` | Data folder | `./data` |
| `HONDANA_LISTEN` | Address to serve on | `127.0.0.1:4600` |
| `HONDANA_PASSWORD` | Password (any user name). Required to listen beyond this machine | none |

The password is sent with HTTP basic authentication, so put HTTPS in front (Caddy, a tunnel)
before using it over a network.

## Roadmap

In the order needed to stop using Manatan:

- [x] Import from Manatan, FSRS review with audio and pictures
- [ ] Create cards: the card API that Manatan add-ons already use, so they work unchanged
- [x] Dictionaries (Yomitan format) with tap-to-look-up
- [ ] Known-word status
- [ ] OCR, and photographing a printed page
- [ ] Manga library and reader, with online sources through [Suwayomi-Server](https://github.com/Suwayomi/Suwayomi-Server)
- [ ] Novels and anime, if they turn out to be needed

## Running it on a server

`deploy/` has systemd units: `hondana.service` serves the app, and `hondana-import.timer` copies
new cards from a Manatan on the same machine while you still use it. Cards deleted in Manatan stay.

## License

MIT
