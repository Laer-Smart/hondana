# The reader: "clear the page"

What if Notion made a manga reader for Japanese learners? A calm page, nothing you don't need,
and every word on the manga itself is a thing you can touch.

## The idea
- **Ink on the page.** Words sit under a thin highlighter mark where they are printed: blue is
  new to you, yellow is being learned, known words have none. The page gets cleaner as you
  learn. Clearing it is the reward.
- **Tall pages scroll.** A page more than 2.5 times taller than wide (a webtoon strip) is fitted to
  the width and scrolls; Space, ↓, ↑ and a tap on either side scroll it and turn the page at its ends,
  and a swipe turns it at any point. Resizing keeps your place. Other pages fit whole.
- **Peek, don't leave.** Tap a word and a small card opens at once (a bottom sheet on a phone, a
  side panel on a wide screen): reading, meaning, the sentence, a voice. No loading: the whole
  page is analysed before you get to it, and the next pages are prepared ahead.
- **Guess first.** Reading and meaning start covered; a tap uncovers them. It can be turned off.
- **One thumb.** "Know it" or "Save". Saving makes a card with the sentence and the bubble
  cut from the page.
- **Endings that pull you on.** A chapter closes as a page of notes: the words you collected,
  how much of the chapter you understood, a 30-second review of those words, your streak, and
  the next chapter.
- **Honest.** No fake urgency, no points for their own sake. What it counts is pages read and
  words learned.

## Look
Like a Notion page: white paper, warm black ink (#37352f), soft grey panels, hairline borders,
6px corners, large titles, properties under titles, tags in soft colours, a command menu
(⌘K / Ctrl+K, and a search button on phones), dark mode that follows the system. Line icons as
inline SVG, no emoji. The tokens are in `src/web/tokens.css`; use them, don't invent colours.

## API
JSON. `m`, `c`, `p` are the library's manga key, chapter id and page number. Every POST needs
`content-type: application/json` and is refused when the browser marks it cross-site. Boxes are
`[x, y, width, height]` as fractions of the page.

`GET /api/read/page?m=&c=&p=`
```
{ "state": "ready" | "unavailable",     // unavailable: OCR turned off, or it failed
  "bubbles": [ { "box": [..], "vertical": true, "text": "懐かしいー",
      "tokens": [ { "text": "懐かしい",   // tokens cover `text` in order, without newlines
                    "term": "懐かしい",   // dictionary form, or null
                    "reading": "なつかしい" | null,
                    "gloss": "nostalgic" | null,
                    "status": "new" | "learning" | "known" | "ignored" | null,  // null: not a word to learn
                    "boxes": [[..]] } ] } ],
  "words": { "total": 0, "known": 0, "learning": 0, "new": 0 } }   // distinct words to learn
```
`bubbles` are in reading order (right to left, top to bottom).

The answer also has `summary` (two sentences on the page, or `null` when it is not explained),
each token `ruby` (`[[base, reading | null]]`, covering `text`) and `here` (what the word means in
this sentence, or `null`), and each bubble `saved` (it has a sentence card) and
`explained`: `null`, or `{speaker, kind, meaning, grammar: [{pattern, note}], corrected}`.
`corrected` means `text` is the agent's reading of the page, not the OCR's.

`POST /api/read/word` `{term, reading, status: "known"|"learning"|"ignored"|"new"}` → `{term, status}`

`POST /api/read/collect` `{m, c, p, bubble, token}` (indexes into the page answer) →
`{status: "learning", existed: bool}`. An optional `text`, the token's text as shown, makes it answer
409 if the page has been explained since and the numbers now point elsewhere. The server builds the card from what it analysed; the
browser never sends card content.

`POST /api/read/sentence` `{m, c, p, bubble, text?}` → `{existed}`. A card for the whole bubble,
with translation and grammar when the page is explained, and the bubble cut from the page. `text`
is the bubble's text, checked like the one above.

`POST /api/read/explain` `{m, c, p, title?}` → 202 `{state: "working" | "done" | "busy"}`. Runs the
agent (`claude`, or `HONDANA_AGENT`, confined as for Paperback) on the page in the background.
One page at a time: `busy` means another one is running. It costs the reader's Claude usage, so
the page only asks when told to, or with "Explain pages as I read" turned on (off by default).
The answer is kept in `ai/read/` in the data folder and not asked for again.

`GET /api/read/explain?m=&c=&p=` → `{state: "none" | "working" | "done" | "error", error}`. When
`done`, `GET /api/read/page` carries the explanation. It is matched to the OCR bubbles by how alike
the texts are, and the summaries of the three pages before go to the agent with the manga's title.

`GET /api/read/audio?m=&c=&p=&bubble=[&token=]` → audio, or 404 when no voice engine is set up
(the page then uses the browser's own Japanese voice).

`POST /api/read/seen` `{m, c, p, title, chapter}` → 204. Records that a page was read.

`GET /api/read/recap?m=&c=` →
`{pages, understood: 0..100 | null, collected: [{term, reading, gloss, status}], marked_known: 0}`

`GET /api/read/stats` →
`{today: {pages, collected, known}, streak, days: [{date, pages, collected}],   // last 14, oldest first
  totals: {known, learning}, recent: [{m, c, p, title, chapter, at}]}`     // one per manga, newest first

The full dictionary entry for the peek card's "more" is the existing
`GET /api/popup-dictionary/lookup?text=&index=&language=japanese`.

## Pages
- `/` home: continue reading (covers), today and streak, review due, a 14-day strip.
- `/library` the shelf, and a manga as a Notion page: cover, title, properties (chapters, unread,
  progress), chapters as a table.
- `/read?m=&c=` the reader. Manga pages link here.

## Light novels
EPUB files in `novels/` in the data folder (or added from the Light novels tab, 100 MB at most).
The place in a book is kept by hondana.

`n` is the novel's key, `c` a chapter and `b` a paragraph, both counted from 0.
- `GET /api/novels`, `GET /api/novels/book?n=` (chapters and saved place)
- `GET /api/novels/text?n=&c=` plain text; `GET /api/novels/chapter?n=&c=` with furigana and pictures
- `GET /api/novels/words?n=&c=&b=0,1,2` words with their status, 30 paragraphs at most
- `POST /api/novels/collect` `{n, c, b, token}` makes a card in the Novels deck
- `POST /api/novels/position` `{n, c, b}`
- `POST /api/novels/upload?name=` with the file as `application/epub+zip`

Over MCP: `list_novels`, `novel_chapters`, `read_novel`.

## MCP

`hondana mcp` runs the same routes in its own process (no network, no sign-in), so a tool does what
the page does. The reader's tools:
`read_manga_page` (bubbles, and per bubble the words to learn with their `token` number and status,
no boxes or ruby), `mark_word`, `save_word_card`, `save_sentence_card`, `reading_recap`,
`reading_stats`. The library tools around them: `list_manga`, `manga_chapters`, `open_chapter`
(needed before the pages of an online chapter load), `save_progress`, `list_sources`, `search_manga`,
`add_manga`, `remove_manga`, `list_extensions`, `change_extension`, `change_repository`. For anime:
`list_anime`, `anime_episodes`, `anime_episode`, `anime_lines`, `anime_line_words`,
`save_anime_word`, `save_anime_progress`. For Shorts: `list_shorts`, `add_short_source`,
`remove_short_source`. `mark_word` sets the status the reader shows, which is
kept apart from the one `set_word_status` sets for the word list.
