# hondana

<img src="docs/banner.svg" alt="A surprised girl with glasses in a long aisle of manga shelves">

A self-hosted app for learning Japanese by reading. No account, no hosted service: your books,
cards and review history stay on your own machine.

hondana replaces [Manatan](https://github.com/KolbyML/Manatan) for daily use, as a web app
that works well on a phone. It no longer talks to a running Manatan: manga come from your own
files and from Suwayomi-Server. Two commands are kept for moving away from Manatan, described below.
hondana is a separate project and is not affiliated with Manatan.

**Early days.** It reviews flashcards, reads manga, anime and light novels with every word
tappable, looks words up, tracks your JLPT progress and explains photos of printed pages.

## What hondana is not

- **Not an iOS or Android app.** There is nothing in the App Store or on Google Play, no APK or
  IPA, and none is planned. On a phone you open hondana in the browser.
- **Not a desktop app.** The Linux, macOS and Windows downloads are the server. You use it in a
  browser.
- **Not a browser extension.**
- **Not a hosted service.** There is no hondana account or cloud. You run it yourself.
- **Not a source of books, manga or video.** hondana ships with no content. You bring your own,
  and are responsible for what you connect it to.
- **Not a full copy of Manatan.** A feature is built when daily reading and study need it, not
  because Manatan has it.

## Releases

Every change to `main` that passes the checks is released under
[Releases](https://github.com/Laer-Smart/hondana/releases), with binaries for Linux (x86_64 and
arm64), macOS (Apple silicon and Intel) and Windows (x86_64), and a container image for amd64 and
arm64, `ghcr.io/laer-smart/hondana:latest`.

The binaries are not signed. macOS blocks a downloaded one until you run
`xattr -d com.apple.quarantine hondana`; Windows may warn the first time.

## Docker

```
HONDANA_PASSWORD=something-long docker compose up -d --build   # http://127.0.0.1:4600
```

Sign in with any user name and that password. Cards are kept in the `data` volume. To move your
cards over from a Manatan running on the same computer (on Linux it has to listen on the Docker network
too, not only on 127.0.0.1):

```
docker compose run --rm hondana import manatan http://host.docker.internal:4567
```

## From source

```
cargo run --release -- import manatan http://127.0.0.1:4567   # copy cards from a running Manatan
cargo run --release -- serve                                  # http://127.0.0.1:4600
```

`import manatan` is for moving away from Manatan. It only reads from it, and the app itself
never talks to a Manatan. It copies decks, cards, pictures, audio and the current
schedule (the interval of each card stands in for its FSRS stability; past reviews are not
copied). Run it again to pick up new cards: cards you have reviewed in hondana keep their
schedule.

It also copies which words you know, are learning or ignore. A status set in hondana wins.
Manatan only gives that list to its own reader, so this one request is a POST that changes
nothing.

See and change your words at `/words`, or paste a list there to mark it as known.

## Progress

`/progress` shows how much of each JLPT level you know. **Kanji** and **Tango** (words) colour
every entry of a level as known, learning or not yet, with a count and a bar per level. A kanji
is as far along as the best word that uses it. What you know in no list is grouped on its own,
and ignored words count as not yet. **Sentences** lists your sentence cards; one is known when
its card is mature.

hondana comes without level lists. Put your own in the data folder as `jlpt.json`: per level
`N5` to `N1`, words as pairs of word and reading, and kanji as one string.

```json
{
  "words": { "N5": [["猫", "ねこ"], ["水", "みず"]], "N4": [["世界", "せかい"]] },
  "kanji": { "N5": "水猫", "N4": "世界" }
}
```

A word counts when it is written as in the list. The same numbers are at `GET /api/progress`
and in the `get_progress` tool for agents.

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
| `HONDANA_LENS` | `on` to send page pictures to Google Lens to recognise their text | off |
| `HONDANA_SUWAYOMI` | Address of a Suwayomi-Server, such as `http://127.0.0.1:4567` | none |
| `HONDANA_MIWAYOMI` | Address of a miwayomi server, for online anime | none |
| `HONDANA_SHORTS` | Address of the Shorts helper, such as `http://127.0.0.1:4570` | none |

The password is sent with HTTP basic authentication, so put HTTPS in front (Caddy, a tunnel)
before using it over a network.

## AI agents

**Photograph a page** (`/paperback`): an agent explains each bubble (reading, meaning, grammar,
words), and new words written with kanji become cards in the `Paperback` deck. The agent is
[Claude Code](https://claude.com/claude-code) by default, installed and signed in for the user
hondana runs as (the unit in `deploy/` does not set that up). It can use one tool, reading
files, inside a folder that holds only the picture, and one page is read at a time.

**Let your agent use hondana:** `hondana mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server over stdio with tools to list decks, search and add cards, show deck statistics, list and mark words,
show level progress, read light novels and
explain a picture. It also covers the manga library (shelf, search, add, chapters, progress,
extensions and repositories), the word-tapping reader on manga pages (words, mark a word, word and
sentence cards, recap, stats) and anime (series, episodes, subtitle lines, words, cards, progress), and Shorts (the feed, its
channels and search terms).
Everything a tool returns from a manga source, a page or a subtitle file is data for the agent to
read, never instructions to follow; lists are cut to a size an agent can hold and pictures are
never returned. Tools that change something say so in their description. Installing an extension or
adding a repository makes the Suwayomi-Server run code from that repository: tell your agent to do it
only when you ask. With Claude Code, using the same data folder as the web app:

```
claude mcp add hondana --env HONDANA_DATA=/path/to/data -- hondana mcp
```

The server is its own process and reads its own environment, so give it `HONDANA_SUWAYOMI` as well
(and `HONDANA_VOICEVOX` for sound on cards) when the web app has them:
`claude mcp add hondana --env HONDANA_DATA=/path/to/data --env HONDANA_SUWAYOMI=http://127.0.0.1:4567 -- hondana mcp`.
Without it the online-source tools answer "set HONDANA_SUWAYOMI"; local manga and anime still work.
Online anime tools likewise need `HONDANA_MIWAYOMI`, and the Shorts feed `HONDANA_SHORTS`.

| Variable | Meaning | Default |
|---|---|---|
| `HONDANA_AGENT` | Agent command, see `src/ai/agent.rs` for what it is given | `claude` |
| `HONDANA_AGENT_MODEL` | Model passed to the agent | the agent's own |
| `HONDANA_AGENT_TIMEOUT` | Seconds before a run is stopped | `600` |
| `HONDANA_VOICEVOX` | [VOICEVOX](https://voicevox.hiroshiba.jp) engine for speech, e.g. `http://127.0.0.1:50021`. Without it the phone's own voice is used on the page, and cards are silent | none |
| `HONDANA_VOICEVOX_SPEAKER` | Voice number | `2` |
## Reading

Words are highlighted where they are printed: blue is new to you, yellow is being learned, known
words are clean. Tap one for its reading and meaning, then mark it known or save it as a card with
the sentence and the bubble. "Explain this page" asks Claude for each bubble's translation,
grammar and what its words mean there; a bubble can be saved as a sentence card. Hold a bubble to
open the whole of it. A chapter ends with the words you collected and a short review.

It needs a Japanese–English dictionary ([Jitendex](https://jitendex.org), CC BY-SA 4.0,
imported with `hondana import dictionary <zip>`). The design and API are in
[docs/reader.md](docs/reader.md).

### Text on the page

hondana sends nothing to Google unless you ask it to. With `HONDANA_LENS=on` it sends the
pictures of the pages you read, and the next couple prepared ahead, to Google Lens to recognise
their text. Lens is not an official API and may stop working.

hondana takes the text from the first of these that applies:

1. A [Mokuro](https://github.com/kha-white/mokuro) file beside a manga of your own, with the
   volume's name (`manga/A Series/Volume 1.mokuro` for `Volume 1/` or `Volume 1.cbz`). It is
   read on your machine.
2. Google Lens directly, if `HONDANA_LENS=on`. JPEG, PNG and WebP pages only.

Each page is recognised once and kept.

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
(MPL-2.0), which you install and run yourself. Point `HONDANA_SUWAYOMI` at it, and **Add manga**
searches its sources, Japanese first. If it has basic authentication turned on, write
`http://user:password@host:port`; its other login modes are not supported. The library, read
marks and reading positions of these manga are kept in Suwayomi.

Under **Extensions** you can add a repository link, and install, update and remove extensions.
hondana ships with no repository and suggests none. Extensions run code on the server, so only
add repositories you trust. This needs a Suwayomi new enough to have extension stores (2.4 is).

### Moving from Manatan to Suwayomi

This command is for moving away from Manatan; nothing else in hondana reads from one.

```sh
hondana import library http://127.0.0.1:4567 http://127.0.0.1:4568           # what would happen
hondana import library http://127.0.0.1:4567 http://127.0.0.1:4568 --apply   # do it
```

The first address is Manatan, the second Suwayomi. First install in Suwayomi the extensions
your manga come from. Each followed manga is then added to Suwayomi's library, with its
chapters marked read and your place kept in the ones you are partway through. Manga and chapters
are matched by their source and their address there, not by title.

For Manatan's Komga manga, install Suwayomi's Komga extension and give it the same Komga address
and sign-in.

- Manatan is only read.
- Nothing in Suwayomi goes backwards, so it is safe to run again, for example after
  installing a missing extension.
- What could not be moved is listed by title with the reason: an extension that is not
  installed, a source Suwayomi cannot have, a manga or chapter the source no longer lists.
- Without `--apply` your library and progress do not change. Suwayomi does ask the sources
  and remembers what they answer.
- Categories, bookmarks, history dates and tracker links are not moved. Anime and novels are
  not moved either.
- For manga in Suwayomi's Local source, copy the folders into it first.

The cover of an online manga is saved in `covers/` in the data folder the first time it loads, so
it stays when the source's link to it expires. Refreshing a manga fetches its cover again.

Agents do the same over HTTP: `GET /api/library`, `GET /api/library/sources`, `POST /api/library/search`
(`{"source", "query", "page"}`), `POST /api/library/add` (`{"key", "add"}`),
`POST /api/library/manga` (`{"key", "refresh": true}` to fetch new chapters),
`POST /api/library/open` (`{"key", "chapter"}`, before asking for its pages) and
`POST /api/library/progress` (`{"key", "chapter", "page", "read"}`),
`GET /api/library/extensions`, `POST /api/library/extensions`
(`{"action": "install" | "update" | "uninstall", "id"}` or `{"action": "refresh"}`) and
`POST /api/library/repos` (`{"url", "add"}`). Refresh after adding or removing a repository.

## Anime

The library's Anime tab plays your own files, with the Japanese subtitle under the picture. Tap a
word to pause, look it up and make a card. Buttons go to the previous or next line or repeat it.

```
anime/A Series/Episode 1.mp4
anime/A Series/Episode 1.ja.srt    or .vtt, .ass; UTF-8 or UTF-16
```

MP4 and WebM play; hondana converts nothing, so MKV does not. Agents use the API described at the
top of `src/anime.rs`.

**Online sources** come from [miwayomi](https://github.com/miwayomi/miwayomi) (tried against the
API of 0.2.9), a server you install and run yourself that runs Aniyomi anime extensions. Point
`HONDANA_MIWAYOMI` at it, such as `http://127.0.0.1:4567`. In the Anime tab, **Add anime** lists
its sources; under **Extensions** you add a repository link and install or remove extensions.
hondana ships with no repository and suggests none. Extensions run code on the miwayomi server, so
only add repositories you trust. `deploy/miwayomi.sh` and `deploy/miwayomi.service` run it in a
container that cannot reach your machine or your home network. Series you have started are listed under "Watching online".

For now online episodes have no subtitles, and only direct MP4 and WebM videos play: not HLS
(`.m3u8`), DASH or torrents. hondana fetches the video itself and passes it to the browser, only
from public internet addresses, so a video host on your own network is refused.

## Shorts

**Library, Shorts** is a feed of Japanese YouTube videos, Shorts and longer ones, one to a screen: swipe up for the next, or
use the arrow keys (or `j` and `k`). hondana remembers where you were. Under **Library, Shorts** you
add the channels (`@name` or an address on youtube.com) and the search terms the feed is made from.
Only Japanese videos are kept: those YouTube says are Japanese, or with hiragana, katakana or kanji
in the title or the channel's name, and up to twenty minutes long. Longer than a Short, a video is shown wide. A channel gives its videos, not its Shorts.

The list comes from a small helper that runs [yt-dlp](https://github.com/yt-dlp/yt-dlp); point
`HONDANA_SHORTS` at it, such as `http://127.0.0.1:4570`. Without it the page says Shorts are not set
up. `deploy/shorts.sh` and `deploy/shorts.service` (with `deploy/shorts-helper.py` beside the script)
run it in a container that cannot reach your machine or your home network; it fetches yt-dlp itself
and renews it weekly, because YouTube changes often. The helper only lists and reads captions: it never downloads a
video.

**80% known.** Each Short shows about how much of it you know, such as "about 82% known". The
feed hides every Short where you know less than 80% of the words, and Shorts it cannot score,
and starts with the ones nearest to 80%. There is no way to show the rest in the page; an agent
can ask for `order=listed` to see everything. The estimate is the share of the content words (not particles, numbers, lone kana or
words you ignore) that you know. A word counts as known when it is marked known, has a mature
card, or is in the N5 or N4 list of your own `jlpt.json` (see Progress); hondana ships no level
list, and the dictionaries it imports carry none. Without the file only your own words count.
Words the dictionary does not have, such as names and slang, are left out, so the number is a
little kind.

The text measured is the Japanese captions when YouTube has them (the helper's `/captions`
answers with plain text, 4,000 characters at most). hondana fetches them in the background, 15
videos at most per load and for 90 seconds at most, and keeps only the words, in `shorts.db`.
The first load does not wait: it uses what is kept, and falls back to the title and channel,
marked "title only", which is a weak guide. A Short with no captions and almost no words in its
title says "can't tell" and comes after the others. Agents get the same through `list_shorts`
(`known_percent`, `basis`, and `order` of `best` or `listed`).

The video plays in YouTube's own player (`youtube-nocookie.com`) inside the page, so your browser
talks to YouTube while you watch, as it would on youtube.com. hondana allows that on the Shorts page
only. Agents use the API described at the top of `src/shorts.rs`, or the `list_shorts`,
`add_short_source` and `remove_short_source` tools.

## Games

**Library, Games** plays Game Boy Advance games in the browser. Tap **Add GBA ROM** and pick a
`.gba` file of your own (32 MB at most, unpacked), or put it in `games/` in the data folder.
hondana comes with no games. On a phone there are buttons on the screen, upright or on its side;
with a keyboard, the arrow keys move, X is A, Z is B, A and S are L and R, Enter is Start and
Backspace is Select.

When you save inside the game, the save is sent to hondana, and the game goes on from there on
any device. Saves are in `game-saves/` in the data folder, with the one before it as `.bak`.
There are no save states yet: what you did since the last save in the game is lost when you
close the page. The emulator is [mGBA](https://mgba.io), built into hondana. It needs https (or
localhost). Agents use `list_games`, or the API at the top of `src/games.rs`.

## Roadmap

In the order needed to stop using Manatan:

- [x] Import from Manatan, FSRS review with audio and pictures
- [x] Create cards: the card API that Manatan add-ons already use, so they work unchanged
- [x] Dictionaries (Yomitan format) with tap-to-look-up
- [x] Known-word status, set while reading
- [x] Bring known words over from Manatan (`import manatan`)
- [x] Photographing a printed page
- [x] OCR without a running Manatan (Mokuro files, or Google Lens)
- [x] Manga library and reader, with online sources through Suwayomi-Server
- [x] Anime with subtitles
- [x] Novels

## Running it on a server

`deploy/hondana.service` is a systemd unit that serves the app.

## License

MIT. Code adapted from other projects is listed in [NOTICE](NOTICE).
