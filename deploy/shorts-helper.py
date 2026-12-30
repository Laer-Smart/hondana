#!/usr/bin/env python3
"""The Shorts helper for hondana (HONDANA_SHORTS): lists videos with yt-dlp, and nothing else.

GET /search?q=<words>   -> {"videos": [...]}
GET /channel?url=<channel address on youtube.com> -> {"videos": [...]}
GET /captions?id=<11-character video id> -> {"text": "..."}
    Japanese captions as plain text (4000 characters at most), or "" when there are none.

Each video is {id, title, channel, duration, language, url}: only what yt-dlp lists, never a
video file. Run by deploy/shorts.sh in a container with no way to the home network. hondana
checks what comes back, so this does not have to be clever.
"""
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

YTDLP = os.environ.get("YTDLP", "/app/yt-dlp").split()
PORT = int(os.environ.get("PORT", "8080"))
LIMIT = 40
CAPTION_CHARS = 4000
VIDEO_ID = re.compile(r"^[A-Za-z0-9_-]{11}$")
# Two lists at a time: each one is a yt-dlp process.
BUSY = threading.BoundedSemaphore(2)
CHANNEL = re.compile(r"^https://www\.youtube\.com/(@[^/?#\s]{1,100}|(channel|c|user)/[^/?#\s]{1,100})$")


def listing(target):
    run = subprocess.run(
        [*YTDLP, "--flat-playlist", "-J", "--no-warnings", "--playlist-end", str(LIMIT),
         "--socket-timeout", "20", "--", target],
        capture_output=True, timeout=55, check=False,
    )
    if run.returncode != 0:
        raise RuntimeError("yt-dlp failed")
    found = json.loads(run.stdout)
    fallback = found.get("channel") or found.get("uploader") or ""
    videos = []
    for entry in (found.get("entries") or [])[:LIMIT]:
        if not isinstance(entry, dict) or not entry.get("id"):
            continue
        videos.append({
            "id": entry.get("id"),
            "title": entry.get("title") or "",
            "channel": entry.get("channel") or entry.get("uploader") or fallback,
            "duration": entry.get("duration"),
            "language": entry.get("language"),
            "url": entry.get("url") or entry.get("webpage_url") or "",
        })
    return videos


def caption_text(data):
    """The words of a json3 caption file, one line to a caption, and nothing else."""
    lines = []
    for event in json.loads(data).get("events") or []:
        line = "".join(seg.get("utf8") or "" for seg in event.get("segs") or [] if isinstance(seg, dict))
        line = "".join(" " if ch.isspace() or not ch.isprintable() else ch for ch in line).strip()
        if line:
            lines.append(line)
    return "\n".join(lines)[:CAPTION_CHARS]


def captions(video):
    """Japanese captions: the ones a person wrote if there are any, else YouTube's own."""
    with tempfile.TemporaryDirectory(dir="/tmp") as folder:
        run = subprocess.run(
            [*YTDLP, "--skip-download", "--write-subs", "--write-auto-subs", "--sub-langs", "ja.*",
             "--sub-format", "json3", "--no-warnings", "--no-playlist", "--socket-timeout", "20",
             "-o", os.path.join(folder, "%(id)s"), "--", f"https://www.youtube.com/watch?v={video}"],
            capture_output=True, timeout=55, check=False,
        )
        if run.returncode != 0:
            raise RuntimeError("yt-dlp failed")
        files = sorted(f for f in os.listdir(folder) if f.endswith(".json3"))
        if not files:
            return ""
        with open(os.path.join(folder, files[0]), "rb") as f:
            data = f.read(5_000_000)
        return caption_text(data)


class Handler(BaseHTTPRequestHandler):
    def reply(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        url = urlsplit(self.path)
        query = parse_qs(url.query)
        if url.path == "/captions":
            return self.captions((query.get("id") or [""])[0])
        text = (query.get("q") or query.get("url") or [""])[0]
        if url.path == "/search" and 1 <= len(text) <= 100 and "\n" not in text:
            # "#shorts" favours Shorts over long videos.
            target = f"ytsearch{LIMIT}:{text} #shorts"
        elif url.path == "/channel" and CHANNEL.match(text):
            target = text + "/shorts"
        else:
            return self.reply(400, {"error": "not a search or a channel"})
        if not BUSY.acquire(timeout=60):
            return self.reply(503, {"error": "busy"})
        try:
            self.reply(200, {"videos": listing(target)})
        except Exception as e:
            print("shorts helper:", type(e).__name__, file=sys.stderr)
            self.reply(502, {"error": "could not list videos"})
        finally:
            BUSY.release()

    def captions(self, video):
        if not VIDEO_ID.match(video):
            return self.reply(400, {"error": "not a video id"})
        if not BUSY.acquire(timeout=60):
            return self.reply(503, {"error": "busy"})
        try:
            self.reply(200, {"text": captions(video)})
        except Exception as e:
            print("shorts helper:", type(e).__name__, file=sys.stderr)
            self.reply(502, {"error": "could not get captions"})
        finally:
            BUSY.release()

    def log_message(self, *args):
        pass


if __name__ == "__main__":
    ThreadingHTTPServer(("0.0.0.0", PORT), Handler).serve_forever()
