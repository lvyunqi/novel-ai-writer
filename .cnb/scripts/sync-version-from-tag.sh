#!/usr/bin/env bash
set -euo pipefail

release_tag="${RELEASE_TAG:-${CNB_BRANCH:-}}"
if [ -z "$release_tag" ]; then
  echo "RELEASE_TAG/CNB_BRANCH is empty; cannot sync app version." >&2
  exit 1
fi

if ! printf '%s' "$release_tag" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$'; then
  echo "Skip version sync for non-semver release tag: $release_tag"
  exit 0
fi

version="${release_tag#v}"
node scripts/sync-version.mjs "$version"

check_version() {
  local file="$1"
  local actual="$2"
  if [ "$actual" != "$version" ]; then
    echo "Version mismatch in $file: got $actual, expected $version" >&2
    exit 1
  fi
}

check_version package.json "$(node -p "require('./package.json').version")"
check_version package-lock.json "$(node -p "require('./package-lock.json').version")"
check_version src-tauri/Cargo.toml "$(sed -nE 's/^version = \"([^\"]+)\"/\1/p' src-tauri/Cargo.toml | head -n1)"
check_version src-tauri/tauri.conf.json "$(node -p "require('./src-tauri/tauri.conf.json').version")"

echo "App version is synced with tag $release_tag"
