#!/bin/sh
# Runs the Shorts helper for HONDANA_SHORTS: yt-dlp lists YouTube videos for hondana. YouTube
# is a stranger's server and yt-dlp is a lot of code, so it gets a container that cannot reach
# this machine or the network around it. Needs root, Docker and curl (to fetch yt-dlp).
# yt-dlp is kept in $SHORTS/app and fetched again when it is a week old: YouTube changes often.
set -eu
SHORTS=${SHORTS:-/srv/shorts}
PORT=${PORT:-4570}
HELPER=${HELPER:-$(dirname "$0")/shorts-helper.py}
NET=shorts

mkdir -p "$SHORTS/app"
if [ ! -s "$SHORTS/app/yt-dlp" ] || [ -n "$(find "$SHORTS/app/yt-dlp" -mtime +7)" ]; then
  curl -fsSL -o "$SHORTS/app/yt-dlp.new" https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp &&
    mv "$SHORTS/app/yt-dlp.new" "$SHORTS/app/yt-dlp" || [ -s "$SHORTS/app/yt-dlp" ]
fi
chmod 0644 "$SHORTS/app/yt-dlp"

docker network inspect $NET >/dev/null 2>&1 ||
  docker network create --subnet 172.31.251.0/24 -o com.docker.network.bridge.name=$NET $NET >/dev/null

# The fence goes up before anything runs: nothing to private addresses, nothing to this machine.
rule() { iptables -C "$@" 2>/dev/null || iptables -I "$@"; }
for to in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 100.64.0.0/10; do
  rule DOCKER-USER -i $NET -d $to -j DROP
done
rule INPUT -i $NET -m conntrack --ctstate NEW -j DROP

docker rm -f shorts >/dev/null 2>&1 || true
exec docker run --rm --name shorts --network $NET --dns 1.1.1.1 \
  --memory 400m --pids-limit 128 --cap-drop ALL --security-opt no-new-privileges \
  --user 1000:1000 --read-only --tmpfs /tmp:size=100m \
  -e HOME=/tmp -e YTDLP="python3 /app/yt-dlp --cache-dir /tmp/yt-dlp" \
  -v "$SHORTS/app:/app:ro" -v "$HELPER:/helper.py:ro" \
  -p "127.0.0.1:$PORT:8080" python:3.12-slim \
  python3 /helper.py
