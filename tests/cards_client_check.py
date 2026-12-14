#!/usr/bin/env python3
"""Manual check: run the real add-on client against a throwaway hondana.

  cargo build
  python3 tests/cards_client_check.py <hondana binary> <add-on checkout>

The add-on checkout is the folder with explain/cards.py, explain/progress.py and
tools/mark_known.py. Nothing in it is changed. Every request is checked to go to the
hondana started here, on an empty data folder that is removed afterwards.
"""
import base64
import json
import os
import pathlib
import socket
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request

if len(sys.argv) != 3:
    sys.exit(__doc__)
BINARY, ADDONS = (pathlib.Path(a).resolve() for a in sys.argv[1:])

sys.dont_write_bytecode = True  # leave the add-on checkout as it is
sys.path[:0] = [str(ADDONS / "explain"), str(ADDONS / "tools")]
import cards  # noqa: E402
import mark_known  # noqa: E402
import progress  # noqa: E402

PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAAS0lEQVR42u3PQQkAAAgEsEtjVPtnsIXgYwtWLj1XBQICAgICAgICAgICAgIC"
    "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICF4sDNbDAwbrvEBkAAAAASUVORK5CYII=")


def check(name, ok):
    print("%s %s" % ("ok  " if ok else "FAIL", name))
    if not ok:
        check.failed = True


check.failed = False


def main(tmp):
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    base = "http://127.0.0.1:%d" % port

    real_open = urllib.request.urlopen

    def only_here(request, *args, **kwargs):
        url = request if isinstance(request, str) else request.full_url
        if not url.startswith(base + "/"):
            raise AssertionError("refusing a request to %s" % url)
        return real_open(request, *args, **kwargs)

    urllib.request.urlopen = only_here
    cards.SRS = base + "/api/v1/srs"
    cards.LOOKUP = base + "/api/popup-dictionary/lookup"
    cards.CROPS = tmp / "crops"
    mark_known.URL = cards.SRS + "/word-status/language"
    mark_known.LOG = progress.LOG = tmp / "status-log.tsv"

    env = dict(os.environ, HONDANA_DATA=str(tmp / "data"), HONDANA_LISTEN="127.0.0.1:%d" % port)
    env.pop("HONDANA_PASSWORD", None)
    server = subprocess.Popen([str(BINARY), "serve"], env=env, stdout=subprocess.DEVNULL)
    try:
        for _ in range(500):
            try:
                socket.create_connection(("127.0.0.1", port), 1).close()
                break
            except OSError:
                time.sleep(0.01)
        run(tmp)
    finally:
        server.terminate()
        server.wait()


def run(tmp):
    col, deck, path, note_type = cards.target()
    check("target on an empty hondana", (col, path, note_type) == (1, "Default", 1))
    paper = cards.target(cards.PAPERBACK_DECK)
    check("a named deck is made once", paper[1] != deck and cards.target("paperback")[1] == paper[1])

    picture = tmp / "page.png"
    picture.write_bytes(PNG)
    sound = tmp / "clip.wav"
    sound.write_bytes(b"RIFF made up")
    term = {"headword": "本", "reading": "ほん", "matchLen": 1, "frequencies": [{"frequency": 5, "dictionaryName": "made up"}]}
    defs = [{"dict": "made up", "tags": [], "text": "book"}]
    args = (term, defs, "これは本だ", "これはほんだ", "It is a book.", 3, "test")
    first = cards.add(*args, picture=picture, picture_name="mx_1_0_0.png", box=[0.2, 0.2, 0.3, 0.3],
                      sounds={"SentenceAudio": sound})
    check("word card added", first["status"] == "added" and first["id"])
    check("same word again is refused", cards.add(*args) == {"status": "exists", "id": first["id"], "deck": "Default"})
    check("another deck takes it", cards.add(*args, deck_name=cards.PAPERBACK_DECK)["status"] == "added")

    sentence = cards.add_sentence("猫が\nいる", "ねこがいる", "There is a cat.", [{"pattern": "いる", "note": "exists"}],
                                  [{"word": "猫", "reading": "ねこ", "meaning": "cat"}], "test", picture, "mx_1_0_1.png")
    check("sentence card added", sentence["status"] == "added")
    check("fronts", cards.fronts(True) == {"本", "猫がいる"})

    note = cards._get("/cards/%s/note" % first["id"])
    fields = {f["name"]: f["value"] for f in note["fields"]}
    stored = fields["Picture"].split('"')[1]
    check("sound field", fields["SentenceAudio"] == "[sound:mx_clip.wav]")
    media = urllib.request.urlopen(cards.SRS + "/collections/1/media/" + urllib.parse.quote(stored)).read()
    check("picture can be read back", len(media) > 0 and stored.startswith("mx_1_0_0"))

    # What tools/refresh_card_pictures.py sends.
    fields["Hint"] = "new hint"
    req = urllib.request.Request(cards.SRS + "/cards/%s/note" % first["id"], method="PATCH",
                                 data=json.dumps({"fields": [{"name": k, "value": v} for k, v in fields.items()],
                                                  "tags": note["tags"]}).encode(),
                                 headers={"Content-Type": "application/json"})
    urllib.request.urlopen(req).read()
    again = cards._get("/cards/%s/note" % first["id"])
    check("note changed", {f["name"]: f["value"] for f in again["fields"]} == fields and again["tags"] == note["tags"])

    check("status from a card", progress._status(col, "本") == "learning")
    check("status of an unseen word", progress._status(col, "犬") == "new")
    words = tmp / "words.tsv"
    words.write_text("犬\tいぬ\n本\tほん\n", encoding="utf-8")
    sys.argv = ["mark_known.py", str(words)]
    mark_known.main()
    check("marked known", progress._status(col, "犬") == "known")
    check("a word with a card is left alone", progress._status(col, "本") == "learning")

    started = time.time()
    data = progress.compute(fresh=True)
    listed = sum(g["total"] for g in data["words"])
    print("     progress page: %d words in %.1f s" % (listed, time.time() - started))
    check("progress lists the sentence", [s["text"] for s in data["sentences"]] == ["猫がいる"])


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="hondana-client-") as folder:
        main(pathlib.Path(folder))
    sys.exit(1 if check.failed else 0)
