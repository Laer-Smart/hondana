#!/usr/bin/env python3
"""The Shorts helper for hondana (HONDANA_SHORTS): lists videos with yt-dlp, and nothing else.

GET /search?q=<words>   -> {"videos": [...]}
GET /channel?url=<channel address on youtube.com> -> {"videos": [...]}

Each video is {id, title, channel, duration, language, url}: only what yt-dlp lists, never a
video file. Run by deploy/shorts.sh in a container with no way to the home network. hondana
checks what comes back, so this does not have to be clever.
"""
import json
import os
import re
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

YTDLP = os.environ.get("YTDLP", "/app/yt-dlp").split()
PORT = int(os.environ.get("PORT", "8080"))
LIMIT = 40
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

    def log_message(self, *args):
        pass


if __name__ == "__main__":
    ThreadingHTTPServer(("0.0.0.0", PORT), Handler).serve_forever()
