#!/usr/bin/env bash
# Everything that has to pass before a commit is pushed. Run from the repository root.
set -euo pipefail

# The repository is public: no home network addresses, home folders or private keys.
if git grep -nIE '(^|[^0-9.])(192\.168|10\.[0-9]+)\.[0-9]+\.[0-9]+|/Users/[a-z]|BEGIN [A-Z ]*PRIVATE KEY' -- . ':!scripts/check.sh' ':!deploy/miwayomi.sh' ':!deploy/shorts.sh'; then
  echo "check: the lines above do not belong in a public repository" >&2
  exit 1
fi

export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-stable}"
jobs=${JOBS:-2}
cargo fmt --check
cargo clippy --locked -j "$jobs" --all-targets -- -D warnings
cargo test --locked -q -j "$jobs"
