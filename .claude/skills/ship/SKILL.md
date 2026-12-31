---
name: ship
description: Check, review and push the current work to main. Use when a change is ready.
---

1. `scripts/check.sh` must pass.
2. Read the whole diff against `origin/main`, including work from other agents, for personal
   data, secrets and security holes.
3. Commit subjects are release notes: `Area: what changed`, written for the person using it.
4. Push, then watch the CI run. A red run is fixed before anything else is added.
5. If the change should be live, run `scripts/deploy.sh` (or `scripts/deploy.sh local` when CI
   is queued), open the page as a person would, and look at it before saying it is live.
