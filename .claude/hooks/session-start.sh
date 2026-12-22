#!/bin/bash
set -euo pipefail

echo '{"async": false}'

cd "${CLAUDE_PROJECT_DIR:-.}"

# Only run in Claude Code cloud sessions
if [ "${CLAUDE_CODE_REMOTE:-}" != "true" ]; then
  exit 0
fi

# --- Rust (cargo): fetch the workspace dependencies into ~/.cargo (outside the repo) ---
# The hash file lives in CARGO_HOME, so it survives across sessions like the registry does.
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
cargo_hashes="$cargo_home/.relaypulse-session-start.sha256"
if ! (cd "$CLAUDE_PROJECT_DIR" && sha256sum --check --status "$cargo_hashes" 2>/dev/null); then
  rm -f "$cargo_hashes"
  cargo fetch --locked
  sha256sum Cargo.toml Cargo.lock apps/api/Cargo.toml > "$cargo_hashes" || rm -f "$cargo_hashes"
fi

# --- Node (npm): install the web app dependencies ---
# The hash file lives inside node_modules (git-ignored), so it disappears with the packages.
web_hashes=apps/web/node_modules/.session-start.sha256
if ! (cd "$CLAUDE_PROJECT_DIR" && sha256sum --check --status "$web_hashes" 2>/dev/null); then
  rm -f "$web_hashes"
  (cd apps/web && npm install --no-audit --no-fund)
  sha256sum apps/web/package.json apps/web/package-lock.json > "$web_hashes" || rm -f "$web_hashes"
fi
