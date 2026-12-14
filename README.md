# hondana

A self-hosted app for learning Japanese by reading. No account, no hosted service: your books,
cards and review history stay on your own machine.

The goal is to replace [Manatan](https://github.com/KolbyML/Manatan) for daily use, as a web app
that works well on a phone. There are no desktop or mobile apps, and none are planned.
hondana is a separate project and is not affiliated with Manatan.

**Early days.** Today it imports flashcards, lets you review them, and reads manga. It cannot
look words up in what you read yet.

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
| `HONDANA_SUWAYOMI` | Address of a Suwayomi-Server, such as `http://127.0.0.1:4567` | none |

The password is sent with HTTP basic authentication, so put HTTPS in front (Caddy, a tunnel)
before using it over a network.

## Manga

The library is at `/library`. Pages run right to left: tap the left side of the page or swipe to
the right to go on, tap the middle for the page number and the way back. A chapter is marked read
when its last page is shown.

**Your own files** go in `manga/` in the data folder, and need nothing else:

```
manga/A Series/Chapter 1.cbz      a chapter as a CBZ or ZIP file
manga/A Series/Chapter 2/*.jpg    or as a folder of pictures
manga/A Series/cover.jpg          optional
manga/A Single Volume.cbz
```

**Online sources** come from [Suwayomi-Server](https://github.com/Suwayomi/Suwayomi-Server)
(MPL-2.0), which you install and run yourself. Add sources in its own interface, then point
`HONDANA_SUWAYOMI` at it. If it has basic authentication turned on, write
`http://user:password@host:port`; its other login modes are not supported. The library, read
marks and reading positions of these manga are kept in Suwayomi.

## Roadmap

In the order needed to stop using Manatan:

- [x] Import from Manatan, FSRS review with audio and pictures
- [ ] Create cards: the card API that Manatan add-ons already use, so they work unchanged
- [ ] Dictionaries (Yomitan format) with tap-to-look-up, and known-word status
- [ ] OCR, and photographing a printed page
- [x] Manga library and reader, with online sources through Suwayomi-Server
- [ ] Novels and anime, if they turn out to be needed

## Running it on a server

`deploy/` has systemd units: `hondana.service` serves the app, and `hondana-import.timer` copies
new cards from a Manatan on the same machine while you still use it. Cards deleted in Manatan stay.

## License

MIT
