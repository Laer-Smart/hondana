#!/usr/bin/env bash
# Puts the current commit on the server and checks that it came up.
#   scripts/deploy.sh          the CI release built from HEAD
#   scripts/deploy.sh local    build here: use it when CI is queued or slow
# HONDANA_SERVER (such as root@host) is kept outside the repo.
set -euo pipefail
: "${HONDANA_SERVER:?set HONDANA_SERVER, such as root@host}"
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

if [ "${1:-release}" = local ]; then
  cargo build --release -j 2
  bin=target/release/hondana
else
  sha=$(git rev-parse HEAD)
  tag=$(gh release list --limit 6 --json tagName -q '.[].tagName' | while read -r t; do
    if [ "$(gh release view "$t" --json targetCommitish -q .targetCommitish)" = "$sha" ]; then echo "$t"; break; fi
  done)
  [ -n "$tag" ] || { echo "No release for $sha yet. Run: scripts/deploy.sh local" >&2; exit 1; }
  gh release download "$tag" -p '*linux-x86_64.tar.gz' -p Checksums.sha256 -D "$work"
  (cd "$work" && sha256sum -c --ignore-missing Checksums.sha256 && tar xzf ./*linux-x86_64.tar.gz)
  bin=$(find "$work" -type f -name hondana | head -1)
fi

scp -q "$bin" "$HONDANA_SERVER:/root/hondana.new"
ssh "$HONDANA_SERVER" bash -s <<'REMOTE'
set -euo pipefail
cp /usr/local/bin/hondana /root/hondana.before-deploy
install -m 755 /root/hondana.new /usr/local/bin/hondana
rm /root/hondana.new
systemctl restart hondana
sleep 3
systemctl is-active hondana
# The proxy in front rewrites Host to 127.0.0.1, so test the way the browser arrives.
curl -fsS -o /dev/null -H 'Host: 127.0.0.1' http://127.0.0.1:4600/library
echo "page ok; errors in the last minute: $(journalctl -u hondana --since '-1min' -p err --no-pager | grep -vc '^-- ')"
REMOTE
