#!/bin/sh
# Writes NOTICES: every library the app is built with, under the license it is used under, with that license's text.
# Needs cargo-about (`cargo install cargo-about --locked`).
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
cargo about generate --config scripts/notices/about.toml --workspace scripts/notices/notices.hbs > NOTICES
