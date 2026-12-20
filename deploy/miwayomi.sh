#!/bin/sh
# Runs miwayomi for HONDANA_MIWAYOMI. It runs other people's extension code, so it gets a
# container that cannot reach this machine or the network around it. Needs root and Docker.
# Put miwayomi-all.jar in $MIWAYOMI/app; installed extensions are kept in $MIWAYOMI/data.
set -eu
MIWAYOMI=${MIWAYOMI:-/srv/miwayomi}
PORT=${PORT:-4567}
NET=miwayomi

mkdir -p "$MIWAYOMI/app" "$MIWAYOMI/data"
chown 1000:1000 "$MIWAYOMI/data"
docker network inspect $NET >/dev/null 2>&1 ||
  docker network create --subnet 172.31.250.0/24 -o com.docker.network.bridge.name=$NET $NET >/dev/null

# The fence goes up before anything runs: nothing to private addresses, nothing to this machine.
rule() { iptables -C "$@" 2>/dev/null || iptables -I "$@"; }
for to in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 100.64.0.0/10; do
  rule DOCKER-USER -i $NET -d $to -j DROP
done
rule INPUT -i $NET -m conntrack --ctstate NEW -j DROP

docker rm -f miwayomi >/dev/null 2>&1 || true
# -Xverify:none: miwayomi 0.2.9 converts extensions into classes that Java otherwise rejects.
exec docker run --rm --name miwayomi --network $NET --dns 1.1.1.1 \
  --memory 700m --pids-limit 512 --cap-drop ALL --security-opt no-new-privileges \
  --user 1000:1000 --read-only --tmpfs /tmp:exec,size=300m \
  -e HOME=/data -e FLARESOLVERR_URL= \
  -v "$MIWAYOMI/app:/app:ro" -v "$MIWAYOMI/data:/data" -w /data \
  -p "127.0.0.1:$PORT:4567" eclipse-temurin:21-jre \
  java -Xverify:none -Xmx384m -XX:+UseSerialGC -jar /app/miwayomi-all.jar --port 4567 --no-open --data /data
