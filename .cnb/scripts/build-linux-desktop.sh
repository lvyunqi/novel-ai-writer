#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"

release_tag="${RELEASE_TAG:-linux-$(git rev-parse --short HEAD)}"
release_dir="cnb-release"

echo "Node: $(node --version)"
echo "npm: $(npm --version)"
echo "Rust: $(rustc --version)"
echo "Release tag: $release_tag"

bash .cnb/scripts/sync-version-from-tag.sh
npm ci
npx tauri build --ci

mkdir -p "$release_dir"

find src-tauri/target/release/bundle -type f \
  \( -name "*.deb" -o -name "*.rpm" -o -name "*.AppImage" \) \
  -print -exec cp {} "$release_dir"/ \;

cat > "$release_dir/RELEASE_NOTES.md" <<EOF
# ZhiMeng Linux Desktop Build

- Source commit: $(git rev-parse --short HEAD)
- Release tag: $release_tag
- Packages: deb, rpm, AppImage when supported by the Linux Tauri bundler.
EOF

echo "Collected CNB Linux desktop release files:"
ls -lah "$release_dir"
test "$(find "$release_dir" -type f \( -name "*.deb" -o -name "*.rpm" -o -name "*.AppImage" \) | wc -l)" -gt 0
bash .cnb/scripts/publish-software-update.sh
